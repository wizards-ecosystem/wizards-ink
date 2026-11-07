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
fn an_inout_call_cannot_reach_a_place_a_call_holds() {
    let declarations = "resource Meter { n: Int }
fn close(m: Meter) {
match m {
Meter(n: _) => {}
}
}
fn poke(m: inout Meter) {}
fn look(ms: read List<Meter>, n: Int) -> Int { n }
struct Pair { left: List<Meter>, right: List<Meter> }
";
    for (body, refused) in [
        (
            "fn run(value: List<Meter>) -> List<Meter> { var ms = value
let _ = look(ms, {
poke(&ms[0])
0
})
ms
}",
            true,
        ),
        (
            "fn run(value: Pair) -> Pair { var p = value
let _ = look(p.left, {
poke(&p.right[0])
0
})
p
}",
            false,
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
