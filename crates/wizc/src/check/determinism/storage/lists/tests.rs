use std::cell::Cell;

use crate::check::determinism::Site;
use crate::check::determinism::storage::{
    AggregateKind, CallableListId, ChannelId, Projection, ValueListId, Workspace,
};
use crate::check::transaction::retire;
use crate::check::types::ModuleId;
use crate::check::world;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::PollBudget;
use crate::compiler_control::materialize::doubles::WorkAdmissionBudget;
use crate::compiler_control::materialize::doubles::assert_stopped;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile};
use crate::span::Span;

fn unlimited() -> CompilerControl {
    CompilerControl::new(CompilerProfile::default())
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

fn assert_value_list_stop(stop: InjectedStop, budget: &dyn Budget, triggered: &Cell<bool>) {
    let seed = unlimited();
    let mut workspace = Workspace::new(&seed).unwrap();
    let first = workspace
        .value_list_push(&seed, ValueListId::EMPTY, Some(1))
        .unwrap();
    let before = workspace.value_list_entry_count();
    let run = || workspace.value_list_push(budget, first, Some(2));
    assert_stopped(stop, run);
    assert!(triggered.get());
    assert_eq!(workspace.value_list_entry_count(), before);
    assert_eq!(workspace.value_list_get(&seed, first, 0), Ok(Some(Some(1))));
    assert_eq!(workspace.value_list_get(&seed, first, 1), Ok(None));
    let retried = workspace.value_list_push(&seed, first, Some(2)).unwrap();
    assert_eq!(
        workspace.value_list_get(&seed, retried, 1),
        Ok(Some(Some(2)))
    );
    retire::finish(&seed, workspace, Ok(())).unwrap();
}

fn stopped_value_list_poll(stop: InjectedStop, target: usize) {
    let budget = PollBudget::new(Some((target, stop)));
    assert_value_list_stop(stop, &budget, &budget.triggered);
}

fn assert_callable_list_stop(stop: InjectedStop, budget: &dyn Budget, triggered: &Cell<bool>) {
    let seed = unlimited();
    let mut workspace = Workspace::new(&seed).unwrap();
    let first = workspace
        .callable_list_push(&seed, CallableListId::EMPTY, Some(1))
        .unwrap();
    let before = workspace.callable_list_entry_count();
    let run = || workspace.callable_list_push(budget, first, Some(2));
    assert_stopped(stop, run);
    assert!(triggered.get());
    assert_eq!(workspace.callable_list_entry_count(), before);
    assert_eq!(
        workspace.callable_list_get(&seed, first, 0),
        Ok(Some(Some(1)))
    );
    assert_eq!(workspace.callable_list_get(&seed, first, 1), Ok(None));
    let retried = workspace.callable_list_push(&seed, first, Some(2)).unwrap();
    assert_eq!(
        workspace.callable_list_get(&seed, retried, 1),
        Ok(Some(Some(2)))
    );
    retire::finish(&seed, workspace, Ok(())).unwrap();
}

fn stopped_callable_list_poll(stop: InjectedStop, target: usize) {
    let budget = PollBudget::new(Some((target, stop)));
    assert_callable_list_stop(stop, &budget, &budget.triggered);
}

fn stopped_callable_list_admission(stop: InjectedStop, target: usize) {
    let budget = WorkAdmissionBudget::new(target, stop);
    assert_callable_list_stop(stop, &budget, &budget.triggered);
}

fn stopped_value_list_admission(stop: InjectedStop, target: usize) {
    let budget = WorkAdmissionBudget::new(target, stop);
    assert_value_list_stop(stop, &budget, &budget.triggered);
}

#[test]
fn value_lists_preserve_order_nested_options_and_visible_length() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let empty = ValueListId::EMPTY;
    let stored_none = workspace.value_list_push(&budget, empty, None).unwrap();
    let two = workspace
        .value_list_push(&budget, stored_none, Some(2))
        .unwrap();
    let three = workspace.value_list_push(&budget, two, Some(3)).unwrap();

    assert_eq!(empty.len(), 0);
    assert_eq!(workspace.value_list_get(&budget, empty, 0), Ok(None));
    assert_eq!(
        workspace.value_list_get(&budget, stored_none, 0),
        Ok(Some(None))
    );
    assert_eq!(workspace.value_list_get(&budget, stored_none, 1), Ok(None));
    assert_eq!(workspace.value_list_get(&budget, three, 0), Ok(Some(None)));
    assert_eq!(
        workspace.value_list_get(&budget, three, 1),
        Ok(Some(Some(2)))
    );
    assert_eq!(
        workspace.value_list_get(&budget, three, 2),
        Ok(Some(Some(3)))
    );

    let shortened = ValueListId {
        root: three.root,
        len: 1,
    };
    assert_eq!(workspace.value_list_get(&budget, shortened, 1), Ok(None));
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn callable_lists_preserve_order_nested_options_and_visible_length() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let empty = CallableListId::EMPTY;
    let stored_none = workspace.callable_list_push(&budget, empty, None).unwrap();
    let two = workspace
        .callable_list_push(&budget, stored_none, Some(2))
        .unwrap();
    let three = workspace.callable_list_push(&budget, two, Some(3)).unwrap();

    assert_eq!(workspace.callable_list_get(&budget, empty, 0), Ok(None));
    assert_eq!(
        workspace.callable_list_get(&budget, stored_none, 0),
        Ok(Some(None))
    );
    assert_eq!(
        workspace.callable_list_get(&budget, stored_none, 1),
        Ok(None)
    );
    assert_eq!(
        workspace.callable_list_get(&budget, three, 0),
        Ok(Some(None))
    );
    assert_eq!(
        workspace.callable_list_get(&budget, three, 1),
        Ok(Some(Some(2)))
    );
    assert_eq!(
        workspace.callable_list_get(&budget, three, 2),
        Ok(Some(Some(3)))
    );

    let shortened = CallableListId {
        root: three.root,
        len: 1,
    };
    assert_eq!(workspace.callable_list_get(&budget, shortened, 1), Ok(None));
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn wide_lists_support_reordered_index_reads() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let mut values = ValueListId::EMPTY;
    let mut callables = CallableListId::EMPTY;
    for index in 0..257usize {
        values = workspace
            .value_list_push(&budget, values, Some(index))
            .unwrap();
        callables = workspace
            .callable_list_push(&budget, callables, Some(index + 1_000))
            .unwrap();
    }

    for index in [256, 0, 129, 1, 255, 64, 192, 17, 128] {
        assert_eq!(
            workspace.value_list_get(&budget, values, index),
            Ok(Some(Some(index)))
        );
        assert_eq!(
            workspace.callable_list_get(&budget, callables, index),
            Ok(Some(Some(index + 1_000)))
        );
    }
    assert_eq!(workspace.value_list_get(&budget, values, 257), Ok(None));
    assert_eq!(
        workspace.callable_list_get(&budget, callables, 257),
        Ok(None)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn aggregate_construction_uses_list_insertion_order() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let mut list = ValueListId::EMPTY;
    for offset in [30, 10, 20] {
        let value = workspace
            .value_created(
                &budget,
                Site::new(module, Span::new(offset, offset + 1)),
                None,
            )
            .unwrap();
        list = workspace.value_list_push(&budget, list, value).unwrap();
    }

    let aggregate = workspace
        .value_from_list(&budget, list, AggregateKind::Fields)
        .unwrap();
    let found: Vec<_> = workspace
        .value_known_entries(aggregate)
        .map(|(path, channel)| {
            let Projection::Field(field) = workspace.path_first(path).unwrap() else {
                panic!("an aggregate field must start its channel path")
            };
            let ChannelId::Created { site, .. } = channel else {
                panic!("the aggregate test only creates local channels")
            };
            (field, site.start)
        })
        .collect();
    assert_eq!(found, [(0, 30), (1, 10), (2, 20)]);
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn value_list_push_has_exact_and_one_under_resource_boundaries() {
    let seed = unlimited();
    let mut measured_workspace = Workspace::new(&seed).unwrap();
    let measured = unlimited();
    measured_workspace
        .value_list_push(&measured, ValueListId::EMPTY, Some(7))
        .unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    retire::finish(&seed, measured_workspace, Ok(())).unwrap();

    let mut exact_workspace = Workspace::new(&seed).unwrap();
    let exact = limited(usage.work, usage.storage);
    exact_workspace
        .value_list_push(&exact, ValueListId::EMPTY, Some(7))
        .unwrap();
    assert_eq!(exact.usage(), usage);
    retire::finish(&seed, exact_workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        let mut workspace = Workspace::new(&seed).unwrap();
        assert!(matches!(
            workspace.value_list_push(&budget, ValueListId::EMPTY, Some(7)),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.value_list_entry_count(), 0);
        let retried = workspace
            .value_list_push(&seed, ValueListId::EMPTY, Some(7))
            .unwrap();
        assert_eq!(
            workspace.value_list_get(&seed, retried, 0),
            Ok(Some(Some(7)))
        );
        retire::finish(&seed, workspace, Ok(())).unwrap();
    }
}

#[test]
fn callable_list_push_has_exact_and_one_under_resource_boundaries() {
    let seed = unlimited();
    let mut measured_workspace = Workspace::new(&seed).unwrap();
    let measured = unlimited();
    measured_workspace
        .callable_list_push(&measured, CallableListId::EMPTY, Some(7))
        .unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    retire::finish(&seed, measured_workspace, Ok(())).unwrap();

    let mut exact_workspace = Workspace::new(&seed).unwrap();
    let exact = limited(usage.work, usage.storage);
    exact_workspace
        .callable_list_push(&exact, CallableListId::EMPTY, Some(7))
        .unwrap();
    assert_eq!(exact.usage(), usage);
    retire::finish(&seed, exact_workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        let mut workspace = Workspace::new(&seed).unwrap();
        assert!(matches!(
            workspace.callable_list_push(&budget, CallableListId::EMPTY, Some(7)),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.callable_list_entry_count(), 0);
        let retried = workspace
            .callable_list_push(&seed, CallableListId::EMPTY, Some(7))
            .unwrap();
        assert_eq!(
            workspace.callable_list_get(&seed, retried, 0),
            Ok(Some(Some(7)))
        );
        retire::finish(&seed, workspace, Ok(())).unwrap();
    }
}

#[test]
fn value_list_updates_are_retryable_after_every_abnormal_poll() {
    let seed = unlimited();
    let mut workspace = Workspace::new(&seed).unwrap();
    let first = workspace
        .value_list_push(&seed, ValueListId::EMPTY, Some(1))
        .unwrap();
    let success = PollBudget::new(None);
    workspace.value_list_push(&success, first, Some(2)).unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);
    retire::finish(&seed, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_value_list_poll(stop, target);
        }
    }
}

#[test]
fn callable_list_updates_are_retryable_after_every_abnormal_poll() {
    let seed = unlimited();
    let mut workspace = Workspace::new(&seed).unwrap();
    let first = workspace
        .callable_list_push(&seed, CallableListId::EMPTY, Some(1))
        .unwrap();
    let success = PollBudget::new(None);
    workspace
        .callable_list_push(&success, first, Some(2))
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);
    retire::finish(&seed, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_callable_list_poll(stop, target);
        }
    }
}

