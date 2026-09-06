use std::sync::Arc;

use super::*;
use crate::compiler_control::{CompilerLimits, CompilerProfile};
use crate::db::{RootDatabase, SourceFile};

fn request(modules: u64, program_targets: u64) -> Request {
    Request::new(
        CompilerLimits {
            modules,
            program_targets,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn module_admission_uses_canonical_file_name_and_prelude_status() {
    let request = request(3, 0);
    let first = request.module_key("pkg/a.wzi", "x", "a", false).unwrap();
    let alias = request.module_key("pkg/./a.wzi", "x", "a", false).unwrap();
    let changed = request.module_key("pkg/a.wzi", "y", "a", false).unwrap();
    assert_ne!(first, alias);
    assert_ne!(first, changed);
    assert_eq!(first.source, alias.source);
    assert_eq!(request.control.usage().modules, 1);
    assert_eq!(request.control.usage().operation_source_bytes, 2);
    request
        .module_key("pkg/a.wzi", "x", "renamed", false)
        .unwrap();
    request.module_key("pkg/a.wzi", "x", "a", true).unwrap();
    assert_eq!(request.control.usage().modules, 3);
    assert_eq!(request.control.usage().operation_source_bytes, 2);
    assert!(matches!(
        request.module_key("pkg/b.wzi", "", "b", false),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        request.poll(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn retained_module_keys_share_metadata_without_skipping_stops() {
    let request = request(1, 0);
    let first = request.module_key("a.wzi", "x", "a", false).unwrap();
    let repeated = request
        .clone()
        .module_key("a.wzi", "x", "a", false)
        .unwrap();
    assert!(Arc::ptr_eq(&first.name, &repeated.name));
    assert!(Arc::ptr_eq(&first.original_path, &repeated.original_path));
    assert!(Arc::ptr_eq(&first.source.text, &repeated.source.text));
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        request.module_key("a.wzi", "x", "a", false),
        Err(CompilerError::Cancelled)
    );
    let fresh = Request::new(CompilerProfile::default());
    fresh.module_key("a.wzi", "x", "a", false).unwrap();
    assert_eq!(fresh.control.usage().modules, 1);
}

fn module(db: &RootDatabase, name: &str) -> ModuleFile {
    let source = SourceFile::new(db, format!("{name}.wzi"), String::new());
    ModuleFile::new(db, source, name.to_string())
}

#[test]
fn target_identity_keeps_order_multiplicity_entry_and_fallback() {
    let request = request(2, 6);
    let db = RootDatabase::default();
    let a = module(&db, "a");
    let b = module(&db, "b");
    let admit = |files, entry, fallback| {
        request.admit_program_inputs(&db, Program::new(&db, files, entry), fallback)
    };
    let first = admit(vec![a, b], 0, None).unwrap();
    let spare = admit(vec![module(&db, "a"), module(&db, "b")], 0, None).unwrap();
    assert_eq!(first, spare);
    assert_eq!(request.control.usage().program_targets, 1);
    assert_ne!(first, admit(vec![b, a], 0, None).unwrap());
    assert_ne!(first, admit(vec![a, b], 1, None).unwrap());
    assert_ne!(first, admit(vec![a, a, b], 0, None).unwrap());
    assert_ne!(first, admit(vec![a, b], 0, Some(a)).unwrap());
    let invalid = admit(vec![a, b], usize::MAX, None).unwrap();
    assert_eq!(invalid.entry, usize::MAX);
    assert_eq!(request.control.usage().modules, 2);
    assert_eq!(request.control.usage().program_targets, 6);
    assert!(matches!(
        admit(vec![a], 0, None),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn zero_cardinality_limits_refuse_before_analysis() {
    let db = RootDatabase::default();
    let a = module(&db, "a");
    let program = Program::new(&db, vec![a], 0);
    let modules = request(0, 1);
    assert!(matches!(
        modules.admit_program_inputs(&db, program, None),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(modules.control.usage().modules, 0);
    let targets = request(1, 0);
    assert!(matches!(
        targets.admit_program_inputs(&db, program, None),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(targets.control.usage().program_targets, 0);
    assert_eq!(
        targets.control.usage().work,
        70 + if cfg!(windows) { 5 } else { 0 } + 31 + 7 + 9 + 64
    );
    assert_eq!(targets.control.usage().storage, 412 + 550 + 176);
    assert_eq!(db.query_counts(), Default::default());
}
