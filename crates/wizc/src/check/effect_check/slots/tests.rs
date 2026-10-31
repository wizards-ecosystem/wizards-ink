use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::effect_check::{BehaviorFacet, CaptureOrigin, CaptureProvenance, FnEffects};
use crate::check::effects::EffectId;
use crate::check::types::materialize::Ordinary;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

const KEY: SlotKey = (Some(ExprId(3)), 2);
const NONE_KEY: SlotKey = (None, 2);

#[derive(Clone, Copy)]
enum AdmissionStop {
    Error,
    Cancel,
    Panic,
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(Default::default()),
            target,
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_stopped(&self, target: usize, expected: &[u64]) {
        assert_eq!(self.admissions.get(), target);
        assert_eq!(self.admitted.borrow().as_slice(), &expected[..target]);
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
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
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Panic => panic!("retirement admission {target}"),
        }
    }
}

struct PollStopBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    polls: Cell<usize>,
}

impl PollStopBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(Default::default()),
            target,
            polls: Cell::new(0),
        }
    }
}

impl Budget for PollStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        let Some((target, stop)) = self.target else {
            return self.control.poll();
        };
        if poll != target {
            return self.control.poll();
        }
        match stop {
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            AdmissionStop::Panic => panic!("poll {target}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

fn limited(work: u64, storage: u64) -> CompilerControl {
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

fn exact_boundary(
    work: u64,
    storage: u64,
    operation: impl Fn(&dyn Budget) -> Result<(), CompilerError>,
) {
    let exact = limited(work, storage);
    operation(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );

    let work_one_under = limited(work - 1, storage);
    assert!(matches!(
        operation(&work_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let storage_one_under = limited(work, storage - 1);
    assert!(matches!(
        operation(&storage_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

fn full_summary() -> FnEffects {
    let mut found = FnEffects::default();
    found.ground.insert(EffectId(7));
    found.origins.insert(CaptureOrigin {
        effect: EffectId(7),
        provenance: CaptureProvenance::Ambient,
    });
    found.params.insert(2);
    found.cleanup_params.insert(3);
    found.facets.insert(BehaviorFacet::State);
    found
}

fn additional_param() -> FnEffects {
    let mut found = FnEffects::default();
    found.params.insert(4);
    found
}

fn empty_slots() -> SlotEffects {
    SlotEffects::new_for(&Ordinary).unwrap()
}

fn slots_with(key: SlotKey, found: &FnEffects) -> SlotEffects {
    let mut slots = empty_slots();
    slots.absorb_for(&Ordinary, key, found).unwrap();
    slots
}

fn assert_new_entry_owner_boundaries(key: SlotKey, admissions: &[u64]) {
    let found = full_summary();
    let success = AdmissionBudget::new(None);
    let mut slots = empty_slots();
    assert!(slots.absorb_in(&success, key, &found).unwrap());
    assert_eq!(success.admitted.borrow().as_slice(), admissions);

    for target in 1..=admissions.len() {
        for (stop, error) in [
            (AdmissionStop::Error, CompilerError::Invalidated),
            (AdmissionStop::Cancel, CompilerError::Cancelled),
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut slots = empty_slots();
            assert_eq!(slots.absorb_in(&budget, key, &found), Err(error));
            assert!(slots.entries.is_empty());
            budget.assert_stopped(target, admissions);
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let mut slots = empty_slots();
        assert!(catch_unwind(AssertUnwindSafe(|| slots.absorb_in(&budget, key, &found))).is_err());
        assert!(slots.entries.is_empty());
        budget.assert_stopped(target, admissions);
    }
}

#[test]
fn slot_summaries_grow_once_per_key() {
    let budget = CompilerControl::new(Default::default());
    let found = full_summary();
    let mut slots = SlotEffects::new_in(&budget).unwrap();

    assert!(slots.absorb_in(&budget, KEY, &found).unwrap());
    assert!(!slots.absorb_in(&budget, KEY, &found).unwrap());
    assert_eq!(slots.effects_in(&budget, &KEY).unwrap(), Some(&found));
    assert_eq!(slots.entries.len(), 1);
}

#[test]
fn construction_insertion_and_replacement_have_exact_bills() {
    exact_boundary(3, 64, |budget| {
        let slots = SlotEffects::new_in(budget)?;
        assert!(slots.entries.is_empty());
        Ok(())
    });

    exact_boundary(91, 1_184, |budget| {
        let mut slots = empty_slots();
        let found = full_summary();
        assert!(slots.absorb_in(budget, KEY, &found)?);
        assert_eq!(slots.entries.get(&KEY), Some(&found));
        Ok(())
    });

    exact_boundary(90, 1_184, |budget| {
        let mut slots = empty_slots();
        let found = full_summary();
        assert!(slots.absorb_in(budget, NONE_KEY, &found)?);
        assert_eq!(slots.entries.get(&NONE_KEY), Some(&found));
        Ok(())
    });

    exact_boundary(100, 1_056, |budget| {
        let found = full_summary();
        let mut slots = slots_with(KEY, &found);
        assert!(slots.absorb_in(budget, KEY, &additional_param())?);
        assert!(slots.entries[&KEY].params.contains(&4));
        Ok(())
    });
}

#[test]
fn resource_refusals_leave_slot_entries_unchanged() {
    let found = full_summary();
    for (work, storage) in [(90, 1_184), (91, 1_183)] {
        let mut slots = empty_slots();
        assert!(matches!(
            slots.absorb_in(&limited(work, storage), KEY, &found),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(slots.entries.is_empty());
    }

    let added = additional_param();
    for (work, storage) in [(99, 1_056), (100, 1_055)] {
        let mut slots = slots_with(KEY, &found);
        assert!(matches!(
            slots.absorb_in(&limited(work, storage), KEY, &added),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(slots.entries.get(&KEY), Some(&found));
    }
}

#[test]
fn final_publication_polls_leave_new_and_replaced_entries_unchanged() {
    let found = full_summary();
    let count = PollStopBudget::new(None);
    let mut slots = empty_slots();
    assert!(slots.absorb_in(&count, KEY, &found).unwrap());
    let insertion_poll = count.polls.get();

    for (stop, error) in [
        (AdmissionStop::Error, CompilerError::Invalidated),
        (AdmissionStop::Cancel, CompilerError::Cancelled),
    ] {
        let budget = PollStopBudget::new(Some((insertion_poll, stop)));
        let mut slots = empty_slots();
        assert_eq!(slots.absorb_in(&budget, KEY, &found), Err(error));
        assert!(slots.entries.is_empty());
    }
    let budget = PollStopBudget::new(Some((insertion_poll, AdmissionStop::Panic)));
    let mut slots = empty_slots();
    assert!(catch_unwind(AssertUnwindSafe(|| slots.absorb_in(&budget, KEY, &found))).is_err());
    assert!(slots.entries.is_empty());

    let added = additional_param();
    let count = PollStopBudget::new(None);
    let mut slots = slots_with(KEY, &found);
    assert!(slots.absorb_in(&count, KEY, &added).unwrap());
    let replacement_poll = count.polls.get();

    for (stop, error) in [
        (AdmissionStop::Error, CompilerError::Invalidated),
        (AdmissionStop::Cancel, CompilerError::Cancelled),
    ] {
        let budget = PollStopBudget::new(Some((replacement_poll, stop)));
        let mut slots = slots_with(KEY, &found);
        assert_eq!(slots.absorb_in(&budget, KEY, &added), Err(error));
        assert_eq!(slots.entries.get(&KEY), Some(&found));
    }
    let budget = PollStopBudget::new(Some((replacement_poll, AdmissionStop::Panic)));
    let mut slots = slots_with(KEY, &found);
    assert!(catch_unwind(AssertUnwindSafe(|| slots.absorb_in(&budget, KEY, &added))).is_err());
    assert_eq!(slots.entries.get(&KEY), Some(&found));
}

#[test]
fn retirement_walk_matches_the_slot_record_map_entries_and_summaries() {
    let empty = empty_slots();
    let exact = limited(2, 0);
    assert_eq!(empty.retirement_work_in(&exact), Ok(2));
    assert_eq!(exact.usage().work, 2);
    assert!(matches!(
        empty.retirement_work_in(&limited(1, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let populated = slots_with(KEY, &full_summary());
    let exact = limited(22, 0);
    assert_eq!(populated.retirement_work_in(&exact), Ok(22));
    assert_eq!(exact.usage().work, 22);
    assert!(matches!(
        populated.retirement_work_in(&limited(21, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let populated = slots_with(NONE_KEY, &full_summary());
    let exact = limited(21, 0);
    assert_eq!(populated.retirement_work_in(&exact), Ok(21));
    assert_eq!(exact.usage().work, 21);
    assert!(matches!(
        populated.retirement_work_in(&limited(20, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn every_slot_owner_is_admitted_before_construction() {
    const ADMISSIONS: &[u64] = &[2];
    let success = AdmissionBudget::new(None);
    SlotEffects::new_in(&success).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((1, stop)));
        match stop {
            AdmissionStop::Error => {
                assert!(matches!(
                    SlotEffects::new_in(&budget),
                    Err(CompilerError::Invalidated)
                ));
            }
            AdmissionStop::Cancel => {
                assert!(matches!(
                    SlotEffects::new_in(&budget),
                    Err(CompilerError::Cancelled)
                ));
            }
            AdmissionStop::Panic => {
                assert!(catch_unwind(AssertUnwindSafe(|| SlotEffects::new_in(&budget))).is_err());
            }
        }
        budget.assert_stopped(1, ADMISSIONS);
    }
}

#[test]
fn every_new_entry_owner_is_admitted_before_publication() {
    assert_new_entry_owner_boundaries(KEY, &[2, 2, 2, 2, 1, 1, 2, 1, 2, 1, 2, 1, 2, 1, 1, 5]);
    assert_new_entry_owner_boundaries(NONE_KEY, &[2, 2, 2, 2, 1, 1, 2, 1, 2, 1, 2, 1, 2, 1, 1, 4]);
}

#[test]
fn every_replacement_owner_is_admitted_before_the_old_summary_changes() {
    const ADMISSIONS: &[u64] = &[2, 1, 2, 1, 2, 1, 2, 1, 1, 1, 1, 2, 1, 1];
    let found = full_summary();
    let added = additional_param();
    let success = AdmissionBudget::new(None);
    let mut slots = slots_with(KEY, &found);
    assert!(slots.absorb_in(&success, KEY, &added).unwrap());
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);

    for target in 1..=ADMISSIONS.len() {
        for (stop, error) in [
            (AdmissionStop::Error, CompilerError::Invalidated),
            (AdmissionStop::Cancel, CompilerError::Cancelled),
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut slots = slots_with(KEY, &found);
            assert_eq!(slots.absorb_in(&budget, KEY, &added), Err(error));
            assert_eq!(slots.entries.get(&KEY), Some(&found));
            budget.assert_stopped(target, ADMISSIONS);
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let mut slots = slots_with(KEY, &found);
        assert!(catch_unwind(AssertUnwindSafe(|| slots.absorb_in(&budget, KEY, &added))).is_err());
        assert_eq!(slots.entries.get(&KEY), Some(&found));
        budget.assert_stopped(target, ADMISSIONS);
    }
}