#[test]
fn value_list_updates_are_retryable_after_every_abnormal_admission() {
    let seed = unlimited();
    let mut workspace = Workspace::new(&seed).unwrap();
    let first = workspace
        .value_list_push(&seed, ValueListId::EMPTY, Some(1))
        .unwrap();
    let success = WorkAdmissionBudget::new(usize::MAX, InjectedStop::Error);
    workspace.value_list_push(&success, first, Some(2)).unwrap();
    let admissions = success.seen.get();
    assert!(admissions > 0);
    retire::finish(&seed, workspace, Ok(())).unwrap();

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_value_list_admission(stop, target);
        }
    }
}

#[test]
fn callable_list_updates_are_retryable_after_every_abnormal_admission() {
    let seed = unlimited();
    let mut workspace = Workspace::new(&seed).unwrap();
    let first = workspace
        .callable_list_push(&seed, CallableListId::EMPTY, Some(1))
        .unwrap();
    let success = WorkAdmissionBudget::new(usize::MAX, InjectedStop::Error);
    workspace
        .callable_list_push(&success, first, Some(2))
        .unwrap();
    let admissions = success.seen.get();
    assert!(admissions > 0);
    retire::finish(&seed, workspace, Ok(())).unwrap();

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_callable_list_admission(stop, target);
        }
    }
}
