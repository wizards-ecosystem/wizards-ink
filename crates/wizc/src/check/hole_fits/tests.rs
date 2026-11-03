use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::{EnumId, StructId};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

struct Entry {
    name: String,
    ty: Ty,
    effects: Vec<String>,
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
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                Ok(())
            }
            InjectedStop::Panic => panic!("retirement admission {target}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn entry(name: &str, ty: Ty, effects: &[&str]) -> Entry {
    Entry {
        name: name.to_owned(),
        ty,
        effects: effects.iter().map(|effect| (*effect).to_owned()).collect(),
    }
}

fn call(arguments: usize, result: Ty) -> Ty {
    Ty::Fn(
        vec![Ty::Int; arguments],
        Box::new(result),
        crate::check::types::Row::free(),
    )
}

fn shape_matches(candidate: &Ty, expected: &Ty) -> bool {
    super::shape_matches(&ample_budget(), candidate, expected).unwrap()
}

fn ample_budget() -> CompilerControl {
    CompilerControl::new(CompilerProfile::default())
}

fn rank(
    entries: &[Entry],
    expected: &Ty,
    allowed: &[&str],
    enclosing: Option<&str>,
) -> Vec<Choice> {
    let allowed: Vec<String> = allowed.iter().map(|effect| (*effect).to_owned()).collect();
    let budget = ample_budget();
    let mut fits = HoleFits::new_in(&budget, expected, &allowed, enclosing).unwrap();
    for (index, entry) in entries.iter().enumerate() {
        fits.consider_in(
            &budget,
            &Candidate {
                index,
                name: &entry.name,
                ty: entry.ty.clone(),
                effects: &entry.effects,
            },
        )
        .unwrap();
    }
    fits.finish_in(&budget).unwrap()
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

fn rank_in(
    budget: &dyn Budget,
    entries: &[Entry],
    expected: &Ty,
    allowed: &[String],
) -> Result<Vec<Choice>, CompilerError> {
    let mut fits = HoleFits::new_in(budget, expected, allowed, None)?;
    for (index, entry) in entries.iter().enumerate() {
        fits.consider_in(
            budget,
            &Candidate {
                index,
                name: &entry.name,
                ty: entry.ty.clone(),
                effects: &entry.effects,
            },
        )?;
    }
    fits.finish_in(budget)
}

fn spellings(choices: &[Choice]) -> Vec<(&str, Kind)> {
    choices
        .iter()
        .map(|choice| (choice.text.as_str(), choice.kind))
        .collect()
}

#[test]
fn hole_fit_shells_have_exact_construction_and_empty_finish_boundaries() {
    let expected = Ty::Int;
    let allowed = Vec::new();
    let budget = AdmissionBudget::new(None);
    let fits = HoleFits::new_in(&budget, &expected, &allowed, None).unwrap();
    assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1]);
    assert_eq!(budget.polls.get(), 3);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            ..CompilerUsage::default()
        }
    );
    let choices = fits.finish_in(&budget).unwrap();
    assert!(choices.is_empty());
    assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1, 1]);
    assert_eq!(budget.polls.get(), 7);
    retire_choice_collection(&budget, choices).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 8,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(budget.polls.get(), 8);

    let construction_short = control(2, 0);
    assert!(matches!(
        HoleFits::new_in(&construction_short, &expected, &allowed, None),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        construction_short.usage(),
        CompilerUsage {
            work: 2,
            ..CompilerUsage::default()
        }
    );

    let finish_short = control(6, 0);
    let fits = HoleFits::new_in(&finish_short, &expected, &allowed, None).unwrap();
    assert!(matches!(
        fits.finish_in(&finish_short),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        finish_short.usage(),
        CompilerUsage {
            work: 6,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn every_hole_fit_shell_admission_preserves_abnormal_stops() {
    let expected = Ty::Int;
    let allowed = Vec::new();
    for target in 1..=4 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let run = || {
                let fits = HoleFits::new_in(&budget, &expected, &allowed, None)?;
                fits.finish_in(&budget)
            };
            match stop {
                InjectedStop::Error => {
                    assert!(matches!(run(), Err(CompilerError::Invalidated)));
                }
                InjectedStop::Cancel => {
                    assert!(matches!(run(), Err(CompilerError::Cancelled)));
                }
                InjectedStop::Panic => {
                    assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
                }
            }
            assert_eq!(budget.admissions.get(), target);
            budget.assert_unit_admissions(target);
            let expected_usage = CompilerUsage {
                work: target as u64,
                ..CompilerUsage::default()
            };
            assert_eq!(budget.usage_at_stop.get(), Some(expected_usage));
            assert_eq!(budget.control.usage(), expected_usage);
            assert_eq!(
                budget.polls.get(),
                match stop {
                    InjectedStop::Cancel => target,
                    InjectedStop::Error | InjectedStop::Panic => target - 1,
                }
            );
            match stop {
                InjectedStop::Error => {
                    assert_eq!(
                        budget.control.stop_reason(),
                        Some(CompilerError::Invalidated)
                    );
                }
                InjectedStop::Cancel => {
                    assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled));
                }
                InjectedStop::Panic => assert_eq!(budget.control.stop_reason(), None),
            }
            assert_eq!(budget.control.usage(), expected_usage);
        }
    }
}

