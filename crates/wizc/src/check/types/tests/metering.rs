mod copies;
mod display;
mod rebinding;
mod transfers;
mod workspaces;

use std::cell::{Cell, RefCell};

use crate::check::types::materialize::{Controlled, PrepaidWorkspace, Producer};
use crate::check::types::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

pub(super) struct Names;

impl TypeNames for Names {
    fn struct_name(&self, _: StructId) -> &str {
        "Record"
    }

    fn enum_name(&self, _: EnumId) -> &str {
        "Choice"
    }

    fn param_name(&self, index: u32) -> Option<&str> {
        (index == 2).then_some("Elem")
    }

    fn effect_path(&self, _id: crate::check::effects::EffectId) -> &str {
        "effect"
    }
}

#[derive(Clone, Copy)]
pub(super) enum AdmissionStop {
    Cancel,
    Error,
    Panic,
}

pub(super) struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_unit_admissions(&self, expected: usize) {
        let admitted = self.admitted.borrow();
        assert_eq!(admitted.len(), expected);
        assert!(admitted.iter().all(|work| *work == 1));
    }
}

impl Budget for AdmissionBudget {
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
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if admission != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Panic => panic!("retirement admission {target}"),
        }
    }
}

pub(super) struct StorageStopBudget {
    control: CompilerControl,
    storage: u64,
    stop: AdmissionStop,
    admissions: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl StorageStopBudget {
    fn new(storage: u64, stop: AdmissionStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            storage,
            stop,
            admissions: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }
}

impl Budget for StorageStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().storage != self.storage {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match self.stop {
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Panic => panic!("storage admission {}", self.storage),
        }
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admissions.set(self.admissions.get() + 1);
        Ok(())
    }
}

pub(super) struct PollStopBudget {
    control: CompilerControl,
    target: usize,
    stop: AdmissionStop,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PollStopBudget {
    fn new(target: usize, stop: AdmissionStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            stop,
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_unit_admissions(&self, expected: usize) {
        let admitted = self.admitted.borrow();
        assert_eq!(admitted.len(), expected);
        assert!(admitted.iter().all(|work| *work == 1));
    }
}

impl Budget for PollStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll != self.target {
            return self.control.poll();
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match self.stop {
            AdmissionStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            AdmissionStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            AdmissionStop::Panic => panic!("poll {poll}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        Ok(())
    }
}

pub(super) fn control(work: u64, storage: u64) -> CompilerControl {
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

pub(super) fn boundary<T>(
    work: u64,
    storage: u64,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
    check: impl Fn(T),
) {
    for (work_limit, storage_limit) in [(work, storage), (work + 1, storage + 1)] {
        let budget = control(work_limit, storage_limit);
        check(run(&budget).unwrap());
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
    for (work_limit, storage_limit) in [(work - 1, storage), (work, storage - 1)] {
        let budget = control(work_limit, storage_limit);
        assert!(matches!(
            run(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}
