use super::*;
use crate::check::transaction::retire;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use std::cell::{Cell, RefCell};

struct RecordingBudget {
    control: CompilerControl,
    admissions: RefCell<Vec<u64>>,
    polls: Cell<u64>,
}

impl RecordingBudget {
    fn new(work: u64, storage: u64) -> Self {
        Self {
            control: CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            ),
            admissions: RefCell::new(Vec::new()),
            polls: Cell::new(0),
        }
    }
}

impl Budget for RecordingBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.polls.set(self.polls.get() + 1);
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        Budget::overflow_error(&self.control)
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        Budget::admit_retirement(&self.control, work)?;
        self.admissions.borrow_mut().push(work);
        Ok(())
    }
}

fn assert_empty_composite_bill(budget: &RecordingBudget) {
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(budget.admissions.borrow().as_slice(), [1, 1]);
    assert_eq!(budget.polls.get(), 2);
}

#[test]
fn empty_composite_type_producers_admit_both_owners_before_construction() {
    let budget = RecordingBudget::new(CompilerLimits::V1.work, CompilerLimits::V1.storage);
    let unit = unit_type(&budget).unwrap();
    assert!(matches!(&unit, Ty::Tuple(values) if values.is_empty()));
    assert_empty_composite_bill(&budget);
    retire::finish(&budget, unit, Ok(())).unwrap();

    let budget = RecordingBudget::new(CompilerLimits::V1.work, CompilerLimits::V1.storage);
    let id = StructId(7);
    let structure = empty_struct_type(&budget, id).unwrap();
    assert!(matches!(&structure, Ty::Struct(found, args) if *found == id && args.is_empty()));
    assert_empty_composite_bill(&budget);
    retire::finish(&budget, structure, Ok(())).unwrap();
}

#[test]
fn unit_type_refuses_one_under_before_constructing_the_unpaid_vec_owner() {
    for (work, storage, charged_storage) in [(2, 128, 128), (3, 127, 64)] {
        let budget = RecordingBudget::new(work, storage);
        assert!(matches!(
            unit_type(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(budget.admissions.borrow().as_slice(), [1]);
        assert_eq!(budget.polls.get(), 1);
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 2,
                storage: charged_storage,
                ..CompilerUsage::default()
            }
        );
    }
}
