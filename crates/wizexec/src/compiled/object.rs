use std::cell::Cell;
use std::ptr::NonNull;

use super::abi::{Buffer, Close, Header, LayoutId, Text};
use super::alloc::{Pool, Refused, Stats};
use super::layouts::{Kind, Table};
use super::stores;

#[path = "sequence.rs"]
mod sequence;

#[derive(Debug)]
pub struct Objects<'data> {
    table: Table<'data>,
    pool: Pool,
    pub(super) retired: Vec<NonNull<Header>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Release {
    Consumed,
    Abandoned,
    Retiring,
}

#[repr(transparent)]
#[derive(Default)]
pub(super) struct ReleaseStack(Option<NonNull<Header>>);

const _: () = assert!(size_of::<ReleaseStack>() == size_of::<u64>());
const _: () = assert!(align_of::<ReleaseStack>() <= align_of::<u64>());

impl ReleaseStack {
    unsafe fn release_children(&mut self, object: NonNull<Header>, extent: &Extent<'_>) {
        // SAFETY: Each edge owns one count. Only the last edge can repurpose
        // the count word, and no other owner can observe it before pop.
        unsafe {
            extent.children(object, |child| {
                let count = &child.as_ref().count;
                if count.get() == 1 {
                    let next = self.0.replace(child);
                    count.as_ptr().cast::<Self>().write(Self(next));
                } else {
                    count.set(count.get() - 1);
                }
            });
        }
    }

    unsafe fn pop(&mut self) -> Option<NonNull<Header>> {
        let child = self.0?;
        // SAFETY: Every link is a still allocated, exclusively held child.
        // Restore its count before inspecting the payload or calling a closer.
        unsafe {
            let count = &child.as_ref().count;
            *self = count.as_ptr().cast::<Self>().read();
            count.set(0);
        }
        Some(child)
    }
}

struct Extent<'data> {
    bytes: usize,
    rows: Rows,
    stride: usize,
    offsets: &'data [u32],
}

enum Rows {
    Contiguous { base: usize, count: usize },
    Store,
}

pub(super) unsafe fn retain_children(table: Table<'_>, object: NonNull<Header>) {
    // SAFETY: The caller holds a live object with initialized counts in every occupied row.
    unsafe {
        Extent::of(table, object).retain(object);
    }
}

impl<'data> Objects<'data> {
    pub fn new(table: Table<'data>, limit: u64) -> Self {
        Self {
            table,
            pool: Pool::new(limit),
            retired: Vec::new(),
        }
    }

    pub(super) fn table(&self) -> Table<'data> {
        self.table
    }

    pub(super) unsafe fn consume(&mut self, object: NonNull<Header>) {
        // SAFETY: The caller relinquishes one live count after its obligations have been settled.
        unsafe {
            let count = &object.as_ref().count;
            count.set(count.get() - 1);
            if count.get() == 0 {
                self.free(object);
            }
        }
    }

    pub(super) fn resume(&mut self, task: crate::execution::TaskKey) {
        self.pool.resume(task);
    }

    pub(super) fn memory(&self) -> &crate::execution::GuestMemory {
        &self.pool.memory
    }

    pub(super) fn task(&self) -> crate::execution::TaskKey {
        self.pool.task
    }

    pub(super) fn frame_refusal(&self, bytes: usize) -> crate::execution::MemoryLimit {
        self.pool.frame_refusal(bytes)
    }

    pub fn stats(&self) -> Stats {
        self.pool.stats()
    }

    /// Initializes only the header. The caller writes the tag and payload before making the object live.
    pub fn allocate(&mut self, layout: LayoutId, bytes: usize) -> Result<NonNull<Header>, Refused> {
        assert!(bytes >= size_of::<Header>());
        let object = self.pool.allocate(bytes)?.cast::<Header>();
        // SAFETY: A new pool block is 16-byte aligned and large enough for a header.
        unsafe {
            object.write(Header {
                count: Cell::new(1),
                layout,
                tag: 0,
            });
        }
        Ok(object)
    }

    /// # Safety
    /// The caller owns one count of an initialized object of this table. Every counted child
    /// is live or null. On refusal the caller still owns that count.
    pub unsafe fn separate(&mut self, source: NonNull<Header>) -> Result<NonNull<Header>, Refused> {
        // SAFETY: The owned count keeps the source and all of its children live until replacement.
        let header = unsafe { source.as_ref() };
        if header.count.get() == 1 {
            return Ok(source);
        }
        // SAFETY: The source is initialized according to this table.
        let extent = unsafe { Extent::of(self.table, source) };
        assert!(!matches!(
            self.table.layouts[header.layout.0 as usize].kind,
            Kind::Channel | Kind::Task | Kind::Handle | Kind::Fault
        ));
        let fresh = self.pool.allocate(extent.bytes)?.cast::<Header>();
        // SAFETY: The new block is disjoint, spans the whole object and carries the same layout.
        unsafe {
            source
                .cast::<u8>()
                .copy_to_nonoverlapping(fresh.cast(), extent.bytes);
            fresh.as_ref().count.set(1);
            extent.retain(source);
        }
        header.count.set(header.count.get() - 1);
        Ok(fresh)
    }

    pub(super) unsafe fn free(&mut self, object: NonNull<Header>) {
        // SAFETY: The caller transfers the final, already decremented owner.
        unsafe {
            self.drain(
                Some(object),
                &mut ReleaseStack::default(),
                Release::Consumed,
            );
        }
    }

    /// # Safety
    /// Each entry has reached zero counts. All remaining edges match its layout.
    /// Moved fields contain null pointers. A closer takes ownership of the entire value.
    pub(super) unsafe fn drain(
        &mut self,
        mut first: Option<NonNull<Header>>,
        pending: &mut ReleaseStack,
        mut release: Release,
    ) -> Option<(Close, NonNull<Header>)> {
        // SAFETY: Each queued object belongs exclusively to this drain.
        while let Some(object) = first.take().or_else(|| unsafe { pending.pop() }) {
            // SAFETY: Only the transition to zero queues a child. Its storage and children
            // remain intact until this loop reaches it.
            unsafe {
                let header = object.as_ref();
                debug_assert_eq!(header.count.get(), 0);
                let layout = self.table.layouts[header.layout.0 as usize];
                if release == Release::Abandoned
                    && let Some(close) = layout.close.or_else(|| {
                        (layout.host_release != u32::MAX).then_some(super::bridge::release as Close)
                    })
                {
                    header.count.set(1);
                    return Some((close, object));
                }
                if release == Release::Retiring {
                    release = Release::Abandoned;
                }
                let extent = Extent::of(self.table, object);
                pending.release_children(object, &extent);
                if layout.kind == Kind::Channel {
                    let channel = object.cast::<super::channel::Channel>().as_ptr();
                    debug_assert!((*channel).senders.is_empty() && (*channel).receivers.is_empty());
                    self.retired.extend((*channel).queue.drain(..));
                    std::ptr::drop_in_place(channel);
                } else if layout.kind == Kind::Handle {
                    std::ptr::drop_in_place(object.cast::<super::bridge::Handle>().as_ptr());
                } else if layout.kind == Kind::Fault {
                    std::ptr::drop_in_place(object.cast::<super::fault::Fault>().as_ptr());
                }
                self.pool.free(object.cast(), extent.bytes);
            }
        }
        None
    }
}

