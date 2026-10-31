use super::*;

use std::hash::BuildHasherDefault;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::db::arena::tests::{Fault, ProbeBudget};

/// Work a fresh bucket costs over pushing into an existing one: the shell's
/// retirement admission; the map already had room for it.
const PLAIN_FRESH_BUCKET_WORK: u64 = 1;

type Colliding = Interner<BuildHasherDefault<Collision>>;
type Plain = Interner<RandomState>;

#[derive(Default)]
pub(in crate::db) struct Collision;

impl Hasher for Collision {
    fn finish(&self) -> u64 {
        0
    }

    fn write(&mut self, _: &[u8]) {}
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

fn generous() -> CompilerControl {
    control(1_000_000, 1_000_000)
}

fn claim<S: BuildHasher>(
    interner: &mut Interner<S>,
    budget: &dyn Budget,
    text: &str,
) -> Result<TextHandle, CompilerError> {
    let text: Arc<str> = Arc::from(text);
    let fingerprint = interner.fingerprint(budget, &text)?;
    let found = interner.find(budget, fingerprint, &text)?;
    interner.claim(budget, fingerprint, &text, found)
}

fn snapshot<S: BuildHasher>(interner: &Interner<S>) -> (usize, usize, usize) {
    (
        interner.live(),
        interner.free_slots(),
        interner.buckets.len(),
    )
}

fn insertion_usage() -> CompilerUsage {
    let budget = generous();
    let mut interner = Plain::default();
    claim(&mut interner, &budget, "ab").unwrap();
    budget.usage()
}

fn insertion_boundaries(colliding: bool) -> (usize, usize) {
    let probe = ProbeBudget::new(generous(), Fault::None);
    if colliding {
        let mut interner = Colliding::default();
        claim(&mut interner, &probe, "aaaa").unwrap();
        claim(&mut interner, &probe, "aaab").unwrap();
    } else {
        let mut interner = Plain::default();
        claim(&mut interner, &probe, "aaaa").unwrap();
    }
    (probe.charges.get(), probe.polls.get())
}

#[test]
fn equal_texts_share_one_record_until_every_owner_releases() {
    let budget = generous();
    let mut interner = Plain::default();
    let first = claim(&mut interner, &budget, "wizard").unwrap();
    let again = claim(&mut interner, &budget, "wizard").unwrap();
    assert_eq!(first, again);
    let other = claim(&mut interner, &budget, "wizards").unwrap();
    assert_ne!(first, other);
    assert_eq!(snapshot(&interner), (2, 0, 2));
    assert_eq!(interner.resolve(&budget, first).unwrap().as_ref(), "wizard");
    interner.release(first);
    assert_eq!(snapshot(&interner), (2, 0, 2));
    interner.release(again);
    assert_eq!(snapshot(&interner), (1, 1, 1));
    assert_eq!(
        interner.resolve(&generous(), first),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(
        interner.resolve(&budget, other).unwrap().as_ref(),
        "wizards"
    );
}

#[test]
fn fingerprints_charge_each_byte_once_plus_two() {
    for text in ["", "a", "wizard", &"x".repeat(200)] {
        let budget = generous();
        fingerprint(&budget, &RandomState::new(), text).unwrap();
        assert_eq!(budget.usage().work, u64::try_from(text.len()).unwrap() + 2);
    }
}

#[test]
fn forced_collisions_resolve_by_metered_byte_equality() {
    let plain_budget = generous();
    let mut plain = Plain::default();
    claim(&mut plain, &plain_budget, "aaaa").unwrap();
    let before = plain_budget.usage();
    let plain_second = claim(&mut plain, &plain_budget, "aaab").unwrap();
    let plain_bill = plain_budget.usage().checked_sub(before).unwrap();

    let colliding_budget = generous();
    let mut colliding = Colliding::default();
    let first = claim(&mut colliding, &colliding_budget, "aaaa").unwrap();
    let before = colliding_budget.usage();
    let second = claim(&mut colliding, &colliding_budget, "aaab").unwrap();
    let colliding_bill = colliding_budget.usage().checked_sub(before).unwrap();
    assert_ne!(first, second);
    assert_eq!(snapshot(&colliding), (2, 0, 1));
    assert_eq!(snapshot(&plain), (2, 0, 2));
    assert_ne!(plain_second, first);

    // The candidate visit, its resolution and the byte comparison up to the
    // differing fourth byte, against a fresh bucket's shell.
    let comparison = 1 + 1 + (1 + 2 * 4);
    assert_eq!(
        colliding_bill.work,
        plain_bill.work + comparison - PLAIN_FRESH_BUCKET_WORK
    );
    assert!(colliding_bill.storage < plain_bill.storage);
    assert_eq!(
        colliding
            .resolve(&colliding_budget, second)
            .unwrap()
            .as_ref(),
        "aaab"
    );
}

#[test]
fn warm_lookup_cost_is_independent_of_the_other_texts_lengths() {
    let alone = generous();
    let mut interner = Plain::default();
    claim(&mut interner, &alone, "short").unwrap();
    let before = alone.usage();
    claim(&mut interner, &alone, "short").unwrap();
    let warm_alone = alone.usage().checked_sub(before).unwrap();

    let crowded = generous();
    let mut interner = Plain::default();
    for length in [1_000, 10_000] {
        claim(&mut interner, &crowded, &"y".repeat(length)).unwrap();
    }
    claim(&mut interner, &crowded, "short").unwrap();
    let before = crowded.usage();
    claim(&mut interner, &crowded, "short").unwrap();
    let warm_crowded = crowded.usage().checked_sub(before).unwrap();

    assert_eq!(warm_alone, warm_crowded);
    // Fingerprint, bucket lookup, the candidate's visit and resolution, the
    // byte comparison, and the scalar retention.
    assert_eq!(
        warm_alone,
        CompilerUsage {
            work: (5 + 2) + 9 + 1 + 1 + (1 + 2 * 5) + 2,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn insertion_refuses_exact_one_under_without_a_record_or_bucket() {
    let usage = insertion_usage();
    for (work, storage) in [
        (usage.work, usage.storage),
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let budget = control(work, storage);
        let mut interner = Plain::default();
        let result = claim(&mut interner, &budget, "ab");
        if (work, storage) == (usage.work, usage.storage) {
            result.unwrap();
            assert_eq!(snapshot(&interner), (1, 0, 1));
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!((interner.live(), interner.buckets.len()), (0, 0));
            assert_eq!(budget.stop_reason(), Some(error));
        }
    }
}

#[test]
fn cancellation_at_each_insertion_boundary_publishes_nothing() {
    let (charges, polls) = insertion_boundaries(false);
    for fault in ProbeBudget::faults(charges, polls) {
        let probe = ProbeBudget::new(generous(), fault);
        let mut interner = Plain::default();
        assert_eq!(
            claim(&mut interner, &probe, "aaaa").err().unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!((interner.live(), interner.buckets.len()), (0, 0));
    }
}

#[test]
fn cancellation_while_growing_a_bucket_keeps_its_members() {
    let (charges, polls) = insertion_boundaries(true);
    let (first_charges, first_polls) = insertion_boundaries(false);
    for fault in ProbeBudget::faults(charges, polls) {
        let earlier = match fault {
            Fault::CancelAfterCharge(target) => target <= first_charges,
            Fault::CancelBeforePoll(target) => target <= first_polls,
            Fault::None | Fault::PanicAfterCharge(_) => unreachable!(),
        };
        if earlier {
            continue;
        }
        let probe = ProbeBudget::new(generous(), fault);
        let mut interner = Colliding::default();
        let first = claim(&mut interner, &probe, "aaaa").unwrap();
        assert_eq!(
            claim(&mut interner, &probe, "aaab").err().unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!(snapshot(&interner), (1, 0, 1));
        assert_eq!(
            interner.buckets.candidates(&generous(), 0).unwrap(),
            [first]
        );
    }
}

#[test]
fn a_panic_after_a_charge_publishes_nothing() {
    let (charges, _) = insertion_boundaries(false);
    for target in 1..=charges {
        let probe = ProbeBudget::new(generous(), Fault::PanicAfterCharge(target));
        let mut interner = Plain::default();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _ = claim(&mut interner, &probe, "aaaa");
        }));
        assert!(result.is_err());
        assert_eq!((interner.live(), interner.buckets.len()), (0, 0));
    }
}

#[test]
fn releasing_removes_bucket_entries_and_keeps_the_moved_positions_right() {
    let budget = generous();
    let mut interner = Colliding::default();
    let a = claim(&mut interner, &budget, "a").unwrap();
    let b = claim(&mut interner, &budget, "b").unwrap();
    let c = claim(&mut interner, &budget, "c").unwrap();
    assert_eq!(interner.buckets.candidates(&budget, 0).unwrap(), [a, b, c]);
    interner.release(a);
    assert_eq!(interner.buckets.candidates(&budget, 0).unwrap(), [c, b]);
    interner.release(c);
    assert_eq!(interner.buckets.candidates(&budget, 0).unwrap(), [b]);
    assert_eq!(claim(&mut interner, &budget, "b").unwrap(), b);
    interner.release(b);
    interner.release(b);
    assert_eq!(snapshot(&interner), (0, 3, 0));
    let again = claim(&mut interner, &budget, "b").unwrap();
    assert_ne!(again, b);
    assert_eq!(snapshot(&interner), (1, 2, 1));
}

#[test]
fn bucket_growth_is_charged_before_the_entry_exists() {
    let budget = generous();
    let mut interner = Colliding::default();
    for text in ["a", "b", "c", "d", "e"] {
        claim(&mut interner, &budget, text).unwrap();
    }
    let measured = budget.usage();
    assert_eq!(snapshot(&interner), (5, 0, 1));

    let exact = control(measured.work, measured.storage);
    let mut interner = Colliding::default();
    for text in ["a", "b", "c", "d", "e"] {
        claim(&mut interner, &exact, text).unwrap();
    }
    assert_eq!(exact.usage(), measured);

    for (work, storage) in [
        (measured.work - 1, measured.storage),
        (measured.work, measured.storage - 1),
    ] {
        let short = control(work, storage);
        let mut interner = Colliding::default();
        let mut inserted = 0;
        for text in ["a", "b", "c", "d", "e"] {
            match claim(&mut interner, &short, text) {
                Ok(_) => inserted += 1,
                Err(error) => {
                    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                    break;
                }
            }
        }
        assert!(inserted < 5);
        assert_eq!(interner.live(), inserted);
        assert_eq!(
            interner.buckets.candidates(&generous(), 0).unwrap().len(),
            inserted
        );
    }
}
