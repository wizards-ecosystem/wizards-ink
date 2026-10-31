use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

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
fn empty_and_single_name_admission_have_exact_limits() {
    let empty = control(3, 64);
    assert!(index(&empty, &[], &[]).unwrap().is_empty());
    assert_eq!(
        empty.usage(),
        CompilerUsage {
            work: 3,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    let module = ast::Module::default();
    for (name, work, storage) in [("", 10, 160), ("a", 13, 164)] {
        let modules = [(name.to_owned(), &module)];
        let budget = control(work, storage);
        assert_eq!(
            index(&budget, &modules, &[ModuleId(6)]).unwrap()[name],
            ModuleId(6)
        );
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        for (work, storage) in [(work - 1, storage), (work, storage - 1)] {
            assert!(matches!(
                index(&control(work, storage), &modules, &[ModuleId(6)]),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }
}

#[test]
fn duplicate_names_replace_the_id_without_new_key_storage() {
    let module = ast::Module::default();
    let modules = [("a".into(), &module), ("a".into(), &module)];
    let budget = control(18, 164);
    let names = index(&budget, &modules, &[ModuleId(6), ModuleId(7)]).unwrap();
    assert_eq!(names.len(), 1);
    assert_eq!(names["a"], ModuleId(7));
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 18,
            storage: 164,
            ..CompilerUsage::default()
        }
    );
    assert!(matches!(
        index(&control(17, 164), &modules, &[ModuleId(6), ModuleId(7)]),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn map_growth_pays_for_existing_key_hashes_and_slot_relocation() {
    let module = ast::Module::default();
    let modules = ["a", "b", "c", "d", "e"].map(|name| (name.into(), &module));
    let ids = [
        ModuleId(6),
        ModuleId(7),
        ModuleId(8),
        ModuleId(9),
        ModuleId(10),
    ];
    let budget = control(61, 468);
    let names = index(&budget, &modules, &ids).unwrap();
    assert_eq!(names.len(), 5);
    assert_eq!(names["e"], ModuleId(10));
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 61,
            storage: 468,
            ..CompilerUsage::default()
        }
    );
    for (work, storage) in [(60, 468), (61, 467)] {
        assert!(matches!(
            index(&control(work, storage), &modules, &ids),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn cancellation_and_inconsistent_inputs_never_produce_an_index() {
    let cancelled = control(2, 64);
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        index(&cancelled, &[], &[]),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    let invalid = control(2, 64);
    assert!(matches!(
        index(&invalid, &[], &[ModuleId(6)]),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(invalid.usage().storage, 0);
}
