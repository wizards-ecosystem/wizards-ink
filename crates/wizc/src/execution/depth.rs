use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    CallAdmission, CallableIdentity, ExecutionProfile, FailureSite, ResourceLimit, TaskKey,
};

pub(crate) struct CallDepth {
    profile: ExecutionProfile,
    active: u32,
    identity: u64,
}

#[derive(Debug)]
#[must_use]
pub(crate) struct CallPermit {
    identity: u64,
    depth: u32,
}

/// Distinguishes every task execution's call depth, so a permit retires only
/// in the execution that admitted it.
static IDENTITIES: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
#[must_use]
pub(crate) enum CallOwnership {
    Guest(CallPermit),
    Cleanup,
    Synthetic,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DepthRefusal {
    pub limit: u32,
    pub attempted: u64,
}

impl CallDepth {
    pub(crate) fn new(profile: ExecutionProfile) -> Self {
        Self {
            profile,
            active: 0,
            identity: IDENTITIES.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub(crate) fn profile(&self) -> ExecutionProfile {
        self.profile
    }

    pub(crate) fn active(&self) -> u32 {
        self.active
    }

    pub(crate) fn admit(&mut self) -> Result<CallPermit, DepthRefusal> {
        let limit = self.profile.max_call_depth();
        if self.active >= limit {
            return Err(DepthRefusal {
                limit,
                attempted: u64::from(self.active) + 1,
            });
        }
        self.active += 1;
        Ok(CallPermit {
            identity: self.identity,
            depth: self.active,
        })
    }

    pub(crate) fn enter(
        &mut self,
        admission: CallAdmission,
    ) -> Result<CallOwnership, DepthRefusal> {
        match admission {
            CallAdmission::Guest => self.admit().map(CallOwnership::Guest),
            CallAdmission::Cleanup => Ok(CallOwnership::Cleanup),
            CallAdmission::Synthetic => Ok(CallOwnership::Synthetic),
        }
    }

    pub(crate) fn retire(&mut self, permit: CallPermit) {
        assert_eq!(
            self.identity, permit.identity,
            "a call permit retires in its original task execution"
        );
        assert_eq!(
            self.active, permit.depth,
            "nested calls retire before their owner"
        );
        self.active -= 1;
    }
}

impl CallOwnership {
    pub(crate) fn retire(self, depth: &mut CallDepth) {
        if let Self::Guest(permit) = self {
            depth.retire(permit);
        }
    }
}

impl DepthRefusal {
    pub(crate) fn at(
        self,
        task: TaskKey,
        site: FailureSite,
        callee: CallableIdentity,
    ) -> ResourceLimit {
        ResourceLimit {
            limit: self.limit,
            attempted: self.attempted,
            task,
            site,
            callee,
        }
    }
}

#[cfg(test)]
mod tests {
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
}
