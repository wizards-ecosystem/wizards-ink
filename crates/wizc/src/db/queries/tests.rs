use super::*;

use std::cell::Cell;
use std::panic::AssertUnwindSafe;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_SLOT_BYTES};

struct ResultOwner<T> {
    value: Arc<T>,
}

#[derive(Clone, Copy)]
enum InjectedFinalPoll {
    Error,
    Cancellation,
    Panic,
}

impl Budget for InjectedFinalPoll {
    fn charge(&self, _usage: CompilerUsage) -> Result<(), CompilerError> {
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        match self {
            Self::Error => Err(CompilerError::Invalidated),
            Self::Cancellation => Err(CompilerError::Cancelled),
            Self::Panic => panic!("final operation poll panic"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        error
    }

    fn overflow_error(&self) -> CompilerError {
        CompilerError::Invalidated
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        None
    }
}

fn request(work: u64, storage: u64) -> Request {
    Request::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn assert_final_poll_stop(poll: InjectedFinalPoll, expected: &Result<Arc<()>, CompilerError>) {
    let request = Request::new(CompilerLimits::V1.validate().unwrap());
    let value = Arc::new(());
    let selected = Cell::new(false);
    let result = with_result_handle(
        &request,
        || {
            operation::finish_success(
                &poll,
                ResultOwner {
                    value: Arc::clone(&value),
                },
            )
        },
        |owner| {
            selected.set(true);
            &owner.value
        },
    );
    assert_eq!(result, expected.clone());
    assert!(!selected.get());
    assert_eq!(Arc::strong_count(&value), 1);
}

#[test]
fn result_handoff_has_an_exact_boundary_and_admits_before_the_operation() {
    let exact = request(1, LOGICAL_SLOT_BYTES);
    let value = Arc::new(());
    let owner = ResultOwner {
        value: Arc::clone(&value),
    };
    let called = Cell::new(false);
    let result = with_result_handle(
        &exact,
        || {
            called.set(true);
            Ok(owner)
        },
        |owner| {
            assert!(called.get());
            &owner.value
        },
    )
    .unwrap();
    assert!(called.get());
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
    exact.try_publish().unwrap();

    for one_under in [
        request(0, LOGICAL_SLOT_BYTES),
        request(1, LOGICAL_SLOT_BYTES - 1),
    ] {
        let called = Cell::new(false);
        let result = with_result_handle::<ResultOwner<()>, ()>(
            &one_under,
            || {
                called.set(true);
                Ok(ResultOwner {
                    value: Arc::new(()),
                })
            },
            |owner| &owner.value,
        );
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        assert!(!called.get());
    }
}

#[test]
fn final_operation_poll_error_does_not_select_or_clone_the_payload() {
    assert_final_poll_stop(InjectedFinalPoll::Error, &Err(CompilerError::Invalidated));
}

#[test]
fn final_operation_poll_cancellation_does_not_select_or_clone_the_payload() {
    assert_final_poll_stop(
        InjectedFinalPoll::Cancellation,
        &Err(CompilerError::Cancelled),
    );
}

#[test]
fn final_operation_poll_panic_does_not_select_or_clone_the_payload() {
    let request = Request::new(CompilerLimits::V1.validate().unwrap());
    let value = Arc::new(());
    let selected = Cell::new(false);
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        with_result_handle(
            &request,
            || {
                operation::finish_success(
                    &InjectedFinalPoll::Panic,
                    ResultOwner {
                        value: Arc::clone(&value),
                    },
                )
            },
            |owner| {
                selected.set(true);
                &owner.value
            },
        )
    }));
    assert!(result.is_err());
    assert!(!selected.get());
    assert_eq!(Arc::strong_count(&value), 1);
}

#[test]
fn a_warm_program_check_costs_the_same_beyond_admission_for_any_source_length() {
    use crate::db::tests::{KNOWN_PHASE_WORK, warm_role_work};

    let prelude_items = project::analyze_source(
        project::PRELUDE,
        project::PRELUDE,
        crate::standard::PRELUDE_SOURCE.text.to_string(),
    )
    .unwrap()
    .ast()
    .items
    .len() as u64;
    let long = format!("// {}", "w".repeat(4_096));
    for text in ["", long.as_str()] {
        let db = crate::db::Database::default();
        let setup = Request::new(CompilerProfile::default());
        let module = ModuleFile::new(&setup, &db, "main.wzi", text, "main").unwrap();
        let program = Program::new(&setup, &db, &[module], 0).unwrap();
        setup.try_publish().unwrap();
        let role = role(Arc::from(project::file_key("main.wzi")));
        let warm = Request::new(CompilerProfile::default());
        warm.check_program_for_role(&db, program, &role).unwrap();
        let before = warm.usage();
        warm.check_program_for_role(&db, program, &role).unwrap();
        let called = warm.usage().checked_sub(before).unwrap();
        let before = warm.usage();
        warm.admit_program_inputs(&db, program).unwrap();
        let admission = warm.usage().checked_sub(before).unwrap();
        // Beyond admission: the handle, binding visit, role, two seeds, two analyses, cell, walk for what it shows, handle,
        // and the program-order count: the two held modules, four collections, the sort, main, finding and walking the prelude, the end.
        assert_eq!(
            called.checked_sub(admission).unwrap(),
            CompilerUsage {
                work: 1
                    + 1
                    + warm_role_work("p\0main.wzi".len() as u64)
                    + 4 * 9
                    + 2 * KNOWN_PHASE_WORK
                    + 1
                    + 2
                    + 1
                    + (1 + 2 * (1 + 5) + (1 + 2 * 2))
                    + 4
                    + 2
                    + 2 * (2 + "main".len() as u64 + project::PRELUDE.len() as u64)
                    + (1 + 1 + 1)
                    + (1 + 3 + project::PRELUDE.len() as u64)
                    + (1 + prelude_items + 1)
                    + 1
                    + 3 * (1 + 2 * 2),
                storage: LOGICAL_SLOT_BYTES
                    + 2 * 4 * LOGICAL_SLOT_BYTES
                    + LOGICAL_SLOT_BYTES
                    + 4 * 4 * LOGICAL_SLOT_BYTES,
                ..CompilerUsage::default()
            },
            "{} bytes",
            text.len()
        );
    }
}
