use std::cell::{Cell, RefCell};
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

#[repr(C)]
#[derive(Debug)]
struct Account {
    remaining: Cell<u64>,
    minimum: Cell<u64>,
    limit: u64,
}

#[derive(Clone, Debug)]
pub struct GuestMemory(Rc<Account>);

#[derive(Debug)]
#[must_use]
pub struct MemoryCharge {
    memory: GuestMemory,
    bytes: usize,
}

impl MemoryCharge {
    pub(crate) fn split(&mut self, bytes: usize) -> Option<Self> {
        self.bytes = self.bytes.checked_sub(bytes)?;
        Some(Self {
            memory: self.memory.clone(),
            bytes,
        })
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn truncate(&mut self, bytes: usize) {
        let released = self
            .bytes
            .checked_sub(bytes)
            .expect("storage was reserved before allocation");
        self.bytes = bytes;
        self.memory.release(released);
    }

    pub(crate) fn extend(&mut self, mut extra: Self) {
        assert!(Rc::ptr_eq(&self.memory.0, &extra.memory.0));
        self.bytes += std::mem::take(&mut extra.bytes);
    }
}

impl Drop for MemoryCharge {
    fn drop(&mut self) {
        self.memory.release(self.bytes);
    }
}

impl GuestMemory {
    pub fn new(limit: u64) -> Self {
        Self(Rc::new(Account {
            remaining: Cell::new(limit),
            minimum: Cell::new(limit),
            limit,
        }))
    }

    pub fn reserve(&self, task: TaskKey, bytes: usize) -> Result<MemoryCharge, MemoryLimit> {
        self.charge(task, bytes)?;
        Ok(MemoryCharge {
            memory: self.clone(),
            bytes,
        })
    }

    pub(crate) fn refusal(&self, task: TaskKey, bytes: usize) -> MemoryLimit {
        MemoryLimit {
            limit: self.0.limit,
            attempted: self.live().saturating_add(bytes as u64),
            task,
        }
    }

    pub(crate) fn charge(&self, task: TaskKey, bytes: usize) -> Result<(), MemoryLimit> {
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
        let remaining = self.0.remaining.get();
        self.0.minimum.set(self.0.minimum.get().min(remaining));
        self.0.remaining.set(remaining + bytes as u64);
    }

    pub fn limit(&self) -> u64 {
        self.0.limit
    }

    pub fn live(&self) -> u64 {
        self.0.limit - self.0.remaining.get()
    }

    pub fn peak_bytes(&self) -> u64 {
        self.0.limit - self.0.minimum.get().min(self.0.remaining.get())
    }
}

#[cfg(not(target_family = "wasm"))]
impl GuestMemory {
    pub(crate) const REMAINING: i32 = std::mem::offset_of!(Account, remaining) as i32;
    pub(crate) const MINIMUM: i32 = std::mem::offset_of!(Account, minimum) as i32;

    pub(crate) fn account_ptr(&self) -> *const () {
        Rc::as_ptr(&self.0).cast()
    }
}

// A block has three bytes free in its fixed header. One slot holds the
// combined charges of all live blocks from an execution on this thread.
thread_local! {
    static BLOCKS: RefCell<Vec<Option<MemoryCharge>>> = const { RefCell::new(Vec::new()) };
}

#[repr(transparent)]
#[derive(Debug, Default)]
pub(crate) struct BlockOwner(Cell<[u8; 3]>);

impl BlockOwner {
    pub(crate) fn attach(charge: MemoryCharge) -> Self {
        BLOCKS.with_borrow_mut(|slots| {
            let mut vacant = None;
            for (index, slot) in slots.iter_mut().enumerate() {
                if let Some(total) = slot {
                    if Rc::ptr_eq(&total.memory.0, &charge.memory.0) {
                        total.extend(charge);
                        return Self::at(index);
                    }
                } else {
                    vacant = Some(index);
                }
            }
            let index = vacant.unwrap_or(slots.len());
            let owner = Self::at(index);
            if index == slots.len() {
                slots.push(Some(charge));
            } else {
                slots[index] = Some(charge);
            }
            owner
        })
    }

    fn at(index: usize) -> Self {
        if index >= 0xff_ffff {
            std::alloc::handle_alloc_error(std::alloc::Layout::new::<MemoryCharge>());
        }
        let [a, b, c, _] = (index as u32 + 1).to_le_bytes();
        Self(Cell::new([a, b, c]))
    }

    pub(crate) fn attached(&self) -> bool {
        self.0.get() != [0; 3]
    }

    pub(crate) fn assign(&self, charge: MemoryCharge) {
        debug_assert!(!self.attached());
        self.0.set(Self::attach(charge).0.into_inner());
    }

    pub(crate) fn release(&self, bytes: usize) {
        let [a, b, c] = self.0.take();
        let Some(index) = u32::from_le_bytes([a, b, c, 0]).checked_sub(1) else {
            return;
        };
        let _ = BLOCKS.try_with(|blocks| {
            let mut slots = blocks.borrow_mut();
            let slot = &mut slots[index as usize];
            let total = slot.as_mut().expect("a live block retains its account");
            total.bytes = total
                .bytes
                .checked_sub(bytes)
                .expect("each block retires once");
            total.memory.release(bytes);
            if total.bytes == 0 {
                *slot = None;
                while slots.last().is_some_and(Option::is_none) {
                    slots.pop();
                }
            }
        });
    }
}
