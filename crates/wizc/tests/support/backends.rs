//! One program launched on the tree walker, the VM, and the VM with the native
//! tier, on the deterministic simulation driver.

use wizc::{interp, project};

pub(super) fn units(modules: &[project::ModuleData]) -> Vec<interp::ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

pub(super) fn modules(source: String) -> Vec<project::ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap()
}

/// A program that checks without errors; warnings are the caller's business.
pub(super) fn checked(source: &str) -> (Vec<project::ModuleData>, wizc::check::Checked) {
    let modules = modules(source.to_owned());
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "{diagnostics:?}\n{source}");
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        let errors: Vec<_> = tables
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{source}");
    }
    (modules, checked)
}
