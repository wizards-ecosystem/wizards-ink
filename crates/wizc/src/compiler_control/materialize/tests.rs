use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OwnerEvent {
    Admitted(u64),
    Polled,
    Created,
    Dropped,
}

struct RecordingBudget {
    control: CompilerControl,
    events: Rc<RefCell<Vec<OwnerEvent>>>,
    cancel_after_admission: bool,
}

impl RecordingBudget {
    fn new(work: u64, cancel_after_admission: bool) -> Self {
        Self {
            control: CompilerControl::new(
                CompilerLimits {
                    work,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            ),
            events: Rc::default(),
            cancel_after_admission,
        }
    }
}

impl Budget for RecordingBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.events.borrow_mut().push(OwnerEvent::Polled);
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.charge_work(work)?;
        self.events.borrow_mut().push(OwnerEvent::Admitted(work));
        if self.cancel_after_admission {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct DropOwner(Rc<RefCell<Vec<OwnerEvent>>>);

impl Drop for DropOwner {
    fn drop(&mut self) {
        self.0.borrow_mut().push(OwnerEvent::Dropped);
    }
}

struct RetirementPollBudget {
    control: CompilerControl,
    stop: InjectedStop,
    target: usize,
    polls: Cell<usize>,
}

impl Budget for RetirementPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.target {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    assert!(self.control.cancel_handle().cancel());
                }
                InjectedStop::Panic => panic!("collection retirement poll"),
            }
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[derive(Debug)]
struct IndexedDropOwner {
    index: usize,
    drops: Rc<RefCell<Vec<usize>>>,
}

impl Drop for IndexedDropOwner {
    fn drop(&mut self) {
        self.drops.borrow_mut().push(self.index);
    }
}

fn panic_with_owner(owner: DropOwner) -> DropOwner {
    let _owner = owner;
    panic!("owner construction panicked");
}

fn indexed_owners(drops: &Rc<RefCell<Vec<usize>>>) -> Vec<IndexedDropOwner> {
    (0..3)
        .map(|index| IndexedDropOwner {
            index,
            drops: Rc::clone(drops),
        })
        .collect()
}

fn assert_each_owner_dropped_once(drops: &Rc<RefCell<Vec<usize>>>) {
    let mut drops = drops.borrow().clone();
    drops.sort_unstable();
    assert_eq!(drops, [0, 1, 2]);
}

#[test]
fn retirement_permit_creates_an_owner_at_the_exact_limit() {
    let budget = RecordingBudget::new(3, false);
    let events = Rc::clone(&budget.events);
    let prepaid = RetirementPermit::new(&budget, 3).unwrap().create(|| {
        events.borrow_mut().push(OwnerEvent::Created);
        17
    });

    assert_eq!(prepaid.into_inner(), 17);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        budget.events.borrow().as_slice(),
        &[
            OwnerEvent::Admitted(3),
            OwnerEvent::Polled,
            OwnerEvent::Created
        ]
    );
}

#[test]
fn retirement_permit_refuses_one_under_without_starting_the_owner() {
    let budget = RecordingBudget::new(2, false);
    let created = Cell::new(false);
    let result = RetirementPermit::new(&budget, 3).map(|permit| {
        permit
            .create(|| {
                created.set(true);
                17
            })
            .into_inner()
    });

    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    assert!(!created.get());
    assert_eq!(budget.control.usage(), CompilerUsage::default());
    assert!(budget.events.borrow().is_empty());
}

#[test]
fn retirement_permit_observes_cancellation_after_admission() {
    let budget = RecordingBudget::new(3, true);
    let created = Cell::new(false);
    let result = RetirementPermit::new(&budget, 3).map(|permit| {
        permit
            .create(|| {
                created.set(true);
                17
            })
            .into_inner()
    });

    assert_eq!(result, Err(CompilerError::Cancelled));
    assert!(!created.get());
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        budget.events.borrow().as_slice(),
        &[OwnerEvent::Admitted(3), OwnerEvent::Polled]
    );
}

#[test]
fn prepaid_drops_its_owner_after_admission_and_creation() {
    let budget = RecordingBudget::new(1, false);
    let events = Rc::clone(&budget.events);
    let owner_events = Rc::clone(&events);
    let prepaid = RetirementPermit::new(&budget, 1).unwrap().create(|| {
        events.borrow_mut().push(OwnerEvent::Created);
        DropOwner(owner_events)
    });

    assert_eq!(
        budget.events.borrow().as_slice(),
        &[
            OwnerEvent::Admitted(1),
            OwnerEvent::Polled,
            OwnerEvent::Created
        ]
    );
    drop(prepaid);
    assert_eq!(
        budget.events.borrow().as_slice(),
        &[
            OwnerEvent::Admitted(1),
            OwnerEvent::Polled,
            OwnerEvent::Created,
            OwnerEvent::Dropped,
        ]
    );
}

