mod environments;
mod external;
mod language;
mod locals;
mod passes;
mod paths;
mod patterns;
mod slices;
mod workspace;

use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::StmtKind;
use crate::check::Checked;
use crate::check::types::BuiltinId;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::diagnostics::Severity;
use crate::project::ModuleData;

use super::storage::*;

pub(super) const ALIASED: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi"
);

pub(super) struct Fixture {
    modules: Vec<ModuleData>,
    world: std::sync::Arc<World>,
    tables: Vec<ModuleTables>,
    storage: Vec<TableStorage>,
    effects: EffectAnalysis,
}

impl Fixture {
    fn new(source: &str) -> Self {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let Checked {
            world,
            module_tables: mut tables,
            effects,
            ..
        } = checked;
        for table in &mut tables {
            table.diagnostics.clear();
        }
        let storage = tables.iter().map(|_| TableStorage::default()).collect();
        Self {
            modules,
            world,
            tables,
            storage,
            effects,
        }
    }

    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.tables
            .iter()
            .flat_map(|table| table.diagnostics.iter().cloned())
            .collect()
    }

    fn run(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let modules: Vec<_> = self
            .modules
            .iter()
            .map(|module| (module.name.clone(), module.ast()))
            .collect();
        check(
            budget,
            &self.world,
            &modules,
            &mut self.tables,
            &self.storage,
            &self.effects,
            None,
        )
    }

    fn storage_is_unpublished(&self) -> bool {
        self.storage
            .iter()
            .all(|storage| storage.diagnostic_capacity() == 0)
    }
}

pub(super) struct PollBudget {
    control: CompilerControl,
    target: Cell<Option<(usize, InjectedStop)>>,
    polls: Cell<usize>,
    triggered: Cell<bool>,
}

impl PollBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            polls: Cell::new(0),
            triggered: Cell::new(false),
        }
    }

    fn reset(&self, target: Option<(usize, InjectedStop)>) {
        self.polls.set(0);
        self.triggered.set(false);
        self.target.set(target);
    }
}

impl Budget for PollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if let Some((target, stop)) = self.target.get()
            && poll == target
        {
            self.triggered.set(true);
            return match stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected determinism poll {target}"),
            };
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

pub(super) struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    pub(super) seen: Cell<usize>,
    pub(super) admitted: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    pub(super) fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
        }
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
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
        self.control.work(work)?;
        self.admitted.borrow_mut().push(work);
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected determinism admission {target}"),
        }
    }
}

pub(super) fn limited(work: u64, storage: u64, diagnostics: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            diagnostics,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

pub(super) fn assert_stop(stop: InjectedStop, run: impl FnOnce() -> Result<(), CompilerError>) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}

pub(super) fn table_storage(count: usize) -> Vec<TableStorage> {
    (0..count).map(|_| TableStorage::default()).collect()
}

pub(super) fn local_updates(
    budget: &dyn Budget,
    entries: &[(u32, ValueId, u64)],
) -> Result<LocalUpdates, CompilerError> {
    let mut updates = LocalUpdates::new(budget)?;
    let result = (|| {
        for &(slot, value, born) in entries {
            updates.push_update(budget, slot, value, born)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(updates),
        Err(error) => match updates.finish(budget, Err(error)) {
            Ok(()) => unreachable!("a failed local update cannot succeed"),
            Err(error) => Err(error),
        },
    }
}
