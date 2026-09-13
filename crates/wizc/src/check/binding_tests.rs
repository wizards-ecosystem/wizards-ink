#[test]
fn checked_publication_binds_the_complete_execution_assembly() {
    let module = crate::project::analyze_source("main", "main.wzi", "fn main() {}".into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();

    assert_eq!(
        checked.execution_modules.as_ref().map(Vec::len),
        Some(modules.len())
    );
    assert!(crate::interp::validate_execution(&checked, &units).is_ok());
}
