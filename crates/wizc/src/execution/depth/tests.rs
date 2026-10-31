use super::*;

use crate::execution::{ConfigurationError, ExecutionOptions};

fn owner(limit: u32) -> CallDepth {
    CallDepth::new(
        ExecutionOptions {
            max_call_depth: limit,
        }
        .validate()
        .expect("a supported profile"),
    )
}

#[test]
fn profiles_are_explicit_and_refuse_unsupported_values() {
    assert_eq!(
        ExecutionOptions::default().validate(),
        Ok(ExecutionProfile::default())
    );
    for max_call_depth in [65_537, u32::MAX] {
        assert_eq!(
            ExecutionOptions { max_call_depth }.validate(),
            Err(ConfigurationError::UnsupportedCallDepth {
                requested: max_call_depth,
                supported: 65_536,
            })
        );
    }
}

#[test]
fn transferred_calls_keep_their_place_until_explicit_retirement() {
    let mut depth = owner(2);
    let root = depth.admit().expect("root fits");
    let child = depth.admit().expect("child fits");
    let saved_delivery = CallOwnership::Guest(child);
    assert_eq!(depth.active(), 2);
    assert_eq!(
        depth.admit().expect_err("delivery still owns its permit"),
        DepthRefusal {
            limit: 2,
            attempted: 3,
        }
    );
    saved_delivery.retire(&mut depth);
    let next = depth.admit().expect("the sequential child fits");
    depth.retire(next);
    depth.retire(root);
    assert_eq!(depth.active(), 0);
}

#[test]
fn zero_refusal_and_exempt_entries_do_not_change_occupancy() {
    let mut depth = owner(0);
    assert_eq!(
        depth.admit().expect_err("zero refuses the root"),
        DepthRefusal {
            limit: 0,
            attempted: 1,
        }
    );
    for admission in [CallAdmission::Cleanup, CallAdmission::Synthetic] {
        depth
            .enter(admission)
            .expect("not a guest call")
            .retire(&mut depth);
    }
    CallOwnership::Refused.retire(&mut depth);
    assert_eq!(depth.active(), 0);
}

#[test]
fn the_portable_minimum_has_exact_abstract_admission() {
    let mut depth = owner(65_536);
    let mut permits = Vec::new();
    for _ in 0..65_536 {
        permits.push(depth.admit().expect("within the declared limit"));
    }
    assert_eq!(
        depth.admit().expect_err("the next call exceeds it"),
        DepthRefusal {
            limit: 65_536,
            attempted: 65_537,
        }
    );
    while let Some(permit) = permits.pop() {
        depth.retire(permit);
    }
    assert_eq!(depth.active(), 0);
}

#[test]
#[should_panic(expected = "original task execution")]
fn a_reused_task_slot_cannot_retire_an_earlier_executions_permit() {
    let mut old_execution = owner(1);
    let permit = old_execution.admit().expect("root fits");
    let mut next_execution = owner(1);
    let _next_root = next_execution.admit().expect("new root fits");
    next_execution.retire(permit);
}
