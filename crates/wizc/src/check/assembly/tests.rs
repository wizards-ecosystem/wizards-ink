use super::*;
use crate::check::definitions::{SourceModule, components::Projection, outline::Catalog};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project;

#[test]
fn retained_assembly_inputs_have_exact_and_abnormal_boundaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            "fn helper(n: Int) -> Int { n }\nfn main() {}\n".into(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let initial = CompilerControl::new(CompilerProfile::default());
    let sources = modules
        .iter()
        .map(|module| SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let catalog = Catalog::create(&initial, checked.world(), &sources, &checked.const_tys).unwrap();
    let coordinates =
        Coordinates::create(&initial, checked.world(), &catalog.keys, &sources).unwrap();
    let bindings = Projection::identity_bindings(&initial, checked.world(), &coordinates).unwrap();
    let bindings = AssemblyInputs::freeze_bindings(&initial, bindings).unwrap();
    let exercise = |budget: &dyn Budget| {
        let stored = AssemblyInputs::create(budget, &checked.world, &coordinates, &bindings)?;
        let (reused_coordinates, reused_bindings) = stored.reuse(budget, &checked.world)?.unwrap();
        assert!(Arc::ptr_eq(&reused_bindings, &bindings));
        assert_eq!(reused_coordinates.modules.len(), coordinates.modules.len());
        retire::finish(budget, reused_coordinates, Ok(()))?;
        retire::finish(budget, reused_bindings, Ok(()))?;
        retire::finish(budget, stored, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = exercise(&budget);
        if success {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected assembly outcome {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    let stored = AssemblyInputs::create(&initial, &checked.world, &coordinates, &bindings).unwrap();
    let fresh = project::check_modules(&modules, 0).unwrap();
    assert!(stored.reuse(&initial, &fresh.world).unwrap().is_none());
    assert!(stored.reuse(&initial, &checked.world).unwrap().is_some());
}

#[derive(Clone, Copy)]
enum Stop {
    Error,
    Cancel,
    Panic,
}

struct Stops {
    control: CompilerControl,
    target: Option<(bool, usize, Stop)>,
    admissions: std::cell::Cell<usize>,
    polls: std::cell::Cell<usize>,
    stopped: std::cell::Cell<Option<CompilerUsage>>,
}

impl Stops {
    fn new(target: Option<(bool, usize, Stop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: std::cell::Cell::new(0),
            polls: std::cell::Cell::new(0),
            stopped: std::cell::Cell::new(None),
        }
    }

    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((wanted_admission, wanted_index, kind)) = self.target else {
            return Ok(());
        };
        if admission != wanted_admission || index != wanted_index {
            return Ok(());
        }
        self.stopped.set(Some(self.control.usage()));
        match kind {
            Stop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            Stop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            Stop::Panic => panic!("injected body-result stop"),
        }
    }
}

impl Budget for Stops {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        let index = self.polls.get() + 1;
        self.polls.set(index);
        self.stop(false, index)?;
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
        let index = self.admissions.get() + 1;
        self.admissions.set(index);
        self.stop(true, index)
    }
}
