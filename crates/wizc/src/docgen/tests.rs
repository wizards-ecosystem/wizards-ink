use super::*;

use crate::project;

#[test]
fn an_interface_is_documented_with_its_requirements() {
    let source = "/// Says what a value is.
pub interface Describe {
    fn describe(value: Self) -> String
    fn tell(value: Self, prefix: String) uses io
}

interface Hidden {
    fn hide(value: Self) -> Int
}
";
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let public = collect(&session, Visibility::PublicOnly);
    let interfaces: Vec<_> = public[0]
        .items
        .iter()
        .filter(|entry| entry.kind == "interface")
        .collect();
    assert_eq!(interfaces.len(), 1);
    assert_eq!(interfaces[0].name, "Describe");
    assert!(interfaces[0].docs.contains("Says what a value is."));
    assert_eq!(
        interfaces[0].signature,
        "{\n    fn describe(value: Self) -> String\n    fn tell(value: Self, prefix: String) uses io\n}"
    );
    let private = collect(&session, Visibility::IncludingPrivate);
    assert_eq!(
        private[0]
            .items
            .iter()
            .filter(|entry| entry.kind == "interface")
            .count(),
        2
    );
}