#[test]
fn typed_choice_and_collection_carriers_have_exact_transfer_boundaries() {
    let budget = AdmissionBudget::new(None);
    let mut choices = ExactChoices::new(&budget).unwrap();
    let choice = PrepaidChoice::exact(&budget, 7, "x").unwrap();
    choices.push(&budget, choice).unwrap();
    assert_eq!(choices.values.len(), 1);
    assert_eq!(choices.values[0].0.text, "x");
    assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1]);
    assert_eq!(budget.polls.get(), 5);
    let exact = CompilerUsage {
        work: 5,
        storage: 100,
        ..CompilerUsage::default()
    };
    assert_eq!(budget.control.usage(), exact);
    drop(choices);
    assert_eq!(budget.control.usage(), exact);

    let budget = AdmissionBudget::new(None);
    let mut choices = ReturnedChoices::new(&budget).unwrap();
    let choice = PrepaidChoice::exact(&budget, 7, "x").unwrap();
    choices.push(&budget, choice).unwrap();
    assert_eq!(choices.values.len(), 1);
    assert_eq!(choices.values[0].text, "x");
    assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1]);
    assert_eq!(budget.polls.get(), 6);
    assert_eq!(budget.control.usage(), exact);
    drop(choices);
    assert_eq!(budget.control.usage(), exact);

    let short = control(5, 99);
    let mut choices = ReturnedChoices::new(&short).unwrap();
    let choice = PrepaidChoice::exact(&short, 7, "x").unwrap();
    assert!(matches!(
        choices.push(&short, choice),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(choices.values.is_empty());
    assert_eq!(
        short.usage(),
        CompilerUsage {
            work: 5,
            storage: 68,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn choice_owner_admissions_stop_before_choice_construction() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((1, stop)));
        let run = || PrepaidChoice::exact(&budget, 7, "x");
        match stop {
            InjectedStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)));
            }
            InjectedStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)));
            }
            InjectedStop::Panic => {
                assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
            }
        }
        assert_eq!(budget.admissions.get(), 1);
        budget.assert_unit_admissions(1);
        assert_eq!(
            budget.polls.get(),
            1 + usize::from(matches!(stop, InjectedStop::Cancel))
        );
        let expected = CompilerUsage {
            work: 3,
            storage: 68,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
    }

    for (work, storage, expected) in [
        (
            2,
            68,
            CompilerUsage {
                work: 2,
                storage: 68,
                ..CompilerUsage::default()
            },
        ),
        (
            3,
            67,
            CompilerUsage {
                work: 2,
                storage: 4,
                ..CompilerUsage::default()
            },
        ),
    ] {
        let budget = control(work, storage);
        assert!(matches!(
            PrepaidChoice::exact(&budget, 7, "x"),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(budget.usage(), expected);
    }
}

#[test]
fn empty_choice_text_owns_no_text_retirement_work() {
    let budget = AdmissionBudget::new(None);
    let choice = PrepaidChoice::exact(&budget, 7, "").unwrap();

    assert_eq!(choice.text(), "");
    assert_eq!(&*budget.admitted.borrow(), &[1]);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 1,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    choice.retire(&budget).unwrap();
    assert_eq!(budget.control.usage().work, 2);
}

#[test]
fn shape_frames_admit_before_insertion_and_retire_at_exact_boundaries() {
    let candidate = Ty::Int;
    let expected = Ty::Int;
    let budget = AdmissionBudget::new(None);
    let mut frames = ShapeFrames::new(&budget).unwrap();
    frames.push(&budget, &candidate, &expected).unwrap();
    assert_eq!(frames.values.len(), 1);
    assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1]);
    assert_eq!(budget.polls.get(), 4);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    assert!(frames.pop(&budget).unwrap().is_some());
    assert!(frames.finish_bool(&budget, Ok(true)).unwrap());
    assert_eq!(budget.polls.get(), 7);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 6,
            storage: 96,
            ..CompilerUsage::default()
        }
    );

    let short = control(5, 96);
    let mut frames = ShapeFrames::new(&short).unwrap();
    frames.push(&short, &candidate, &expected).unwrap();
    assert!(frames.pop(&short).unwrap().is_some());
    assert!(matches!(
        frames.finish_bool(&short, Ok(true)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        short.usage(),
        CompilerUsage {
            work: 5,
            storage: 96,
            ..CompilerUsage::default()
        }
    );

    let storage_short = control(3, 95);
    let mut frames = ShapeFrames::new(&storage_short).unwrap();
    assert!(matches!(
        frames.push(&storage_short, &candidate, &expected),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(frames.values.is_empty());
    assert_eq!(
        storage_short.usage(),
        CompilerUsage {
            work: 3,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    for target in 2..=3 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut frames = ShapeFrames::new(&budget).unwrap();
            let mut run = || frames.push(&budget, &candidate, &expected);
            match stop {
                InjectedStop::Error => {
                    assert!(matches!(run(), Err(CompilerError::Invalidated)));
                }
                InjectedStop::Cancel => {
                    assert!(matches!(run(), Err(CompilerError::Cancelled)));
                }
                InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
            }
            assert!(frames.values.is_empty());
            budget.assert_unit_admissions(target);
            assert_eq!(
                budget.polls.get(),
                match stop {
                    InjectedStop::Cancel => target,
                    InjectedStop::Error | InjectedStop::Panic => target - 1,
                }
            );
            let expected = CompilerUsage {
                work: target as u64,
                ..CompilerUsage::default()
            };
            assert_eq!(budget.usage_at_stop.get(), Some(expected));
            assert_eq!(budget.control.usage(), expected);
        }
    }
}

#[test]
fn recoverable_shape_failure_retires_remaining_frames() {
    let candidate = Ty::Int;
    let expected = Ty::Int;
    let budget = AdmissionBudget::new(None);
    let mut frames = ShapeFrames::new(&budget).unwrap();
    frames.push(&budget, &candidate, &expected).unwrap();

    assert_eq!(
        frames.finish_bool(&budget, Err(CompilerError::Invalidated)),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(budget.control.usage().work, 6);
}

#[test]
fn exact_values_precede_calls_ordered_by_arity_effects_and_name() {
    let mut entries = vec![
        entry("omega", Ty::Int, &[]),
        entry("zero", call(0, Ty::Int), &["io"]),
        entry("small", call(1, Ty::Int), &[]),
        entry("alpha", Ty::Int, &[]),
        entry("loud", call(1, Ty::Int), &["io"]),
        entry("two", call(2, Ty::Int), &[]),
        entry("too_many", call(3, Ty::Int), &[]),
        entry("wrong", Ty::Bool, &[]),
        entry("another", call(1, Ty::Int), &[]),
    ];
    for _ in 0..entries.len() {
        let choices = rank(&entries, &Ty::Int, &["io"], None);
        assert_eq!(
            spellings(&choices),
            vec![
                ("alpha", Kind::Exact),
                ("omega", Kind::Exact),
                ("zero()", Kind::Refine),
                ("another(_)", Kind::Refine),
                ("small(_)", Kind::Refine),
                ("loud(_)", Kind::Refine),
                ("two(_, _)", Kind::Refine),
            ]
        );
        entries.rotate_left(1);
    }
}

#[test]
fn the_twenty_result_cap_applies_after_complete_ranking() {
    let entries: Vec<_> = (0..25)
        .rev()
        .map(|index| entry(&format!("value{index:02}"), Ty::Int, &[]))
        .collect();
    let choices = rank(&entries, &Ty::Int, &[], None);
    assert_eq!(
        choices
            .iter()
            .map(|choice| choice.text.clone())
            .collect::<Vec<_>>(),
        (0..20)
            .map(|index| format!("value{index:02}"))
            .collect::<Vec<_>>()
    );
    let mut entries: Vec<_> = entries.into_iter().rev().take(19).collect();
    entries.insert(0, entry("one", call(1, Ty::Int), &[]));
    entries.insert(0, entry("zero", call(0, Ty::Int), &[]));
    let choices = rank(&entries, &Ty::Int, &[], None);
    assert_eq!(choices.len(), 20);
    assert!(
        choices[..19]
            .iter()
            .all(|choice| choice.kind == Kind::Exact)
    );
    assert_eq!(choices[19].text, "zero()");
}

#[test]
fn controlled_choice_lifecycle_has_exact_work_and_storage_boundaries() {
    let entries: Vec<_> = (0..25)
        .rev()
        .map(|index| entry(&format!("value{index:02}"), Ty::Int, &[]))
        .collect();
    let allowed = Vec::new();
    let measured = CompilerControl::new(CompilerProfile::default());
    let choices = rank_in(&measured, &entries, &Ty::Int, &allowed).unwrap();
    assert_eq!(choices.len(), 20);
    let finish_usage = measured.usage();
    retire_choice_collection(&measured, choices).unwrap();
    let complete_usage = measured.usage();
    assert_eq!(
        complete_usage.work - finish_usage.work,
        COLLECTION_SHELL_RETIREMENT_WORK
            + 20 * (COLLECTION_ELEMENT_RETIREMENT_WORK
                + CHOICE_RETIREMENT_WORK
                + TEXT_RETIREMENT_WORK)
    );
    assert_eq!(complete_usage.storage, finish_usage.storage);
    measured.try_publish().unwrap();

    let exact = control(complete_usage.work, complete_usage.storage);
    let choices = rank_in(&exact, &entries, &Ty::Int, &allowed).unwrap();
    retire_choice_collection(&exact, choices).unwrap();
    assert_eq!(exact.usage(), complete_usage);
    exact.try_publish().unwrap();

    let finish_exact = control(finish_usage.work, finish_usage.storage);
    let choices = rank_in(&finish_exact, &entries, &Ty::Int, &allowed).unwrap();
    assert_eq!(finish_exact.usage(), finish_usage);
    assert!(finish_exact.cancel_handle().cancel());
    drop(choices);
    assert_eq!(finish_exact.usage(), finish_usage);
    assert_eq!(finish_exact.try_publish(), Err(CompilerError::Cancelled));

    let finish_one_under = control(finish_usage.work - 1, finish_usage.storage);
    let Err(error) = rank_in(&finish_one_under, &entries, &Ty::Int, &allowed) else {
        panic!("discarded choices require their complete retirement work");
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(finish_one_under.try_publish(), Err(error));

    let retirement_one_under = control(complete_usage.work - 1, complete_usage.storage);
    let choices = rank_in(&retirement_one_under, &entries, &Ty::Int, &allowed).unwrap();
    let error = retire_choice_collection(&retirement_one_under, choices)
        .expect_err("returned choices require their complete retirement work");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(retirement_one_under.try_publish(), Err(error));

    let storage_one_under = control(complete_usage.work, complete_usage.storage - 1);
    let Err(error) = rank_in(&storage_one_under, &entries, &Ty::Int, &allowed) else {
        panic!("choice storage is exact");
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(storage_one_under.try_publish(), Err(error));
}

#[test]
fn choice_text_transfer_retires_records_and_preserves_text_owners() {
    let entries: Vec<_> = (0..25)
        .rev()
        .map(|index| entry(&format!("value{index:02}"), Ty::Int, &[]))
        .collect();
    let allowed = Vec::new();
    let transferred_records = COLLECTION_SHELL_RETIREMENT_WORK
        + 20 * (COLLECTION_ELEMENT_RETIREMENT_WORK + CHOICE_RETIREMENT_WORK);
    let transferred_texts = 20 * TEXT_RETIREMENT_WORK;

    let measured = CompilerControl::new(CompilerProfile::default());
    let choices = rank_in(&measured, &entries, &Ty::Int, &allowed).unwrap();
    let finish_usage = measured.usage();
    let choices = prepare_choice_text_transfer(&measured, choices).unwrap();
    let transfer_usage = measured.usage();
    assert_eq!(transfer_usage.work - finish_usage.work, transferred_records);
    for choice in choices {
        crate::compiler_control::materialize::retire_owned_text(&measured, choice.text).unwrap();
    }
    let complete_usage = measured.usage();
    assert_eq!(complete_usage.work - transfer_usage.work, transferred_texts);
    measured.try_publish().unwrap();

    let exact = control(complete_usage.work, complete_usage.storage);
    let choices = rank_in(&exact, &entries, &Ty::Int, &allowed).unwrap();
    let choices = prepare_choice_text_transfer(&exact, choices).unwrap();
    for choice in choices {
        crate::compiler_control::materialize::retire_owned_text(&exact, choice.text).unwrap();
    }
    assert_eq!(exact.usage(), complete_usage);
    exact.try_publish().unwrap();

    let one_under = control(transfer_usage.work - 1, transfer_usage.storage);
    let choices = rank_in(&one_under, &entries, &Ty::Int, &allowed).unwrap();
    let error = prepare_choice_text_transfer(&one_under, choices)
        .expect_err("choice record transfer requires every aggregate retirement");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerControl::new(CompilerProfile::default());
    let choices = rank_in(&cancelled, &entries, &Ty::Int, &allowed).unwrap();
    let before_transfer = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    let error = prepare_choice_text_transfer(&cancelled, choices)
        .expect_err("cancelled transfer drops its prepaid text owners");
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(cancelled.usage(), before_transfer);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn retained_choice_permits_cover_sticky_cancellation() {
    let expected = Ty::Int;
    let allowed = Vec::new();
    let candidate = entry("answer", Ty::Int, &[]);
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut fits = HoleFits::new_in(&budget, &expected, &allowed, None).unwrap();
    fits.consider_in(
        &budget,
        &Candidate {
            index: 0,
            name: &candidate.name,
            ty: candidate.ty.clone(),
            effects: &candidate.effects,
        },
    )
    .unwrap();
    let retained_usage = budget.usage();
    assert!(retained_usage.work > HOLE_FITS_RETIREMENT_WORK);
    assert!(retained_usage.storage > 0);
    assert!(budget.cancel_handle().cancel());
    assert_eq!(fits.finish_in(&budget), Err(CompilerError::Cancelled));
    assert_eq!(budget.usage(), retained_usage);
    assert_eq!(budget.try_publish(), Err(CompilerError::Cancelled));

    let initially_cancelled = CompilerControl::new(CompilerProfile::default());
    assert!(initially_cancelled.cancel_handle().cancel());
    let error = HoleFits::new_in(&initially_cancelled, &expected, &allowed, None)
        .err()
        .expect("cancelled construction is refused");
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(initially_cancelled.usage(), CompilerUsage::default());
    assert_eq!(initially_cancelled.try_publish(), Err(error));
}

#[test]
fn structural_mismatch_retires_the_pending_shape_walk_exactly() {
    let entries = [entry(
        "wrong",
        Ty::Map(Box::new(Ty::Bool), Box::new(Ty::Int)),
        &[],
    )];
    let expected = Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int));
    let allowed = Vec::new();
    let measured = CompilerControl::new(CompilerProfile::default());
    assert!(
        rank_in(&measured, &entries, &expected, &allowed)
            .unwrap()
            .is_empty()
    );
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();

    let exact = control(usage.work, usage.storage);
    assert!(
        rank_in(&exact, &entries, &expected, &allowed)
            .unwrap()
            .is_empty()
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        control(usage.work - 1, usage.storage),
        control(usage.work, usage.storage - 1),
    ] {
        let Err(error) = rank_in(&limited, &entries, &expected, &allowed) else {
            panic!("the pending shape owner requires its exact boundary");
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.try_publish(), Err(error));
    }
}

#[test]
fn authority_and_enclosing_name_filter_exact_values_and_refinements() {
    let entries = vec![
        entry("inside", Ty::Int, &[]),
        entry("inside", call(0, Ty::Int), &[]),
        entry("broad", Ty::Int, &["fs"]),
        entry("narrow", call(0, Ty::Int), &["fs.read"]),
        entry("mixed", call(0, Ty::Int), &["fs.read", "io"]),
        entry("quiet", Ty::Int, &[]),
    ];
    assert_eq!(
        spellings(&rank(&entries, &Ty::Int, &["fs.read"], Some("inside"))),
        vec![("quiet", Kind::Exact), ("narrow()", Kind::Refine)]
    );
    assert_eq!(
        spellings(&rank(&entries, &Ty::Int, &["fs"], Some("inside"))),
        vec![("broad", Kind::Exact), ("quiet", Kind::Exact)]
    );
}

#[test]
fn selection_and_resolved_candidates_share_the_authority_and_name_contract() {
    let allowed = vec!["fs.read".to_owned()];
    let expected_ty = Ty::Int;
    let cases: [(&str, &[&str], bool); 7] = [
        ("inside", &[], false),
        ("quiet", &[], true),
        ("reader", &["fs.read"], true),
        ("broad", &["fs"], false),
        ("mixed", &["fs.read", "io"], false),
        ("writer", &["fs.write"], false),
        ("duplicate", &["fs.read", "fs.read"], true),
    ];
    for (index, (name, effects, accepted)) in cases.into_iter().enumerate() {
        let effects: Vec<String> = effects.iter().map(|effect| (*effect).to_owned()).collect();
        for (ty, text, kind) in [
            (Ty::Int, name.to_owned(), Kind::Exact),
            (call(0, Ty::Int), format!("{name}()"), Kind::Refine),
        ] {
            let budget = ample_budget();
            let mut fits =
                HoleFits::new_in(&budget, &expected_ty, &allowed, Some("inside")).unwrap();
            assert_eq!(
                fits.accepts_in(&budget, name, &effects).unwrap(),
                accepted,
                "{name}"
            );
            fits.consider_in(
                &budget,
                &Candidate {
                    index,
                    name,
                    ty,
                    effects: &effects,
                },
            )
            .unwrap();
            let expected = if accepted {
                vec![Choice {
                    candidate: index,
                    text,
                    kind,
                }]
            } else {
                vec![]
            };
            assert_eq!(fits.finish_in(&budget).unwrap(), expected, "{name}");
        }
    }
}

#[test]
fn equal_rank_candidates_keep_input_identity_and_are_not_deduplicated() {
    let entries = vec![
        entry("same", call(1, Ty::Int), &["io"]),
        entry("same", Ty::Int, &["fs.read"]),
        entry("same", call(1, Ty::Int), &["fs.read"]),
        entry("same", Ty::Int, &["io"]),
    ];
    let choices = rank(&entries, &Ty::Int, &["io", "fs.read"], None);
    assert_eq!(
        choices
            .iter()
            .map(|choice| choice.candidate)
            .collect::<Vec<_>>(),
        vec![1, 3, 0, 2]
    );
}

#[test]
fn the_refinement_arity_limit_does_not_reject_an_exact_function_value() {
    let entries = vec![entry("wide", call(3, Ty::Int), &[])];
    assert_eq!(
        spellings(&rank(&entries, &call(3, Ty::Int), &[], None)),
        vec![("wide", Kind::Exact)]
    );
    assert!(rank(&entries, &Ty::Int, &[], None).is_empty());
}

#[test]
fn shape_wildcards_are_independent_and_do_not_unify_variables() {
    let repeated = Ty::Tuple(vec![Ty::Param(0), Ty::Param(0)]);
    let concrete = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    assert!(shape_matches(&repeated, &concrete));
    assert!(shape_matches(&concrete, &repeated));
    assert!(shape_matches(&Ty::Error, &concrete));
    assert!(shape_matches(&concrete, &Ty::Error));
    assert!(shape_matches(&Ty::Var(1), &Ty::Var(1)));
    assert!(!shape_matches(&Ty::Var(1), &Ty::Var(2)));
    assert!(!shape_matches(&Ty::Var(1), &Ty::Int));
    assert!(!shape_matches(&Ty::Never, &Ty::Int));
}

#[test]
fn structural_shapes_keep_constructor_nominal_and_arity_identity() {
    for wrap in [Ty::List, Ty::Set, Ty::Deque, Ty::Heap, Ty::Task, Ty::Chan] {
        assert!(shape_matches(
            &wrap(Box::new(Ty::Param(0))),
            &wrap(Box::new(Ty::Bool))
        ));
        assert!(!shape_matches(
            &wrap(Box::new(Ty::Int)),
            &wrap(Box::new(Ty::Bool))
        ));
    }
    assert!(!shape_matches(
        &Ty::List(Box::new(Ty::Int)),
        &Ty::Heap(Box::new(Ty::Int))
    ));
    assert!(shape_matches(
        &Ty::Map(Box::new(Ty::Str), Box::new(Ty::Param(0))),
        &Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool))
    ));
    assert!(!shape_matches(
        &Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int)),
        &Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int))
    ));
    assert!(!shape_matches(&Ty::Tuple(vec![Ty::Param(0)]), &Ty::unit()));
    assert!(!shape_matches(&call(1, Ty::Int), &call(2, Ty::Int)));
    assert!(shape_matches(
        &Ty::Struct(StructId(0), vec![Ty::Param(0)]),
        &Ty::Struct(StructId(0), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Struct(StructId(0), vec![Ty::Param(0)]),
        &Ty::Struct(StructId(1), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Struct(StructId(0), vec![Ty::Param(0)]),
        &Ty::Struct(StructId(0), vec![])
    ));
    assert!(shape_matches(
        &Ty::Enum(EnumId(0), vec![Ty::Param(0)]),
        &Ty::Enum(EnumId(0), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Enum(EnumId(0), vec![Ty::Param(0)]),
        &Ty::Enum(EnumId(1), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Enum(EnumId(0), vec![Ty::Param(0)]),
        &Ty::Enum(EnumId(0), vec![])
    ));
}

#[test]
fn hole_shape_matching_retains_wildcards_at_depth() {
    std::thread::spawn(|| {
        let mut candidate = Ty::Param(0);
        let mut expected = Ty::Int;
        for _ in 0..20_000 {
            candidate = Ty::List(Box::new(candidate));
            expected = Ty::List(Box::new(expected));
        }
        assert!(shape_matches(&candidate, &expected));
        assert!(shape_matches(&expected, &candidate));
        assert!(!shape_matches(&candidate, &Ty::Bool));
    })
    .join()
    .expect("hole matching fits the ordinary thread stack");
}