impl<'data> Extent<'data> {
    unsafe fn of(table: Table<'data>, object: NonNull<Header>) -> Self {
        // SAFETY: The caller supplies a live header whose layout and tag describe this allocation.
        let header = unsafe { object.as_ref() };
        let (kind, size, offsets) = table.payload(header.layout, header.tag);
        match kind {
            Kind::Scalar | Kind::Erased => unreachable!("a scalar has no header"),
            Kind::Channel
            | Kind::Task
            | Kind::Handle
            | Kind::Fault
            | Kind::Callable
            | Kind::Bridge
            | Kind::Boxed
            | Kind::Dictionary
            | Kind::Block
            | Kind::Variant
            | Kind::Desc
            | Kind::Denial
            | Kind::Arena
            | Kind::Graph => Extent {
                bytes: size,
                rows: Rows::Contiguous { base: 0, count: 1 },
                stride: size,
                offsets,
            },
            Kind::Map | Kind::Set | Kind::Deque | Kind::Heap => {
                // SAFETY: Every store has the common prefix and checked capacity.
                let capacity = unsafe { object.cast::<super::abi::Store>().as_ref().capacity };
                Extent {
                    bytes: stores::size(kind, capacity, size).expect("allocated store size"),
                    rows: Rows::Store,
                    stride: size,
                    offsets,
                }
            }
            Kind::Text => {
                // SAFETY: The text's initialized length follows its header.
                let len = unsafe { object.cast::<Text>().as_ref().len };
                Extent {
                    bytes: size_of::<Text>() + len as usize,
                    rows: Rows::Contiguous { base: 0, count: 0 },
                    stride: 0,
                    offsets,
                }
            }
            Kind::Buffer | Kind::Bytes => {
                // SAFETY: The buffer owns its entire capacity, but only its first len elements are live.
                let buffer = unsafe { object.cast::<Buffer>().as_ref() };
                Extent {
                    bytes: size_of::<Buffer>() + buffer.capacity as usize * size,
                    rows: Rows::Contiguous {
                        base: size_of::<Buffer>(),
                        count: buffer.len as usize,
                    },
                    stride: size,
                    offsets,
                }
            }
        }
    }
}

impl Extent<'_> {
    unsafe fn retain(&self, object: NonNull<Header>) {
        // SAFETY: The caller supplies a populated object and its matching extent.
        unsafe {
            self.children(object, |child| {
                let count = &child.as_ref().count;
                count.set(count.get() + 1);
            });
        }
    }

    unsafe fn children(&self, object: NonNull<Header>, mut visit: impl FnMut(NonNull<Header>)) {
        if self.offsets.is_empty() {
            return;
        }
        let mut row = |base: *const u8| {
            for &offset in self.offsets {
                // SAFETY: Each offset names an aligned pointer in the selected payload or initialized element.
                let slot = unsafe {
                    base.add(offset as usize)
                        .cast::<*mut Header>()
                        .read_unaligned()
                };
                if let Some(child) = NonNull::new(slot) {
                    visit(child);
                }
            }
        };
        // SAFETY: Only initialized physical entries in the described allocation are visited.
        unsafe {
            match self.rows {
                Rows::Contiguous { base, count } => {
                    for index in 0..count {
                        row(object.as_ptr().cast::<u8>().add(base + index * self.stride));
                    }
                }
                Rows::Store => {
                    let store = object.as_ptr().cast::<super::abi::Store>();
                    let mut cursor = 0;
                    while let Some(index) = stores::next(store, &mut cursor) {
                        row(stores::entry(store, self.stride, index));
                    }
                }
            }
        }
    }
}