#[test]
fn constructor_panic_drops_the_owner_after_its_admission() {
    let budget = RecordingBudget::new(1, false);
    let events = Rc::clone(&budget.events);
    let owner_events = Rc::clone(&events);
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _prepaid = RetirementPermit::new(&budget, 1).unwrap().create(|| {
            events.borrow_mut().push(OwnerEvent::Created);
            panic_with_owner(DropOwner(owner_events))
        });
    }));

    assert!(result.is_err());
    assert_eq!(
        budget.events.borrow().as_slice(),
        &[
            OwnerEvent::Admitted(1),
            OwnerEvent::Polled,
            OwnerEvent::Created,
            OwnerEvent::Dropped,
        ]
    );
}

#[test]
fn appending_formatted_text_keeps_one_capacity_owner_across_refusal() {
    let meter = CompilerControl::new(
        CompilerLimits {
            work: 9,
            storage: 8,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut output = String::new();
    let mut capacity = 0;
    append_format(&meter, &mut output, &mut capacity, format_args!("ab")).unwrap();
    assert_eq!((output.as_str(), capacity), ("ab", 4));
    append_format(&meter, &mut output, &mut capacity, format_args!("cd")).unwrap();
    assert_eq!((output.as_str(), capacity), ("abcd", 4));
    append_format(&meter, &mut output, &mut capacity, format_args!("e")).unwrap();
    assert_eq!((output.as_str(), capacity), ("abcde", 8));
    assert_eq!(meter.usage().work, 9);
    assert_eq!(meter.usage().storage, 8);
    let error = append_format(&meter, &mut output, &mut capacity, format_args!("f")).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!((output.as_str(), capacity), ("abcde", 8));
    assert_eq!(
        append_format(&meter, &mut output, &mut capacity, format_args!("")),
        Err(error)
    );
}

#[test]
fn formatted_append_preserves_partial_progress_and_first_error() {
    struct MustNotRender;
    impl fmt::Display for MustNotRender {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("a cancelled formatter must not start");
        }
    }
    struct Chunks;
    impl fmt::Display for Chunks {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("ab")?;
            formatter.write_str("cde")?;
            panic!("formatting must stop at its first refused write");
        }
    }
    let meter = CompilerControl::new(
        CompilerLimits {
            work: 2,
            storage: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut output = String::new();
    let mut capacity = 0;
    let error =
        append_format(&meter, &mut output, &mut capacity, format_args!("{Chunks}")).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(meter.poll(), Err(error));
    assert_eq!((output.as_str(), capacity), ("ab", 4));

    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        append_format(
            &cancelled,
            &mut output,
            &mut capacity,
            format_args!("{MustNotRender}")
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!((output.as_str(), capacity), ("ab", 4));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn first_nonempty_owned_text_charge_is_atomic_with_materialization() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 3,
            storage: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let text = copy_prepaid_text(&exact, "x").unwrap();
    assert_eq!(text, "x");
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 2,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    retire_owned_text(&exact, text).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 3,
            storage: 4,
            ..CompilerUsage::default()
        }
    );

    for limits in [
        CompilerLimits {
            work: 1,
            storage: 4,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 2,
            storage: 3,
            ..CompilerLimits::V1
        },
    ] {
        let refused = CompilerControl::new(limits.validate().unwrap());
        assert!(matches!(
            copy_prepaid_text(&refused, "x"),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(refused.usage(), CompilerUsage::default());
    }
}

#[test]
fn empty_owned_text_construction_formatting_and_retirement_cost_no_work() {
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());

    assert_eq!(copy_prepaid_text(&budget, "").unwrap(), "");
    assert_eq!(format_prepaid_text(&budget, format_args!("")).unwrap(), "");
    retire_text(&budget, "").unwrap();

    assert_eq!(budget.usage(), CompilerUsage::default());
}

#[test]
fn owned_text_admits_one_owner_across_multiple_appends() {
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let mut text = PrepaidTextBuffer::default();

    text.append(&budget, "").unwrap();
    assert_eq!(budget.usage(), CompilerUsage::default());
    text.append(&budget, "a").unwrap();
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 2,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    text.append(&budget, "").unwrap();
    text.append(&budget, "b").unwrap();
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 3,
            storage: 4,
            ..CompilerUsage::default()
        }
    );

    let text = text.into_inner();
    assert_eq!(text, "ab");
    retire_owned_text(&budget, text).unwrap();
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 4,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn owned_format_ignores_empty_chunks_until_text_exists() {
    struct EmptyThenText;

    impl fmt::Display for EmptyThenText {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("")?;
            formatter.write_str("")?;
            formatter.write_str("x")
        }
    }

    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert_eq!(
        format_prepaid_text(&budget, format_args!("{EmptyThenText}")).unwrap(),
        "x"
    );
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 2,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn cancelled_owned_text_does_not_start_copying_or_formatting() {
    struct MustNotFormat;

    impl fmt::Display for MustNotFormat {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("cancelled owned formatting started")
        }
    }

    let copy = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(copy.cancel_handle().cancel());
    assert_eq!(copy_prepaid_text(&copy, "x"), Err(CompilerError::Cancelled));
    assert_eq!(copy.usage(), CompilerUsage::default());

    let format = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(format.cancel_handle().cancel());
    assert_eq!(
        format_prepaid_text(&format, format_args!("{MustNotFormat}")),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(format.usage(), CompilerUsage::default());
}

#[test]
fn shared_prepaid_push_publishes_only_after_exact_shell_and_slot_admission() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 2,
            storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut values = Vec::new();
    let mut capacity = 0;
    push_admitting_shell(&exact, &mut values, &mut capacity, 7).unwrap();
    assert_eq!(values, [7]);
    assert_eq!(capacity, 4);

    for limits in [
        CompilerLimits {
            work: 1,
            storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 2,
            storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES - 1,
            ..CompilerLimits::V1
        },
    ] {
        let refused = CompilerControl::new(limits.validate().unwrap());
        let mut values = Vec::new();
        let mut capacity = 0;
        assert!(matches!(
            push_admitting_shell(&refused, &mut values, &mut capacity, 7),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(values.is_empty());
        assert_eq!(capacity, 0);
    }
}

#[test]
fn post_materialization_poll_stops_do_not_publish_owned_text() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = RetirementPollBudget {
            control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
            stop,
            target: 1,
            polls: Cell::new(0),
        };
        let run = || copy_prepaid_text(&budget, "x");

        match stop {
            InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(budget.polls.get(), 1);
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 2,
                storage: 4,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn formatter_panic_after_a_write_drops_an_admitted_owned_text() {
    struct WriteThenPanic;

    impl fmt::Display for WriteThenPanic {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("x")?;
            panic!("formatter panicked after writing")
        }
    }

    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = format_prepaid_text(&budget, format_args!("{WriteThenPanic}"));
    }));

    assert!(result.is_err());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 2,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(budget.poll(), Err(CompilerError::Invalidated));
    assert_eq!(budget.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn collection_retirement_bills_only_owners_that_exist() {
    let absent = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    retire_collection(&absent, std::iter::empty::<()>(), false, |_, ()| Ok(())).unwrap();
    assert_eq!(absent.usage(), CompilerUsage::default());

    let empty = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    retire_collection(&empty, std::iter::empty::<()>(), true, |_, ()| Ok(())).unwrap();
    assert_eq!(
        empty.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );

    let values = [3, 5];
    let scalar = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    retire_collection(&scalar, values.iter(), true, |_, _| Ok(())).unwrap();
    assert_eq!(
        scalar.usage(),
        CompilerUsage {
            work: 3,
            ..CompilerUsage::default()
        }
    );

    let with_children = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    retire_collection(&with_children, values.iter(), true, |meter, _| {
        meter.work(5)
    })
    .unwrap();
    assert_eq!(
        with_children.usage(),
        CompilerUsage {
            work: 3 + 2 * 5,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn incremental_collection_retirement_has_exact_shell_and_element_boundaries() {
    for retire in [
        retire_collection_shell_owner as fn(&CompilerControl) -> Result<(), CompilerError>,
        retire_collection_element_owner,
    ] {
        let exact = CompilerControl::new(
            CompilerLimits {
                work: 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        retire(&exact).unwrap();
        assert_eq!(exact.usage().work, 1);

        let one_under = CompilerControl::new(
            CompilerLimits {
                work: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            retire(&one_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(one_under.usage(), CompilerUsage::default());

        let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(retire(&cancelled), Err(CompilerError::Cancelled));
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }
}

#[test]
fn collection_retirement_accepts_slice_map_and_range_iterators() {
    let slice = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let values = [8, 13];
    let mut seen = Vec::new();
    retire_collection(&slice, values.iter(), true, |_, value| {
        seen.push(*value);
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, [8, 13]);
    assert_eq!(slice.usage().work, 3);

    let map = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let values = HashMap::from([("left", 21), ("right", 34)]);
    let mut seen = Vec::new();
    retire_collection(&map, values.values(), true, |_, value| {
        seen.push(*value);
        Ok(())
    })
    .unwrap();
    seen.sort_unstable();
    assert_eq!(seen, [21, 34]);
    assert_eq!(map.usage().work, 3);

    let range = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let mut seen = Vec::new();
    retire_collection(&range, 4..7, true, |_, value| {
        seen.push(value);
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, [4, 5, 6]);
    assert_eq!(range.usage().work, 4);
}

#[test]
fn admitted_collection_core_charges_the_exact_shell_and_slot_work() {
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 3,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut visited = Vec::new();

    retire_admitted_collection(
        [8, 13].into_iter(),
        |work| budget.work(work),
        |value| {
            visited.push(value);
            Ok(())
        },
        || budget.poll(),
    )
    .unwrap();

    assert_eq!(visited, [8, 13]);
    assert_eq!(budget.usage().work, 3);
}

#[test]
fn admitted_collection_core_refuses_one_under_before_the_next_element() {
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 2,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut visited = Vec::new();

    let error = retire_admitted_collection(
        [8, 13].into_iter(),
        |work| budget.work(work),
        |value| {
            visited.push(value);
            Ok(())
        },
        || budget.poll(),
    )
    .unwrap_err();

    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(visited, [8]);
    assert_eq!(budget.usage().work, 2);
}

#[test]
fn admitted_collection_core_propagates_abnormal_final_polls() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = RetirementPollBudget {
            control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
            stop,
            target: 1,
            polls: Cell::new(0),
        };
        let visited = Cell::new(0);
        let run = || {
            retire_admitted_collection(
                [8, 13].into_iter(),
                |work| budget.work(work),
                |_| {
                    visited.set(visited.get() + 1);
                    Ok(())
                },
                || budget.poll(),
            )
        };

        match stop {
            InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(visited.get(), 2);
        assert_eq!(budget.polls.get(), 1);
        assert_eq!(budget.control.usage().work, 3);
    }
}

#[test]
fn finish_collection_polls_before_starting_retirement() {
    let drops = Rc::new(RefCell::new(Vec::new()));
    let visited = Cell::new(0);
    let budget = RetirementPollBudget {
        control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
        stop: InjectedStop::Error,
        target: 1,
        polls: Cell::new(0),
    };

    let result = finish_collection(&budget, indexed_owners(&drops), true, Ok(()), |_, _| {
        visited.set(visited.get() + 1);
        Ok(())
    });

    assert_eq!(result, Err(CompilerError::Invalidated));
    assert_eq!(budget.polls.get(), 1);
    assert_eq!(budget.control.usage(), CompilerUsage::default());
    assert_eq!(visited.get(), 0);
    assert_each_owner_dropped_once(&drops);
}

#[test]
fn collection_retirement_refuses_an_element_before_its_callback() {
    let drops = Rc::new(RefCell::new(Vec::new()));
    let visited = RefCell::new(Vec::new());
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );

    let error = finish_collection(
        &budget,
        indexed_owners(&drops),
        true,
        Ok(()),
        |meter, owner| {
            visited.borrow_mut().push(owner.index);
            meter.work(2)
        },
    )
    .unwrap_err();

    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(&*visited.borrow(), &[0]);
    assert_eq!(budget.usage().work, 4);
    assert_each_owner_dropped_once(&drops);
}

#[test]
fn callback_stops_drop_the_current_and_unvisited_elements_once() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let drops = Rc::new(RefCell::new(Vec::new()));
        let visited = RefCell::new(Vec::new());
        let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        let run = || {
            finish_collection(
                &budget,
                indexed_owners(&drops),
                true,
                Ok(()),
                |meter, owner| {
                    visited.borrow_mut().push(owner.index);
                    match stop {
                        InjectedStop::Error => Err(meter.stop_error(CompilerError::Invalidated)),
                        InjectedStop::Cancel => {
                            assert!(budget.cancel_handle().cancel());
                            meter.poll()
                        }
                        InjectedStop::Panic => panic!("collection element retirement"),
                    }
                },
            )
        };
        match stop {
            InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(&*visited.borrow(), &[0]);
        assert_each_owner_dropped_once(&drops);
    }
}

#[test]
fn final_retirement_poll_stops_drop_every_element_once() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let drops = Rc::new(RefCell::new(Vec::new()));
        let visited = RefCell::new(Vec::new());
        let budget = RetirementPollBudget {
            control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
            stop,
            target: 2,
            polls: Cell::new(0),
        };
        let run = || {
            finish_collection(&budget, indexed_owners(&drops), true, Ok(()), |_, owner| {
                visited.borrow_mut().push(owner.index);
                Ok(())
            })
        };
        match stop {
            InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(&*visited.borrow(), &[0, 1, 2]);
        assert_each_owner_dropped_once(&drops);
    }
}
