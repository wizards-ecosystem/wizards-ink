use std::cell::Cell;
use std::rc::Rc;

use super::{Budget, CallableIdentity, FailureSite, ResourceLimit, TaskKey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryLimit {
    pub limit: u64,
    pub attempted: u64,
    pub task: TaskKey,
}

impl MemoryLimit {
    pub fn at(self, site: FailureSite, callee: CallableIdentity) -> ResourceLimit {
        ResourceLimit {
            budget: Budget::Memory,
            limit: self.limit,
            attempted: self.attempted,
            task: self.task,
            site,
            callee,
        }
    }
}

#[derive(Debug)]
struct Account {
    limit: u64,
    remaining: Cell<u64>,
}

#[derive(Clone, Debug)]
pub struct GuestMemory(Rc<Account>);

#[derive(Debug)]
#[must_use]
pub struct MemoryCharge {
    memory: GuestMemory,
    bytes: usize,
}

impl Drop for MemoryCharge {
    fn drop(&mut self) {
        self.memory.release(self.bytes);
    }
}

impl GuestMemory {
    pub fn new(limit: u64) -> Self {
        Self(Rc::new(Account {
            limit,
            remaining: Cell::new(limit),
        }))
    }

    pub fn reserve(&self, task: TaskKey, bytes: usize) -> Result<MemoryCharge, Box<MemoryLimit>> {
        self.charge(task, bytes)?;
        Ok(MemoryCharge {
            memory: self.clone(),
            bytes,
        })
    }

    pub(crate) fn refusal(&self, task: TaskKey, bytes: usize) -> Box<MemoryLimit> {
        Box::new(MemoryLimit {
            limit: self.0.limit,
            attempted: self.live().saturating_add(bytes as u64),
            task,
        })
    }

    pub(crate) fn charge(&self, task: TaskKey, bytes: usize) -> Result<(), Box<MemoryLimit>> {
        let remaining = self
            .0
            .remaining
            .get()
            .checked_sub(bytes as u64)
            .ok_or_else(|| self.refusal(task, bytes))?;
        self.0.remaining.set(remaining);
        Ok(())
    }

    pub(crate) fn release(&self, bytes: usize) {
        assert!(bytes as u64 <= self.live(), "released memory was live");
        self.0.remaining.set(self.0.remaining.get() + bytes as u64);
    }

    pub fn live(&self) -> u64 {
        self.0.limit - self.0.remaining.get()
    }

    pub(crate) fn remaining_ptr(&self) -> *mut u64 {
        self.0.remaining.as_ptr()
    }
}
