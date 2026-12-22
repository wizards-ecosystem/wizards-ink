use std::mem::size_of;
use std::ptr;

use super::abi::{Context, Header, LayoutId, SiteId, Store};
use super::layouts::Kind;
use super::start::{exhausted, inspect, wizzy_alloc, wizzy_free};
pub(super) use super::table::advance;
use super::table::{self, Link};

unsafe fn dimensions(context: *mut Context, layout: LayoutId) -> (Kind, usize) {
    // SAFETY: The run owns the layout, and only scalar dimensions escape inspection.
    unsafe {
        inspect(context, None, |table| {
            let (kind, stride, _) = table.payload(layout, 0);
            Ok((kind, stride))
        })
        .expect("layout inspection")
    }
}

fn indexed(kind: Kind) -> bool {
    matches!(kind, Kind::Map | Kind::Set)
}

const INDEX_BYTES: usize = size_of::<Link>() + size_of::<usize>();

pub(super) fn size(kind: Kind, capacity: usize, stride: usize) -> Option<usize> {
    let width = stride.checked_add(if indexed(kind) { INDEX_BYTES } else { 0 })?;
    let bytes = size_of::<Store>().checked_add(capacity.checked_mul(width)?)?;
    (isize::try_from(bytes).is_ok() && i64::try_from(capacity).is_ok()).then_some(bytes)
}

/// # Safety
/// The physical index is inside the store's capacity and stride is its entry size.
pub(super) unsafe fn entry(store: *const Store, stride: usize, index: usize) -> *const u8 {
    // SAFETY: Both offsets are bounded by the allocation size checked at creation.
    unsafe {
        debug_assert!(index < (*store).capacity);
        let start = if (*store).buckets == 0 {
            0
        } else {
            (*store).capacity * INDEX_BYTES
        };
        store.add(1).cast::<u8>().add(start + index * stride)
    }
}

/// # Safety
/// The logical index is within a live deque or heap.
pub(super) unsafe fn logical(store: *const Store, stride: usize, index: usize) -> *const u8 {
    // SAFETY: A nonempty store has a nonzero capacity bounded by i64::MAX.
    unsafe { entry(store, stride, ((*store).front + index) % (*store).capacity) }
}

/// # Safety
/// The cursor starts at zero. The store and its index remain live and unchanged.
pub(super) unsafe fn next(store: *const Store, cursor: &mut usize) -> Option<usize> {
    // SAFETY: The cursor denotes a logical queue offset or a physical table position.
    unsafe {
        if (*store).buckets != 0 {
            let index = advance(store, *cursor);
            if index == (*store).used {
                return None;
            }
            *cursor = index + 1;
            Some(index)
        } else if *cursor < (*store).len {
            let index = ((*store).front + *cursor) % (*store).capacity;
            *cursor += 1;
            Some(index)
        } else {
            None
        }
    }
}

/// # Safety
/// The layout describes a store in the active run.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_store_new))]
pub unsafe extern "C" fn wizzy_store_new(
    context: *mut Context,
    layout: LayoutId,
    minimum: usize,
) -> *mut Store {
    // SAFETY: The layout and allocator belong to this run.
    unsafe {
        let (kind, stride) = dimensions(context, layout);
        let capacity = if minimum == 0 {
            0
        } else {
            let Some(capacity) = minimum.max(4).checked_next_power_of_two() else {
                return exhausted(context).cast();
            };
            capacity
        };
        let Some(bytes) = size(kind, capacity, stride) else {
            return exhausted(context).cast();
        };
        let store = wizzy_alloc(context, layout, bytes as u64).cast::<Store>();
        if !store.is_null() {
            (*store).len = 0;
            (*store).capacity = capacity;
            (*store).used = 0;
            (*store).front = 0;
            (*store).buckets = if indexed(kind) { capacity } else { 0 };
            if indexed(kind) {
                table::rebuild(store);
            }
        }
        store
    }
}

/// # Safety
/// The caller transfers a count of a live store on success. Refusal leaves it unchanged.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_store_reserve))]
pub unsafe extern "C" fn wizzy_store_reserve(
    context: *mut Context,
    store: *mut Store,
) -> *mut Store {
    // SAFETY: Copying the initialized rows preserves all counts. Shared rows gain a
    // count through separation. Unique rows transfer to the new block on growth.
    unsafe {
        let old = &*store;
        if old.used < old.capacity {
            return super::start::wizzy_separate(context, store.cast()).cast();
        }
        let layout = old.header.layout;
        let (kind, stride) = dimensions(context, layout);
        let fresh = wizzy_store_new(context, layout, old.used + 1);
        if fresh.is_null() {
            return fresh;
        }
        (*fresh).len = old.len;
        (*fresh).used = old.used;
        if indexed(kind) {
            (*fresh).front = old.front;
            ptr::copy_nonoverlapping(
                store.add(1).cast::<Link>(),
                fresh.add(1).cast::<Link>(),
                old.used,
            );
            table::rebuild(fresh);
            if old.used != 0 {
                ptr::copy_nonoverlapping(
                    entry(store, stride, 0),
                    entry(fresh, stride, 0).cast_mut(),
                    old.used * stride,
                );
            }
        } else if old.len != 0 {
            let first = old.len.min(old.capacity - old.front);
            let dest = entry(fresh, stride, 0).cast_mut();
            ptr::copy_nonoverlapping(entry(store, stride, old.front), dest, first * stride);
            ptr::copy_nonoverlapping(
                entry(store, stride, 0),
                dest.add(first * stride),
                (old.len - first) * stride,
            );
        }
        if old.header.count.get() > 1 {
            inspect(context, None, |table| {
                super::object::retain_children(
                    table,
                    ptr::NonNull::new_unchecked(fresh.cast::<Header>()),
                );
                Ok(())
            })
            .expect("retaining children does not allocate");
            old.header.count.set(old.header.count.get() - 1);
        } else {
            old.header.count.set(0);
            (*store).len = 0;
            (*store).used = 0;
            (*store).front = 0;
            wizzy_free(context, store.cast());
        }
        fresh
    }
}
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Read,
    Require,
    Mutate,
    Put,
    Add,
    Remove,
    Literal,
}

