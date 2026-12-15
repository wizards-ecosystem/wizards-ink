use std::cell::Cell;
use std::ptr::NonNull;

use super::abi::{Buffer, Close, Header, LayoutId, Text};
use super::alloc::{Pool, Refused, Stats};
use super::layouts::{Kind, Table};

#[path = "sequence.rs"]
mod sequence;

#[derive(Debug)]
pub struct Objects<'data> {
    table: Table<'data>,
    pool: Pool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Release {
    Consumed,
    Abandoned,
    Retiring,
}

struct Extent<'data> {
    bytes: usize,
    base: usize,
    count: usize,
    stride: usize,
    offsets: &'data [u32],
}

impl<'data> Objects<'data> {
    pub fn new(table: Table<'data>, limit: u64) -> Self {
        Self {
            table,
            pool: Pool::new(limit),
        }
    }

    pub(super) fn table(&self) -> Table<'data> {
        self.table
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
        let extent = unsafe { self.extent(source) };
        let fresh = self.pool.allocate(extent.bytes)?.cast::<Header>();
        // SAFETY: The new block is disjoint, spans the whole object and carries the same layout.
        unsafe {
            source
                .cast::<u8>()
                .copy_to_nonoverlapping(fresh.cast(), extent.bytes);
            fresh.as_ref().count.set(1);
            extent.children(source, |child| {
                let count = &child.as_ref().count;
                count.set(count.get() + 1);
            });
        }
        header.count.set(header.count.get() - 1);
        Ok(fresh)
    }

    /// # Safety
    /// Each entry has reached zero counts. All remaining edges match its layout.
    /// Moved fields contain null pointers. A closer takes ownership of the entire value.
    pub(super) unsafe fn drain(
        &mut self,
        mut first: Option<NonNull<Header>>,
        pending: &mut Vec<NonNull<Header>>,
        mut release: Release,
    ) -> Option<(Close, NonNull<Header>)> {
        while let Some(object) = first.take().or_else(|| pending.pop()) {
            // SAFETY: Only the transition to zero queues a child. Its storage and children
            // remain intact until this loop reaches it.
            unsafe {
                let header = object.as_ref();
                debug_assert_eq!(header.count.get(), 0);
                if release == Release::Abandoned
                    && let Some(close) = self.table.layouts[header.layout.0 as usize].close
                {
                    header.count.set(1);
                    return Some((close, object));
                }
                if release == Release::Retiring {
                    release = Release::Abandoned;
                }
                let extent = self.extent(object);
                extent.children(object, |child| {
                    let count = &child.as_ref().count;
                    let remaining = count.get() - 1;
                    count.set(remaining);
                    if remaining == 0 {
                        pending.push(child);
                    }
                });
                self.pool.free(object.cast(), extent.bytes);
            }
        }
        None
    }

    unsafe fn extent(&self, object: NonNull<Header>) -> Extent<'data> {
        // SAFETY: The caller supplies a live header whose layout and tag describe this allocation.
        let header = unsafe { object.as_ref() };
        let (kind, size, offsets) = self.table.payload(header.layout, header.tag);
        match kind {
            Kind::Scalar => unreachable!("a scalar has no header"),
            Kind::Block | Kind::Variant | Kind::Desc | Kind::Denial | Kind::Arena | Kind::Graph => {
                Extent {
                    bytes: size,
                    base: 0,
                    count: 1,
                    stride: size,
                    offsets,
                }
            }
            Kind::Text => {
                // SAFETY: The text's initialized length follows its header.
                let len = unsafe { object.cast::<Text>().as_ref().len };
                Extent {
                    bytes: size_of::<Text>() + len as usize,
                    base: 0,
                    count: 0,
                    stride: 0,
                    offsets,
                }
            }
            Kind::Buffer | Kind::Bytes => {
                // SAFETY: The buffer owns its entire capacity, but only its first len elements are live.
                let buffer = unsafe { object.cast::<Buffer>().as_ref() };
                Extent {
                    bytes: size_of::<Buffer>() + buffer.capacity as usize * size,
                    base: size_of::<Buffer>(),
                    count: buffer.len as usize,
                    stride: size,
                    offsets,
                }
            }
        }
    }
}

impl Extent<'_> {
    unsafe fn children(&self, object: NonNull<Header>, mut visit: impl FnMut(NonNull<Header>)) {
        if self.offsets.is_empty() {
            return;
        }
        for index in 0..self.count {
            let base = self.base + index * self.stride;
            for &offset in self.offsets {
                // SAFETY: Each offset names an aligned pointer in the selected payload or initialized element.
                let slot = unsafe {
                    object
                        .cast::<u8>()
                        .add(base + offset as usize)
                        .cast::<*mut Header>()
                        .read()
                };
                if let Some(child) = NonNull::new(slot) {
                    visit(child);
                }
            }
        }
    }
}
