use super::*;

use std::fmt::Write;

fn checked_without_errors(source: String) -> crate::check::Checked {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let tables = &checked.module_tables()[0];
    assert!(
        !tables
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{:?}",
        tables.diagnostics
    );
    checked
}

fn call_to(checked: &crate::check::Checked, name: &str) -> ExprId {
    checked.module_tables()[0]
        .call_resolutions
        .iter()
        .find_map(|(expr, resolution)| match resolution.target {
            CallTarget::Fn(id) if checked.world.fn_info(id).name == name => Some(*expr),
            _ => None,
        })
        .unwrap()
}

fn tuple_delivery_fixture(budget: &dyn Budget) -> Result<()> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut tables = ModuleTables::default();
    let first = push(&mut ast, ExprKind::Name("first".into()));
    let second = push(&mut ast, ExprKind::Name("second".into()));
    let value = push(&mut ast, ExprKind::Name("rhs".into()));
    let values = push(&mut ast, ExprKind::Name("values".into()));
    let index = push(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(4)));
    let indexed = push(
        &mut ast,
        ExprKind::Index {
            base: values,
            index,
        },
    );
    let inner = push(&mut ast, ExprKind::Tuple(vec![indexed, second]));
    let target = push(&mut ast, ExprKind::Tuple(vec![first, inner]));
    let span = Span::new(200_000, 200_001);
    let body = push(
        &mut ast,
        ExprKind::Block(ast::Block {
            statements: vec![ast::Stmt {
                kind: StmtKind::Assign {
                    target,
                    value,
                    op: None,
                },
                span,
            }],
            tail: None,
        }),
    );
    let component = Ty::Param(0);
    let tuple = Ty::Tuple(vec![
        component.clone(),
        Ty::Tuple(vec![Ty::Int, component.clone()]),
    ]);
    for (expr, slot) in [(first, 0), (second, 1), (value, 2), (values, 4)] {
        tables.name_resolutions.insert(expr, NameRes::Local(slot));
    }
    tables.linear_exprs.insert(first, component.clone());
    tables.linear_exprs.insert(second, component.clone());
    tables.linear_exprs.insert(value, tuple.clone());
    let mut output = ModuleOutput::new(budget)?;
    let body_index = output.temps.start_body(budget, body)?;
    output
        .temps
        .insert(budget, body_index, value, 3, tuple.clone())?;
    {
        let mut walk = Walk::new(
            budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            &ast,
            &tables,
            &mut output,
        )?;
        walk.open_block()?;
        for slot in 0..2 {
            walk.declare(slot, span, &component)?;
            let moved = Ownership::moved(budget, span)?;
            walk.state
                .get_mut(budget, slot)?
                .unwrap()
                .replace_ownership(budget, moved)?;
        }
        walk.declare(2, span, &tuple)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, ast.expr(body).span, Some(body))?;
        walk.finish()?;
    }
    assert_eq!(
        output.drops.values[&span][0].moved,
        [vec![0], vec![1, 0], vec![1, 1]]
    );
    assert_eq!(
        output.unwind_drops.values[&ast.expr(indexed).span][0].moved,
        [vec![0]]
    );
    retire_output(budget, output)
}

