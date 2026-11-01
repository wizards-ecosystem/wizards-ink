use super::*;

#[test]
fn callable_field_comparisons_borrow_without_mutating_the_receiver() {
    let source = "struct Holder<T> { value: T, read: fn() -> T }\nfn make() -> Int { 7 }\nfn same<T: Eq>(holder: Holder<T>) -> Bool { holder.value == holder.read() }\nfn main() { assert same(Holder(value: 7, read: make)) }\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let errors = checked.module_tables()[0]
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect::<Vec<_>>();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn comparison_loan_owners_have_exact_and_abnormal_boundaries() {
    let source = "fn identity<T>(x: T) -> T { x }\nfn same<T: Eq>(x: T) -> Bool { x == identity(x) }\nfn main() {}\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "same")
            .unwrap() as u32,
    );
    let body = checked.world.fn_info(function).body;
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
        assert_eq!(output.diagnostics.as_slice().len(), 1);
        assert_eq!(
            output.diagnostics.as_slice()[0].code,
            "resource-borrow-conflict"
        );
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
        let budget = limited(work, storage, usage.diagnostics);
        assert_eq!(exercise(&budget).is_ok(), success);
    }
    assert_every_stop(&exercise, || {});
}

#[test]
fn comparison_borrows_protect_noncopy_places_until_the_rhs_finishes() {
    let declarations = "fn identity<T>(x: T) -> T { x }\nfn replace<T>(x: inout T, value: T) -> T { value }\nstruct Pair<T> { first: T, second: T }\nstruct Mixed<T> { value: T, n: Int }\n";
    for (body, refused) in [
        ("fn same<T: Eq>(x: T) -> Bool { x == identity(x) }", true),
        (
            "fn same<T: Eq>(value: T, y: T) -> Bool { var x = value\nx == x.replace(y) }",
            true,
        ),
        (
            "fn same<T: Eq + Copy>(x: T) -> Bool { x == identity(x) }",
            false,
        ),
        ("fn same<T: Eq>(x: T) -> Bool { x == (identity(x)) }", true),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == identity(identity(x)) }",
            true,
        ),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == { let y = identity(x)\nlet zero = 1 / 0\ny } }",
            true,
        ),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == { panic(\"stop\") } }",
            false,
        ),
        (
            "fn same<T: Eq>(x: T, y: T) -> Bool { x == { let f = fn(z: T) -> T { identity(z) }\nf(y) } }",
            false,
        ),
        (
            "fn same<T: Eq>(value: Pair<T>, y: T) -> Bool { var p = value\np.first == replace(&p.second, y) }",
            false,
        ),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == if true { identity(x) } else { identity(x) } }",
            true,
        ),
        (
            "fn same<T: Eq>(value: T, y: T) -> Bool { var x = value
x == replace(&x, y) }",
            true,
        ),
        (
            "fn same<T: Eq>(value: Mixed<T>) -> Bool { var x = value
x == { x.n = 1\nreturn false } }",
            true,
        ),
        (
            "fn same<T: Eq>(p: Pair<T>) -> Bool { p.first == identity(p.second) }",
            false,
        ),
        (
            "fn same<T: Eq>(p: Pair<T>) -> Bool { p.first == identity(p.first) }",
            true,
        ),
        (
            "fn same<T: Eq>(x: T, y: T) -> Bool { identity(x) == identity(y) }",
            false,
        ),
    ] {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source(
                "main",
                "main.wzi",
                format!("{declarations}{body}\nfn main() {{}}\n"),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        if refused {
            assert!(!errors.is_empty(), "{body}");
            assert!(
                errors
                    .iter()
                    .all(|diagnostic| diagnostic.code == "resource-borrow-conflict"),
                "{body}: {errors:?}"
            );
        } else {
            assert!(errors.is_empty(), "{body}: {errors:?}");
        }
    }
}

#[test]
fn a_mutating_loop_cannot_reach_a_place_a_call_or_comparison_holds() {
    let declarations = "resource Meter { n: Int }
fn close(m: Meter) {
match m {
Meter(n: _) => {}
}
}
fn poke(m: inout Meter) {}
fn look(ms: read List<Meter>, n: Int) -> Int { n }
struct Pair { left: List<Meter>, right: List<Meter> }
fn borrow<T>(x: inout T) {}
fn identity<T>(x: T) -> T { x }
";
    for (body, refused) in [
        (
            "fn run(value: List<Meter>) -> List<Meter> { var ms = value
let _ = look(ms, {
for inout m in &ms {
poke(&m)
}
0
})
ms
}",
            true,
        ),
        (
            "fn run(value: Pair) -> Pair { var p = value
let _ = look(p.left, {
for inout m in &p.right {
poke(&m)
}
0
})
p
}",
            false,
        ),
        (
            "fn run<T: Eq>(value: List<T>) -> Bool { var xs = value
xs == {
for inout x in &xs {
borrow(&x)
}
identity([])
}
}",
            true,
        ),
    ] {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source(
                "main",
                "main.wzi",
                format!(
                    "{declarations}{body}
fn main() {{}}
"
                ),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let codes = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>();
        let expected: &[&str] = if refused {
            &["resource-borrow-conflict"]
        } else {
            &[]
        };
        assert_eq!(codes, expected, "{body}");
    }
}
