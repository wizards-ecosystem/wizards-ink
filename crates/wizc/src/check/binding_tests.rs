use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[test]
fn declined_binding_preparation_preserves_the_complete_original_assembly() {
    let module = crate::project::analyze_source("main", "main.wzi", "fn main() {}".into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let mut checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let original = checked.execution_modules.as_ref().unwrap().as_ptr();
    for storage in [0, 128] {
        let budget = CompilerControl::new(
            CompilerLimits {
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            checked.bind_execution_modules(&budget, &modules),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(
            checked.execution_modules.as_ref().unwrap().as_ptr(),
            original
        );
        assert!(crate::interp::validate_execution(&checked, &units).is_ok());
        if storage == 128 {
            assert_eq!(budget.usage().storage, 128);
        }
    }
    let fresh = CompilerControl::new(CompilerProfile::default());
    checked.bind_execution_modules(&fresh, &modules).unwrap();
    assert!(crate::interp::validate_execution(&checked, &units).is_ok());
}

#[test]
fn cancelled_binding_does_not_replace_an_existing_assembly() {
    let module = crate::project::analyze_source("main", "main.wzi", "fn main() {}".into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let mut checked = crate::project::check_modules(&modules, 0).unwrap();
    let original = checked.execution_modules.as_ref().unwrap().as_ptr();
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        checked.bind_execution_modules(&budget, &modules),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        checked.execution_modules.as_ref().unwrap().as_ptr(),
        original
    );
    assert_eq!(
        budget.usage(),
        crate::compiler_control::CompilerUsage::default()
    );
}
