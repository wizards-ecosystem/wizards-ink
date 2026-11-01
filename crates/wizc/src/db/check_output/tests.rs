use super::*;

use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
};

fn control(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn checked_program_shells_have_fixed_exact_boundaries() {
    let storage = 3 * LOGICAL_NODE_BYTES + 2 * LOGICAL_SLOT_BYTES;
    let exact = control(6, storage);
    drop(CheckedProgramProducer::prepare(&exact).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 6,
            storage,
            ..CompilerUsage::default()
        }
    );

    for one_under in [control(5, storage), control(6, storage - 1)] {
        assert!(matches!(
            CheckedProgramProducer::prepare(&one_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn returned_arc_handle_has_fixed_exact_boundaries() {
    let exact = control(1, LOGICAL_SLOT_BYTES);
    let value = Arc::new(());
    let result = ResultHandleProducer::prepare(&exact)
        .unwrap()
        .create(&value);
    assert!(Arc::ptr_eq(&result, &value));
    assert_eq!(Arc::strong_count(&value), 2);
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 1,
            storage: LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );
    drop(result);

    for one_under in [
        control(0, LOGICAL_SLOT_BYTES),
        control(1, LOGICAL_SLOT_BYTES - 1),
    ] {
        assert!(matches!(
            ResultHandleProducer::prepare(&one_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn analyzed_module_handles_are_prepaid_before_cloning() {
    let module =
        Arc::new(crate::project::analyze_source("main", "main.wzi", String::new()).unwrap());
    let exact = control(5, 4 * LOGICAL_SLOT_BYTES);
    let mut sources = AnalyzedModules::prepare(&exact, 2, false).unwrap();
    sources.push(&exact, || Arc::clone(&module)).unwrap();
    sources.push(&exact, || Arc::clone(&module)).unwrap();
    assert_eq!(sources.program_modules().len(), 2);
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 5,
            storage: 4 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );
    drop(sources);

    let one_work_under = control(4, 4 * LOGICAL_SLOT_BYTES);
    let mut sources = AnalyzedModules::prepare(&one_work_under, 2, false).unwrap();
    sources
        .push(&one_work_under, || Arc::clone(&module))
        .unwrap();
    assert!(matches!(
        sources.push(&one_work_under, || Arc::clone(&module)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(sources.values.as_ref().len(), 1);

    let one_storage_under = control(1, 4 * LOGICAL_SLOT_BYTES - 1);
    assert!(matches!(
        AnalyzedModules::prepare(&one_storage_under, 2, false),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let cancelled = CompilerControl::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        AnalyzedModules::prepare(&cancelled, 2, false).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}
