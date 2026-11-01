use super::*;

fn consuming_slice_fixture(budget: &dyn Budget) -> Result<()> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut tables = ModuleTables::default();
    let base = push(&mut ast, ExprKind::Name("items".into()));
    let start = push(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let end = push(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(2)));
    let index = push(
        &mut ast,
        ExprKind::Range {
            start,
            end,
            inclusive: false,
        },
    );
    let slice = push(&mut ast, ExprKind::Index { base, index });
    let ty = Ty::List(Box::new(Ty::Param(0)));
    tables.name_resolutions.insert(base, NameRes::Local(0));
    tables.linear_exprs.insert(base, ty.clone());
    tables.linear_exprs.insert(slice, ty.clone());
    tables
        .index_kind
        .insert(slice, crate::check::IndexKind::ListSlice);
    let mut output = ModuleOutput::new(budget)?;
    let body_index = output.temps.start_body(budget, slice)?;
    output
        .temps
        .insert(budget, body_index, base, 1, ty.clone())?;
    output
        .temps
        .insert(budget, body_index, slice, 2, ty.clone())?;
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
        walk.declare(0, ast.expr(base).span, &ty)?;
        let flow = walk.expr(slice)?;
        walk.leave_block(flow, Span::new(200_000, 200_001), Some(slice))?;
        walk.finish()?;
    }
    let span = ast.expr(slice).span;
    assert_eq!(
        output.unwind_drops.values[&span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(
        output.drops.values[&span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [1]
    );
    output.diagnostics.finish().finish_in(budget, Ok(()))?;
    let work = retire::record(
        budget,
        [
            &output.temps as &dyn Retirement,
            &output.drops,
            &output.unwind_drops,
            &output.pre_call_drops,
            &output.writeback_drops,
        ],
    )?;
    budget.work(work)?;
    drop((
        output.temps,
        output.drops,
        output.unwind_drops,
        output.pre_call_drops,
        output.writeback_drops,
    ));
    budget.poll()
}

#[test]
fn consuming_cursor_has_separate_exhaustion_and_jump_cleanup() {
    for body in [
        "close(token)",
        "continue",
        "break",
        "return",
        "panic(\"stop\")",
    ] {
        let source = format!(
            "resource Token {{ n: Int }}\n\
             fn close(token: Token) {{ match token {{ Token(n: _) => {{}} }} }}\n\
             fn main() {{\nlet outer = Token(n: 0)\n\
             for token in [Token(n: 1), Token(n: 2)] {{ {body} }}\n}}\n"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors(), "{:?}", checked.module_tables());
        let ast = modules[0].ast();
        let tables = &checked.module_tables()[0];
        let statement = ast
            .exprs
            .iter()
            .filter_map(|expr| match &expr.kind {
                ExprKind::Block(block) => Some(&block.statements),
                _ => None,
            })
            .flatten()
            .find(|statement| matches!(statement.kind, StmtKind::Loop(_)))
            .unwrap();
        let StmtKind::Loop(ast::LoopKind::Iter { iterable, .. }) = statement.kind else {
            unreachable!()
        };
        let cursor = tables.iter_slots[&iterable];
        assert_eq!(tables.drops[&statement.span].len(), 1, "{body}");
        let drop = &tables.drops[&statement.span][0];
        assert_eq!(drop.slot, cursor, "{body}");
        assert!(drop.moved.is_empty());
        let unwind = &tables.unwind_drops[&statement.span];
        assert_eq!(unwind.len(), 1, "{body}");
        assert_ne!(unwind[0].slot, cursor, "{body}");
        for expression in &ast.exprs {
            if matches!(expression.kind, ExprKind::Break | ExprKind::Return(_)) {
                assert_eq!(
                    tables.drops[&expression.span]
                        .iter()
                        .filter(|drop| drop.slot == cursor)
                        .count(),
                    1,
                    "{body}"
                );
            }
        }
    }
}

#[test]
fn consuming_cursor_cleanup_observes_every_stop() {
    let source = "resource Token { n: Int }\n\
        fn close(token: Token) { match token { Token(n: _) => {} } }\n\
        fn main() { for token in [Token(n: 1)] { close(token) } }\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    );
    let body = checked.world.fn_info(function).body;
    let before = LinearSnapshot::of(&checked.module_tables[0]);
    let exercise = |budget: &dyn Budget| {
        let mut output = ModuleOutput::new(budget)?;
        let mut walk = Walk::new(
            budget,
            &checked.world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            modules[0].ast(),
            &checked.module_tables[0],
            &mut output,
        )?;
        walk.enter_fn(function)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, modules[0].ast().expr(body).span, Some(body))?;
        walk.finish()?;
        assert!(output.diagnostics.as_slice().is_empty());
        for (span, drops) in &output.drops.values {
            assert_eq!(
                drops.iter().collect::<Vec<_>>(),
                checked.module_tables[0].drops[span]
                    .iter()
                    .collect::<Vec<_>>()
            );
        }
        retire::finish(budget, output, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        assert_eq!(
            exercise(&limited(work, storage, usage.diagnostics)).is_ok(),
            success
        );
    }
    let admissions = AdmissionBudget::new(None);
    exercise(&admissions).unwrap();
    for admission in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((admission, stop)));
            assert_injected_stop(stop, || exercise(&budget));
            assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
        }
    }
    let polls = PollBudget::new();
    exercise(&polls).unwrap();
    for poll in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(poll, stop);
            assert_injected_stop(stop, || exercise(&budget));
            assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
        }
    }
}

#[test]
fn consuming_list_slice_keeps_base_until_operation_and_disposes_residue() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) { match token { Token(n: _) => {} } }
fn main() {
    let items = [Token(n: 1), Token(n: 2), Token(n: 3)]
    let selected = items[1..2]
}
"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let ast = modules[0].ast();
    let tables = &checked.module_tables()[0];
    let (expr, base) = ast
        .exprs
        .iter()
        .enumerate()
        .find_map(|(id, expr)| match expr.kind {
            ExprKind::Index { base, .. }
                if tables.index_kind.get(&ExprId(id.try_into().unwrap()))
                    == Some(&crate::check::IndexKind::ListSlice) =>
            {
                Some((ExprId(id.try_into().unwrap()), base))
            }
            _ => None,
        })
        .unwrap();
    let base_slot = tables.linear_temps[&base];
    let result_slot = tables.linear_temps[&expr];
    let span = ast.expr(expr).span;
    assert!(
        tables.unwind_drops[&span]
            .iter()
            .any(|drop| drop.slot == base_slot && drop.moved.is_empty())
    );
    assert!(
        !tables.unwind_drops[&span]
            .iter()
            .any(|drop| drop.slot == result_slot)
    );
    assert_eq!(
        tables.drops[&span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [base_slot]
    );
    assert!(tables.drops[&span][0].moved.is_empty());
}

#[test]
fn consuming_list_slice_cleanup_owners_observe_every_stop() {
    let measured = CompilerControl::new(CompilerProfile::default());
    consuming_slice_fixture(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        assert_eq!(
            consuming_slice_fixture(&limited(work, storage, usage.diagnostics)).is_ok(),
            success
        );
    }
    let admissions = AdmissionBudget::new(None);
    consuming_slice_fixture(&admissions).unwrap();
    for admission in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((admission, stop)));
            assert_injected_stop(stop, || consuming_slice_fixture(&budget));
        }
    }
    let polls = PollBudget::new();
    consuming_slice_fixture(&polls).unwrap();
    for poll in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(poll, stop);
            assert_injected_stop(stop, || consuming_slice_fixture(&budget));
        }
    }
}