pub const MISSING: i64 = -1;
pub const FAILED: i64 = -2;

/// # Safety
/// The key matches the store's key representation. Mutation requires one owned
/// count. Literal insertion requires a unique store with capacity for all pairs.
/// The caller initializes a new row immediately.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_store_probe))]
pub unsafe extern "C" fn wizzy_store_probe(
    context: *mut Context,
    store: *mut *mut Store,
    key: *const u8,
    mode: Probe,
    site: SiteId,
) -> i64 {
    // SAFETY: Inspection ends before separation or growth can borrow the active task.
    unsafe {
        let original = *store;
        let found = inspect(context, Some(site), |layouts| {
            let layout = (*original).header.layout;
            let repr = layouts.slots(layout, 0)[0].repr;
            let hash = super::hash::hash(layouts, repr, key)?;
            Ok((hash, table::lookup(layouts, original, key, hash)?))
        });
        let Some((hash, found)) = found else {
            return FAILED;
        };
        match (mode, found) {
            (Probe::Read | Probe::Require | Probe::Literal, Some(index)) => return index as i64,
            (Probe::Read | Probe::Remove, None) | (Probe::Add, Some(_)) => return MISSING,
            (Probe::Require | Probe::Mutate, None) => {
                super::start::panic_at(context, site, "no value for this key".to_owned());
                return FAILED;
            }
            (Probe::Mutate | Probe::Put | Probe::Remove, Some(_))
            | (Probe::Put | Probe::Add | Probe::Literal, None) => {}
        }
        if mode != Probe::Literal {
            let next = if found.is_some() {
                super::start::wizzy_separate(context, original.cast()).cast()
            } else {
                wizzy_store_reserve(context, original)
            };
            if next.is_null() {
                super::start::wizzy_trace(context, site);
                return FAILED;
            }
            *store = next;
        }
        if let Some(index) = found {
            return index as i64;
        }
        let current = *store;
        let (_, stride) = dimensions(context, (*current).header.layout);
        let index = table::append(current, hash);
        entry(current, stride, index)
            .cast_mut()
            .write_bytes(0, stride);
        index as i64
    }
}

/// # Safety
/// The table and its physical iteration cursor belong to the active run.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_store_advance))]
pub unsafe extern "C" fn wizzy_store_advance(store: *const Store, index: usize) -> usize {
    // SAFETY: The index walk is bounded by the live link prefix.
    unsafe { advance(store, index) }
}

/// # Safety
/// The table owns its entries. The caller may write only with an exclusive count.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_store_at))]
pub unsafe extern "C" fn wizzy_store_at(
    context: *mut Context,
    store: *const Store,
    index: usize,
    site: SiteId,
) -> *mut u8 {
    // SAFETY: Validate the cursor, including tombstones, before addressing an entry.
    unsafe {
        let (kind, stride) = dimensions(context, (*store).header.layout);
        let position = if indexed(kind) {
            (index < (*store).used && advance(store, index) == index).then_some(index)
        } else if index < (*store).len {
            Some(((*store).front + index) % (*store).capacity)
        } else {
            None
        };
        if let Some(position) = position {
            entry(store, stride, position).cast_mut()
        } else {
            super::start::panic_at(context, site, crate::execution::INVALID_ITERATOR.to_owned());
            ptr::null_mut()
        }
    }
}

/// # Safety
/// The caller has removed the counts at this live position from a unique indexed store.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_store_erase))]
pub unsafe extern "C" fn wizzy_store_erase(context: *mut Context, store: *mut Store, index: usize) {
    // SAFETY: No reference to a moved entry survives this operation.
    unsafe {
        let (_, stride) = dimensions(context, (*store).header.layout);
        table::erase(store, stride, index);
    }
}

/// # Safety
/// The selected map slot stayed exclusive throughout the failed transfer.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_retire_key))]
pub unsafe extern "C" fn wizzy_retire_key(
    context: *mut Context,
    store: *mut Store,
    index: usize,
    site: SiteId,
) -> super::abi::Status {
    // SAFETY: A failed transfer clears the counted part of the value. The key is
    // still live and must be released before the slot can be compacted.
    unsafe {
        let retired = inspect(context, None, |layouts| {
            let layout = (*store).header.layout;
            let (kind, stride, offsets) = layouts.payload(layout, 0);
            if kind != Kind::Map
                || (*store).header.count.get() != 1
                || index >= (*store).used
                || advance(store, index) != index
            {
                return Ok(None);
            }
            let row = entry(store, stride, index);
            let [key, value] = layouts.slots(layout, 0) else {
                unreachable!()
            };
            let mut owner = ptr::null_mut();
            for &offset in offsets {
                let child = row
                    .add(offset as usize)
                    .cast::<*mut Header>()
                    .read_unaligned();
                if offset == key.offset && offset < value.offset {
                    owner = child;
                } else if !child.is_null() {
                    return Ok(None);
                }
            }
            table::erase(store, stride, index);
            Ok(Some(owner))
        })
        .expect("retiring a key cannot allocate");
        if let Some(owner) = retired {
            super::start::wizzy_cleanup(context, owner)
        } else {
            super::start::panic_at(
                context,
                site,
                crate::interp::value::PlaceError::Vacancy.to_string(),
            )
        }
    }
}