#[test]
fn tuple_delivery_plans_follow_the_restored_prefix_and_rhs_holes() {
    let source = r"
resource Marker { value: Int }
fn close(value: Marker) { match value { Marker(value: _) => {} } }
fn main() {
    var first = Marker(value: 1)
    var second = Marker(value: 2)
    var values = [0]
    close(first)
    close(second)
    (first, (values[4], second)) = (Marker(value: 3), (1, Marker(value: 4)))
}

";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let ast = modules[0].ast();
    let tables = &checked.module_tables()[0];
    let (target, value, span) = ast
        .exprs
        .iter()
        .find_map(|expr| match &expr.kind {
            ExprKind::Block(block) => block.statements.iter().find_map(|statement| match statement
                .kind
            {
                StmtKind::Assign { target, value, .. } => Some((target, value, statement.span)),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    let ExprKind::Tuple(outer) = &ast.expr(target).kind else {
        panic!("tuple target")
    };
    let ExprKind::Tuple(inner) = &ast.expr(outer[1]).kind else {
        panic!("nested tuple target")
    };
    let local = |expr| match tables.name_resolutions[&expr] {
        NameRes::Local(slot) => slot,
        _ => panic!("local destination"),
    };
    let first = local(outer[0]);
    let second = local(inner[1]);
    let rhs = tables.linear_temps[&value];
    let before_first = &tables.unwind_drops[&ast.expr(outer[0]).span];
    assert_eq!(
        before_first
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [rhs]
    );
    assert!(before_first[0].moved.is_empty());
    let before_index = &tables.unwind_drops[&ast.expr(inner[0]).span];
    assert_eq!(
        before_index
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [rhs, first]
    );
    assert_eq!(before_index[0].moved, [vec![0]]);
    let before_second = &tables.unwind_drops[&ast.expr(inner[1]).span];
    assert_eq!(
        before_second
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [rhs, first]
    );
    assert_eq!(before_second[0].moved, [vec![0], vec![1, 0]]);
    assert!(!before_second.iter().any(|drop| drop.slot == second));
    let residue = &tables.drops[&span];
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].slot, rhs);
    assert_eq!(residue[0].moved, [vec![0], vec![1, 0], vec![1, 1]]);
}

#[test]
fn tuple_delivery_owners_stop_at_every_admission_and_poll() {
    let measured = CompilerControl::new(CompilerProfile::default());
    tuple_delivery_fixture(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = limited(work, storage, usage.diagnostics);
        assert_eq!(tuple_delivery_fixture(&budget).is_ok(), success);
    }
    assert_every_stop(&|budget: &dyn Budget| tuple_delivery_fixture(budget), || {});
}

#[test]
fn copy_resource_fields_retain_complete_original_owners_at_failed_delivery() {
    for destination in ["holder.n", "bag.values[0].n"] {
        let source = format!(
            r"
resource Marker {{ value: Int }}
resource Holder {{ n: Int, marker: Marker }}
struct Bag {{ values: List<Holder>, keep: Marker }}
fn close(value: Marker) {{ match value {{ Marker(value: _) => {{}} }} }}
fn close(value: Holder) {{ match value {{ Holder(n: _, marker: marker) => close(marker) }} }}
fn update(value: inout Int) {{}}
fn main() {{
    var holder = Holder(n: 1, marker: Marker(value: 1))
    var bag = Bag(values: [Holder(n: 2, marker: Marker(value: 2))], keep: Marker(value: 3))
    update(&{destination})
}}
"
        );
        let checked = checked_without_errors(source);
        let tables = &checked.module_tables()[0];
        let call = call_to(&checked, "update");
        let drops = &tables.writeback_drops[&(call, 0)];
        assert_eq!(drops.len(), 2);
        let name = if destination.starts_with("holder") {
            "Holder"
        } else {
            "Bag"
        };
        let destination_drop = drops.iter().find(|drop| matches!(&drop.ty, Ty::Struct(id, _) if checked.world.struct_info(*id).name == name)).unwrap();
        assert!(destination_drop.moved.is_empty());
        assert_eq!(
            tables.call_resolutions[&call].inout_sources,
            [crate::check::InoutSource {
                param: 0,
                mode: crate::check::InoutMode::Copy,
                ty: Ty::Int,
            }]
        );
        assert!(
            drops
                .iter()
                .filter(|drop| !std::ptr::eq(*drop, destination_drop))
                .all(|drop| drop.moved.is_empty())
        );
    }
}

#[test]
fn forwarded_parameters_preserve_untouched_and_restored_frame_owners() {
    for partial in [false, true] {
        let parameter = if partial { "Pair" } else { "Marker" };
        let destination = if partial { "x.first" } else { "x" };
        let initializer = if partial {
            "Pair(first: Marker(value: 1), second: Marker(value: 2))"
        } else {
            "Marker(value: 1)"
        };
        let source = format!(
            r"
resource Marker {{ value: Int }}
struct Pair {{ first: Marker, second: Marker }}
fn close(value: Marker) {{ match value {{ Marker(value: _) => {{}} }} }}
fn nested(first: inout Marker, count: inout Int) {{}}
fn outer(x: inout {parameter}, y: inout Marker) {{
    var count = 0
    nested(count: &count, first: &{destination})
    var values = [1]
    values.push(2)
}}
fn main() {{
    var x = {initializer}
    var y = Marker(value: 3)
    outer(&x, &y)
}}
"
        );
        let checked = checked_without_errors(source);
        let tables = &checked.module_tables()[0];
        let call = call_to(&checked, "nested");
        let before = &tables.writeback_drops[&(call, 0)];
        let after = &tables.writeback_drops[&(call, 1)];
        let builtin = tables
            .call_resolutions
            .iter()
            .find_map(|(expr, resolution)| {
                matches!(resolution.target, CallTarget::Builtin(id) if checked.world.builtin(id).kind == crate::check::world::Builtin::ListPush)
                .then_some(*expr)
            })
            .unwrap();
        let builtin_drops = &tables.writeback_drops[&(builtin, 0)];
        assert_eq!(
            builtin_drops
                .iter()
                .map(|drop| drop.slot)
                .collect::<Vec<_>>(),
            [1, 0]
        );
        assert!(builtin_drops.iter().all(|drop| drop.moved.is_empty()));
        assert_eq!(
            after.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
            [1, 0]
        );
        assert!(after.iter().all(|drop| drop.moved.is_empty()));
        if partial {
            assert_eq!(
                before.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
                [1, 0]
            );
            assert_eq!(before[1].moved, [vec![0]]);
        } else {
            assert_eq!(before.iter().map(|drop| drop.slot).collect::<Vec<_>>(), [1]);
        }
    }
}

#[test]
fn only_a_collection_or_a_true_cycle_makes_a_send_large() {
    let declarations = "struct Point { x: Int, y: Int }\nstruct Pair { a: Point, b: Point }\nstruct Wrap<T> { value: T }\nstruct Tree { next: Option<Tree> }\nstruct Growing<T> { next: Option<Growing<Wrap<T>>> }\nstruct Holder { first: Point, items: List<Int>, second: Point }\n";
    for (ty, value, large) in [
        (
            "Pair",
            "Pair(a: Point(x: 1, y: 2), b: Point(x: 3, y: 4))",
            false,
        ),
        ("Wrap<Wrap<Int>>", "Wrap(value: Wrap(value: 1))", false),
        ("Option<Option<Point>>", "None", false),
        ("Tree", "Tree(next: None)", true),
        ("Growing<Int>", "Growing(next: None)", true),
        (
            "Holder",
            "Holder(first: Point(x: 1, y: 2), items: [], second: Point(x: 3, y: 4))",
            true,
        ),
    ] {
        let source = format!(
            "{declarations}fn main() {{\nlet sender = channel<{ty}>(1)\nlet sent: {ty} = {value}\nsender.send(sent)\nsender.send(sent)\n}}\n"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let diagnostics = &checked.module_tables()[0].diagnostics;
        let errors = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        assert!(errors.is_empty(), "{ty}: {errors:?}");
        let warned = diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "large-send");
        assert_eq!(warned, large, "{ty}");
    }
}

#[test]
fn a_send_scan_of_a_deep_generic_type_stays_within_the_budget() {
    let chain = |lets: &str, last: usize| {
        format!(
            "fn main() {{\nlet p0 = 1\n{lets}let sender = channel(1)\nsender.send(p{last})\nsender.send(p{last})\n}}\n"
        )
    };
    let depth = 64;
    let mut pair_lets = String::new();
    for n in 1..=depth {
        writeln!(pair_lets, "let p{n} = Pair(a: p{}, b: p{})", n - 1, n - 1).unwrap();
    }
    let mut rejoining = String::from("struct Leaf<T> { value: T }\n");
    let mut below = String::from("Leaf");
    for level in 0..12 {
        let _ = write!(
            rejoining,
            "struct Left{level}<T> {{ next: {below}<T> }}\nstruct Right{level}<T> {{ next: {below}<T> }}\nstruct Both{level}<T> {{ left: Left{level}<T>, right: Right{level}<T> }}\n"
        );
        below = format!("Both{level}");
    }
    for (source, large) in [
        (
            format!(
                "struct Pair<T> {{ a: T, b: T }}\n{}",
                chain(&pair_lets, depth)
            ),
            false,
        ),
        (
            format!(
                "{rejoining}fn send_twice(sent: {below}<Int>, to: Channel<{below}<Int>>) {{\nto.send(sent)\nto.send(sent)\n}}\nfn main() {{}}\n"
            ),
            true,
        ),
    ] {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let diagnostics = &checked.module_tables()[0].diagnostics;
        let errors = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        assert!(errors.is_empty(), "{errors:?}");
        let warned = diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "large-send");
        assert_eq!(warned, large);
    }
}
