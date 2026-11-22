use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    Budget, CallAdmission, CallableIdentity, ExecutionProfile, FailureSite, ResourceLimit, TaskKey,
};

/// Distinguishes every task execution's call depth, so a permit retires only where it was admitted.
static IDENTITIES: AtomicU64 = AtomicU64::new(0);

pub(crate) struct CallDepth {
    profile: ExecutionProfile,
    active: u32,
    identity: u64,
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

    #[expect(
        clippy::needless_pass_by_value,
        reason = "a permit is consumed by retiring it"
    )]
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

#[derive(Debug)]
#[must_use]
pub(crate) struct CallPermit {
    identity: u64,
    depth: u32,
}

#[derive(Debug)]
#[must_use]
pub(crate) enum CallOwnership {
    Guest(CallPermit),
    Cleanup,
    Synthetic,
    Refused,
}

impl CallOwnership {
    pub(crate) fn retire(self, depth: &mut CallDepth) {
        if let Self::Guest(permit) = self {
            depth.retire(permit);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct DepthRefusal {
    pub limit: u32,
    pub attempted: u64,
}

impl DepthRefusal {
    pub(crate) fn at(
        self,
        task: TaskKey,
        site: FailureSite,
        callee: CallableIdentity,
    ) -> ResourceLimit {
        ResourceLimit {
            budget: Budget::CallDepth,
            limit: u64::from(self.limit),
            attempted: self.attempted,
            task,
            site,
            callee,
        }
    }
}
