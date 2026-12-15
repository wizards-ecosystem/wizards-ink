use super::abi::{SiteId, Status, TrapKind, UNWINDING};
use super::alloc::Refused;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    Interrupted,
    Panic(String),
    Trap(TrapKind),
    Depth { limit: u32, attempted: u32 },
    Memory(Refused),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub cause: Cause,
    pub trace: Vec<SiteId>,
    pub suppressed: Vec<Self>,
}

#[derive(Default, Debug)]
pub(super) struct Unwind(Vec<Failure>);

impl Unwind {
    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn raise(&mut self, cause: Cause, site: Option<SiteId>) -> Status {
        self.0.push(Failure {
            cause,
            trace: site
                .filter(|&id| id != SiteId::CALLER)
                .into_iter()
                .collect(),
            suppressed: Vec::new(),
        });
        UNWINDING
    }

    pub(super) fn deliver(&mut self, failure: Failure) -> Status {
        self.0.push(failure);
        UNWINDING
    }

    pub(super) fn permanent(&self) -> Option<Failure> {
        let top = self.0.last()?;
        if !matches!(top.cause, Cause::Panic(_) | Cause::Trap(_)) {
            return None;
        }
        let mut failure = top.clone();
        failure.trace.truncate(1);
        Some(failure)
    }

    pub(super) fn replay(&mut self, failure: &Failure) {
        self.0.push(failure.clone());
    }

    pub(super) fn trace(&mut self, site: SiteId) {
        if site == SiteId::CALLER {
            return;
        }
        self.0
            .last_mut()
            .expect("a failure is unwinding")
            .trace
            .push(site);
    }

    pub(super) fn suppress(&mut self) {
        let secondary = self.0.pop().expect("a failed cleanup");
        self.0
            .last_mut()
            .expect("a primary failure")
            .suppressed
            .push(secondary);
    }

    pub(super) fn finish(mut self, status: Status) -> Result<(), Failure> {
        assert_eq!(self.0.len(), usize::from(status == UNWINDING));
        if let Some(failure) = self.0.pop() {
            Err(failure)
        } else {
            assert_eq!(status, super::abi::RETURNED);
            Ok(())
        }
    }
}
