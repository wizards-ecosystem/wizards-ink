mod authority_transition_headers;
mod catalogs;
mod components;
mod identities;
mod outlines;
mod rebinding;

use super::*;

use crate::check::{ModuleTables, infer, types::FnId, world::STD_MODULES};
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
    LOGICAL_SLOT_BYTES,
};
use crate::project;

pub(super) const SOURCES: &[&str] = &[
    include_str!(
        "../../../tests/fixtures/embedded/programs/incremental/a_session_routes_edits_through_the_query_spine-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/vm/constants_that_depend_on_each_other_agree-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/vm/defaults_labels_and_writebacks_agree-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/vm/closures_and_their_captures_agree-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/effects/a_test_block_needs_no_effect_clause-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/check/escaping_closures_cannot_mutate_captures-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/check/assigning_unknown_name_suggests-01.wzi"
    ),
];

pub(super) struct Stops {
    control: CompilerControl,
    target: Option<(bool, usize, InjectedStop)>,
    admissions: std::cell::Cell<usize>,
    polls: std::cell::Cell<usize>,
    stopped: std::cell::Cell<Option<CompilerUsage>>,
    charges: std::cell::Cell<usize>,
    charge_target: Option<(usize, InjectedStop)>,
}

impl Stops {
    fn new(target: Option<(bool, usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: std::cell::Cell::new(0),
            polls: std::cell::Cell::new(0),
            stopped: std::cell::Cell::new(None),
            charges: std::cell::Cell::new(0),
            charge_target: None,
        }
    }

    fn new_charge(index: usize, kind: InjectedStop) -> Self {
        Self {
            charge_target: Some((index, kind)),
            ..Self::new(None)
        }
    }

    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((wanted_admission, wanted_index, kind)) = self.target else {
            return Ok(());
        };
        if admission != wanted_admission || index != wanted_index {
            return Ok(());
        }
        self.failure(kind)
    }

    fn failure(&self, kind: InjectedStop) -> Result<(), CompilerError> {
        self.stopped.set(Some(self.control.usage()));
        match kind {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected body-result stop"),
        }
    }
}

impl Budget for Stops {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let index = self.charges.get() + 1;
        self.charges.set(index);
        if let Some((wanted, kind)) = self.charge_target
            && index == wanted
        {
            self.failure(kind)?;
        }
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

pub(super) fn phase_archive_bills(archive: &InferenceArchive) {
    let budget = CompilerControl::new(CompilerProfile::default());
    for entry in &archive.bodies {
        macro_rules! check {
            ($owner:expr) => {
                if let Some(owner) = $owner {
                    let payload = retire::record(&budget, owner.fields()).unwrap();
                    assert_eq!(owner.captured_work(), payload + 1);
                }
            };
        }
        check!(&entry.linearity);
        check!(&entry.effects);
        check!(&entry.reach);
        check!(&entry.determinism);
    }
}

pub(super) fn evaluation_fixture() -> (
    Vec<project::ModuleData>,
    crate::check::Checked,
    outline::Catalog,
) {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            "let value = true\nfn main() {}\n".to_owned(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let budget = CompilerControl::new(CompilerProfile::default());
    let catalog =
        outline::Catalog::new_in(&budget, checked.world(), &sources, &checked.const_tys).unwrap();
    (modules, checked, catalog)
}

pub(super) fn assert_exact_limits(
    exercise: &impl Fn(&dyn Budget) -> Result<(), CompilerError>,
    usage: CompilerUsage,
) {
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
}

pub(super) fn assert_every_stop(
    exercise: &impl Fn(&dyn Budget) -> Result<(), CompilerError>,
    boundary: &str,
) {
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("{boundary} {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}
