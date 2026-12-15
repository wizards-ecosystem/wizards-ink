use std::alloc::{Layout, alloc, dealloc};
use std::collections::HashMap;
use std::ptr::NonNull;

use crate::execution::{GuestMemory, MemoryLimit, TaskKey};

const PAGE_BYTES: usize = 64 << 10;
const PAGE_ALIGN: usize = 16;
const SMALL_CLASSES: usize = 32;
const CLASSES: usize = SMALL_CLASSES + 6;
const MAX_CLASS_BYTES: usize = 32 << 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub allocations: u64,
    pub frees: u64,
    pub system_allocations: u64,
    pub reuses: u64,
    pub peak_objects: u64,
    pub live: u64,
    pub peak: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Limit(Box<MemoryLimit>),
    Exhausted,
}

#[derive(Default, Debug)]
struct Class {
    free: Option<NonNull<u8>>,
    page: Option<NonNull<u8>>,
    used: usize,
}

#[derive(Debug)]
pub(super) struct Pool {
    pub(super) memory: GuestMemory,
    task: TaskKey,
    stats: Stats,
    classes: [Class; CLASSES],
    pages: Vec<NonNull<u8>>,
    large: HashMap<NonNull<u8>, Layout>,
}

impl Pool {
    pub(super) fn new(limit: u64) -> Self {
        Self {
            memory: GuestMemory::new(limit),
            task: TaskKey::ROOT,
            stats: Stats::default(),
            classes: std::array::from_fn(|_| Class::default()),
            pages: Vec::new(),
            large: HashMap::new(),
        }
    }

    pub(super) fn stats(&self) -> Stats {
        self.stats
    }

    pub(super) fn resume(&mut self, task: TaskKey) {
        self.task = task;
    }

    pub(super) fn refused(&self, bytes: usize) -> Refused {
        Refused::Limit(Box::new(self.memory.refusal(self.task, bytes)))
    }

    pub(super) fn allocate(&mut self, bytes: usize) -> Result<NonNull<u8>, Refused> {
        if self.stats.allocations == u64::MAX {
            return Err(Refused::Exhausted);
        }
        self.memory
            .charge(self.task, bytes)
            .map_err(|limit| Refused::Limit(Box::new(limit)))?;
        let block = match class_for(bytes) {
            Some((index, size)) => self.small(index, size),
            None => self.system(bytes),
        };
        let ptr = block.inspect_err(|_| self.memory.release(bytes))?;
        self.stats.live += bytes as u64;
        self.stats.peak = self.stats.peak.max(self.stats.live);
        self.stats.allocations += 1;
        self.stats.peak_objects = self
            .stats
            .peak_objects
            .max(self.stats.allocations - self.stats.frees);
        Ok(ptr)
    }

    /// # Safety
    /// `ptr` must be a live allocation from this pool, used on its owner thread, and `bytes`
    /// must equal the request that produced it. No reference to the allocation may remain.
    pub(super) unsafe fn free(&mut self, ptr: NonNull<u8>, bytes: usize) {
        assert!(
            self.stats.frees < self.stats.allocations,
            "an allocation is freed once"
        );
        if let Some((index, size)) = class_for(bytes) {
            let class = &mut self.classes[index];
            let next = class.free.map_or(std::ptr::null_mut(), NonNull::as_ptr);
            // SAFETY: every small block is at least 16 bytes and aligned for a pointer.
            unsafe { ptr.cast::<*mut u8>().write(next) };
            class.free = Some(ptr);
            #[cfg(wizzy_asan)]
            // SAFETY: the pool exclusively owns the entire size-class block until reuse.
            unsafe {
                crate::interp::heap::sanitize_region(ptr.as_ptr(), size, true);
            }
            #[cfg(not(wizzy_asan))]
            let _ = size;
        } else {
            let layout = self
                .large
                .remove(&ptr)
                .expect("the large allocation belongs to this pool");
            assert_eq!(
                layout.size(),
                bytes,
                "the original allocation size is required"
            );
            // SAFETY: `ptr` was allocated with this exact layout and is no longer live.
            unsafe { dealloc(ptr.as_ptr(), layout) };
        }
        self.memory.release(bytes);
        self.stats.live -= bytes as u64;
        self.stats.frees += 1;
    }

    fn small(&mut self, index: usize, size: usize) -> Result<NonNull<u8>, Refused> {
        let class = &mut self.classes[index];
        if let Some(ptr) = class.free.take() {
            #[cfg(wizzy_asan)]
            // SAFETY: the pool owns this block and restores it before reading its free link.
            unsafe {
                crate::interp::heap::sanitize_region(ptr.as_ptr(), size, false);
            }
            // SAFETY: `free` is an intrusive link inside a block of this class.
            let next = unsafe { ptr.cast::<*mut u8>().read() };
            class.free = NonNull::new(next);
            self.stats.reuses += 1;
            return Ok(ptr);
        }
        if class.page.is_none_or(|_| class.used + size > PAGE_BYTES) {
            self.pages.try_reserve(1).map_err(|_| Refused::Exhausted)?;
            let layout = page_layout();
            // SAFETY: `layout` has a nonzero size and valid alignment.
            let raw = unsafe { alloc(layout) };
            let page = NonNull::new(raw).ok_or(Refused::Exhausted)?;
            self.pages.push(page);
            self.stats.system_allocations += 1;
            class.page = Some(page);
            class.used = 0;
        }
        let page = class.page.expect("a class has its new page");
        // SAFETY: `used + size <= PAGE_BYTES` and both the page and offset are 16-byte aligned.
        let ptr = unsafe { page.add(class.used) };
        class.used += size;
        Ok(ptr)
    }

    fn system(&mut self, bytes: usize) -> Result<NonNull<u8>, Refused> {
        let layout = Layout::from_size_align(bytes, PAGE_ALIGN).map_err(|_| Refused::Exhausted)?;
        self.large.try_reserve(1).map_err(|_| Refused::Exhausted)?;
        // SAFETY: `layout` has a nonzero size and valid alignment.
        let raw = unsafe { alloc(layout) };
        let ptr = NonNull::new(raw).ok_or(Refused::Exhausted)?;
        self.large.insert(ptr, layout);
        self.stats.system_allocations += 1;
        Ok(ptr)
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for (ptr, layout) in self.large.drain() {
            // SAFETY: this pool owns each large allocation until it is freed or dropped.
            unsafe { dealloc(ptr.as_ptr(), layout) };
        }
        let layout = page_layout();
        for ptr in self.pages.drain(..) {
            #[cfg(wizzy_asan)]
            // SAFETY: this pool owns the page, including every pooled block in it.
            unsafe {
                crate::interp::heap::sanitize_region(ptr.as_ptr(), PAGE_BYTES, false);
            }
            // SAFETY: this pool owns each page from allocation until drop.
            unsafe { dealloc(ptr.as_ptr(), layout) };
        }
    }
}

fn class_for(bytes: usize) -> Option<(usize, usize)> {
    if bytes <= 512 {
        let size = bytes.max(1).div_ceil(16) * 16;
        Some((size / 16 - 1, size))
    } else if bytes <= MAX_CLASS_BYTES {
        let size = bytes.next_power_of_two();
        Some((SMALL_CLASSES + size.ilog2() as usize - 10, size))
    } else {
        None
    }
}

fn page_layout() -> Layout {
    Layout::from_size_align(PAGE_BYTES, PAGE_ALIGN).expect("a 64 KiB aligned page")
}
