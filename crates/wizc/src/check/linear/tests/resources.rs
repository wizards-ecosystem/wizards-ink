use super::*;

fn resource_ancestor_source(statement: &str) -> String {
    format!(
        r#"
resource Marker {{ value: Int }}
resource Parent {{ child: Marker, count: Int, text: String, ints: List<Int>, children: List<Marker> }}
struct Envelope<T> {{ payload: T }}
struct Pair {{ first: Marker, second: Marker }}
fn close(value: Marker) {{ match value {{ Marker(value: _) => {{}} }} }}
fn close(value: Parent) {{
    match value {{ Parent(child: child, count: _, text: _, ints: _, children: children) => {{
        close(child)
        for child in children {{ close(child) }}
    }} }}
}}
fn make() -> Parent {{ Parent(child: Marker(value: 1), count: 1, text: "old", ints: [1], children: []) }}
fn borrow(value: inout Marker) {{}}
fn borrow_parent(value: inout Parent) {{}}
fn update(value: inout Int) {{ value += 1 }}
fn update_text(value: inout String) {{ value = "new" }}
fn main() {{
    var parent = make()
    var envelope = Envelope(payload: make())
    var parents = [make()]
    var pair = Pair(first: Marker(value: 2), second: Marker(value: 3))
    {statement}
}}
"#
    )
}

#[test]
fn nominal_resource_ancestors_reject_separate_linear_transfers() {
    for statement in [
        "borrow(&parent.child)",
        "borrow(value: &parent.child)",
        "parent.child.borrow()",
        "borrow(&envelope.payload.child)",
        "borrow(&parents[0].child)",
        "let _ = parent.children.pop()",
        "close(envelope.payload.child)",
    ] {
        let source = resource_ancestor_source(statement);
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 1, "{statement}: {errors:?}");
        assert_eq!(errors[0].code, "resource-field", "{statement}");
    }
}

#[test]
fn whole_resource_and_copy_field_places_keep_their_ownership_boundary() {
    for statement in [
        "borrow_parent(&parent)",
        "borrow_parent(&envelope.payload)",
        "borrow_parent(&parents[0])",
        "borrow(&pair.first)",
        "close(pair.first)",
        "update(&parent.count)",
        "update_text(&parent.text)",
        "parent.ints.push(2)",
        "update(&envelope.payload.count)",
        "update(&parents[0].count)",
        "close(parent)",
    ] {
        let source = resource_ancestor_source(statement);
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        assert!(errors.is_empty(), "{statement}: {errors:?}");
    }
}

#[test]
fn nominal_ancestor_projection_uses_substituted_generic_copy_bounds() {
    for (body, refused) in [
        (
            "fn visit<resource T>(value: inout Container<T>) { borrow(&value.payload) }",
            true,
        ),
        (
            "fn visit<T>(value: inout Container<T>) { borrow(&value.payload) }",
            false,
        ),
        (
            "fn take<resource T>(value: Container<T>) -> T { value.payload }",
            true,
        ),
        (
            "fn take<T>(value: Container<T>) -> T { value.payload }",
            false,
        ),
    ] {
        let source = format!(
            r"
resource Container<T> {{ payload: T }}
fn close<resource T>(value: Container<T>) {{ match value {{ Container(payload: _) => {{}} }} }}
fn borrow<resource T>(value: inout T) {{}}
{body}
fn main() {{}}
"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        if refused {
            assert_eq!(errors.len(), 1, "{body}: {errors:?}");
            assert_eq!(errors[0].code, "resource-field", "{body}");
        } else {
            assert!(errors.is_empty(), "{body}: {errors:?}");
        }
    }
}
