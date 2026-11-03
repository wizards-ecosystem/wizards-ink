mod copies;
mod display;
mod rebinding;
mod transfers;
mod workspaces;

use std::cell::{Cell, RefCell};

use crate::check::types::materialize::{Controlled, PrepaidWorkspace, Producer};
use crate::check::types::*;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

struct Names;

impl TypeNames for Names {
    fn struct_name(&self, _: StructId) -> &'static str {
        "Record"
    }

    fn enum_name(&self, _: EnumId) -> &'static str {
        "Choice"
    }

    fn param_name(&self, index: u32) -> Option<&str> {
        (index == 2).then_some("Elem")
    }

    fn effect_path(&self, _id: crate::check::effects::EffectId) -> &'static str {
        "effect"
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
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
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Panic => panic!("retirement admission {target}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct StorageStopBudget {
    control: CompilerControl,
    storage: u64,
    stop: InjectedStop,
    admissions: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl StorageStopBudget {
    fn new(storage: u64, stop: InjectedStop) -> Self {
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
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Panic => panic!("storage admission {}", self.storage),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct PollStopBudget {
    control: CompilerControl,
    target: usize,
    stop: InjectedStop,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PollStopBudget {
    fn new(target: usize, stop: InjectedStop) -> Self {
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
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            InjectedStop::Panic => panic!("poll {poll}"),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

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

fn boundary<T>(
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
