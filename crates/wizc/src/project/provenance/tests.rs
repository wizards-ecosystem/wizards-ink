use super::*;
use crate::QueryCounts;
use crate::compiler_control::CompilerProfile;

use crate::RootDatabase;
use crate::api::Session;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerRequest, CompilerUsage};
use crate::project;

fn module() -> ModuleData {
    project::analyze_source("a", "a.wzi", String::new()).unwrap()
}

#[test]
fn coherence_validation_has_an_exact_work_bill_and_no_storage_bill() {
    let module = module();
    for work in [19, 18] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = module.validate_analysis(&meter);
        if work == 19 {
            result.unwrap();
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: 19,
                    ..CompilerUsage::default()
                }
            );
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(module.validate_analysis(&meter), Err(error.clone()));
            assert_eq!(meter.try_publish(), Err(error));
        }
    }
    let meter = CompilerControl::new(CompilerProfile::default());
    assert!(meter.cancel_handle().cancel());
    assert_eq!(
        module.validate_analysis(&meter),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(meter.usage(), CompilerUsage::default());
}

#[test]
fn altered_metadata_is_refused_before_any_supplied_module_is_admitted() {
    let first = project::analyze_source("first", "first.wzi", String::new()).unwrap();
    let original = project::analyze_source("a", "a.wzi", "\n".into()).unwrap();
    for field in 0..3 {
        let mut changed = original.clone();
        match field {
            0 => changed.name = "b".into(),
            1 => changed.path = "b.wzi".into(),
            2 => changed.source = " ".into(),
            _ => unreachable!(),
        }
        let db = RootDatabase::default();
        let request = CompilerRequest::new(CompilerProfile::default());
        let before = db.query_counts();
        let modules = [first.clone(), changed];
        assert_eq!(
            project::check_modules_with_request(&request, &db, &modules, 0).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
        assert_eq!(db.query_counts(), before);
        let usage = request.control().usage();
        assert_eq!(usage.operation_source_bytes, 0);
        assert_eq!(usage.modules, 0);
        assert_eq!(usage.program_targets, 0);

        let fresh = CompilerRequest::new(CompilerProfile::default());
        let checked =
            project::check_modules_with_request(&fresh, &db, &[first.clone(), original.clone()], 0)
                .unwrap();
        checked.retire_with_request(&fresh).unwrap();
        fresh.try_publish().unwrap();
    }
}

#[test]
fn retained_frontend_roots_require_copy_on_write_and_refuse_replaced_analyses() {
    let mut original = module();
    assert!(Arc::get_mut(&mut original.lexed).is_none());
    assert!(Arc::get_mut(&mut original.parsed).is_none());
    assert!(Arc::get_mut(&mut original.lowered).is_none());
    for field in 0..3 {
        let mut changed = original.clone();
        match field {
            0 => {
                let _ = Arc::make_mut(&mut changed.lexed);
            }
            1 => {
                let _ = Arc::make_mut(&mut changed.parsed);
            }
            2 => {
                changed.lowered = Arc::new(Lowered {
                    module: changed.ast().clone(),
                    diagnostics: changed.lowered.diagnostics.clone(),
                });
            }
            _ => unreachable!(),
        }
        let db = RootDatabase::default();
        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            project::check_modules_with_request(&request, &db, &[changed], 0).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
        assert_eq!(db.query_counts(), QueryCounts::default());
        assert_eq!(request.control().usage().operation_source_bytes, 0);
    }
    original
        .validate_analysis(&CompilerControl::new(CompilerProfile::default()))
        .unwrap();
}

#[test]
fn coherent_clones_bind_the_original_analysis_and_separate_analyses_stay_distinct() {
    let original = module();
    let copy = original.clone();
    assert!(Arc::ptr_eq(
        original.execution_identity(),
        copy.execution_identity()
    ));
    let independent = module();
    assert!(!Arc::ptr_eq(
        original.execution_identity(),
        independent.execution_identity()
    ));
    let modules = project::with_prelude(vec![copy]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let binding = checked.execution_modules().unwrap();
    assert_eq!(binding.len(), modules.len());
    for (bound, module) in binding.iter().zip(&modules) {
        assert_eq!(bound.name, module.name);
        assert_eq!(bound.path, module.path);
        assert_eq!(bound.source, module.source);
        assert_eq!(bound.ast.0, std::ptr::from_ref(module.ast()) as usize);
        assert!(Arc::ptr_eq(
            &bound.assembly.upgrade().expect("live module assembly"),
            module.execution_identity()
        ));
    }
    assert!(Arc::ptr_eq(
        &binding[0].assembly.upgrade().expect("live module assembly"),
        original.execution_identity()
    ));
}

#[test]
fn checked_bindings_do_not_keep_module_analyses_alive() {
    let module = module();
    let identity = Arc::downgrade(module.execution_identity());
    let modules = project::with_prelude(vec![module]).unwrap();
    let prelude_identity = Arc::downgrade(modules[1].execution_identity());
    let checked = project::check_modules(&modules, 0).unwrap();
    let binding = checked.execution_modules().unwrap();

    assert!(binding[0].assembly.upgrade().is_some());
    assert!(binding[1].assembly.upgrade().is_some());
    drop(modules);
    assert!(identity.upgrade().is_none());
    assert!(prelude_identity.upgrade().is_none());
    assert!(binding[0].assembly.upgrade().is_none());
    assert!(binding[1].assembly.upgrade().is_none());
}

#[test]
fn session_reconstruction_explicitly_reanalyzes_supplied_ordinary_metadata() {
    let original = module();
    let mut changed = original.clone();
    changed.name = "b".into();
    changed.path = "b.wzi".into();
    changed.source = "\n".into();
    let session = Session::from_modules(vec![changed], 0).unwrap();
    let analyzed = &session.modules[0];
    assert_eq!(analyzed.name, "b");
    assert_eq!(analyzed.path, "b.wzi");
    assert_eq!(analyzed.source, "\n");
    assert!(!Arc::ptr_eq(
        original.execution_identity(),
        analyzed.execution_identity()
    ));
    analyzed
        .validate_analysis(&CompilerControl::new(CompilerProfile::default()))
        .unwrap();
    assert!(Arc::ptr_eq(
        &session.checked.execution_modules().unwrap()[0]
            .assembly
            .upgrade()
            .expect("live module assembly"),
        analyzed.execution_identity()
    ));
}
