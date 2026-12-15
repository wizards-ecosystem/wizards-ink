use std::cmp::Ordering;
use std::mem::MaybeUninit;
use std::ptr;

use super::abi::{Buffer, Context, RETURNED, Sequence, SiteId, Status, UNWINDING};
use super::layouts::{Repr, Table};
use super::{Refused, order, start};

pub const FAILED: i32 = i32::MIN;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    First,
    LowerBound,
    Min,
    Max,
}

/// # Safety
/// Both addresses hold live values of the same verified type and representation.
/// The calling task keeps both values alive until the comparison returns.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_compare))]
pub unsafe extern "C" fn wizzy_compare(
    context: *mut Context,
    repr: Repr,
    left: *const u8,
    right: *const u8,
    site: SiteId,
) -> i32 {
    // SAFETY: Neither borrowed operand is changed while the task reads its layout table.
    unsafe {
        start::inspect(context, Some(site), |table| {
            order::compare(table, repr, left, right)
        })
        .map_or(FAILED, |order| order as i32)
    }
}

struct Elements<'data> {
    table: Table<'data>,
    repr: Repr,
    base: *mut u8,
    stride: usize,
    len: usize,
}

impl<'data> Elements<'data> {
    unsafe fn window(table: Table<'data>, buffer: *mut Buffer, start: u64, len: u64) -> Self {
        // SAFETY: The caller supplies an initialized window of this buffer.
        unsafe {
            let layout = (*buffer).header.layout;
            let (_, stride, _) = table.payload(layout, 0);
            let repr = table.slots(layout, 0)[0].repr;
            let base = buffer.add(1).cast::<u8>().add(start as usize * stride);
            Self {
                table,
                repr,
                base,
                stride,
                len: len as usize,
            }
        }
    }

    fn at(&self, index: usize) -> *mut u8 {
        assert!(index < self.len);
        // SAFETY: The constructor establishes the full window at this stride.
        unsafe { self.base.add(index * self.stride) }
    }

    fn compare(&self, left: usize, right: usize) -> Result<Ordering, Refused> {
        // SAFETY: The two slots are borrowed from the same typed buffer.
        unsafe { order::compare(self.table, self.repr, self.at(left), self.at(right)) }
    }

    unsafe fn search(&self, action: Search, key: *const u8) -> Result<i64, Refused> {
        let probe = |index| {
            // SAFETY: Keyed operations have a key of the element type for this borrow.
            unsafe { order::compare(self.table, self.repr, self.at(index), key) }
        };
        match action {
            Search::First => {
                for i in 0..self.len {
                    if probe(i)?.is_eq() {
                        return Ok(i as i64);
                    }
                }
                Ok(-1)
            }
            Search::LowerBound => {
                let (mut low, mut high) = (0, self.len);
                while low < high {
                    let mid = low + (high - low) / 2;
                    if probe(mid)?.is_lt() {
                        low = mid + 1;
                    } else {
                        high = mid;
                    }
                }
                Ok(low as i64)
            }
            Search::Min | Search::Max => {
                if self.len == 0 {
                    return Ok(-1);
                }
                let wanted = if action == Search::Min {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
                let mut best = 0;
                for index in 1..self.len {
                    if self.compare(index, best)? == wanted {
                        best = index;
                    }
                }
                Ok(best as i64)
            }
        }
    }

    fn swap(&mut self, a: usize, b: usize) {
        if a != b && self.stride != 0 {
            // SAFETY: A mutation entry has exclusive access. Distinct elements do not overlap.
            unsafe {
                ptr::swap_nonoverlapping(
                    self.at(a).cast::<MaybeUninit<u8>>(),
                    self.at(b).cast(),
                    self.stride,
                );
            }
        }
    }

    fn sort(&mut self) -> Result<(), Refused> {
        if self.len < 2 || self.stride == 0 {
            return Ok(());
        }
        let mut permutation = Vec::new();
        let count = self.len.checked_mul(2).ok_or(Refused::Exhausted)?;
        permutation
            .try_reserve_exact(count)
            .map_err(|_| Refused::Exhausted)?;
        permutation.extend(0..self.len);
        permutation.resize(count, 0);
        let (mut current, mut next) = permutation.split_at_mut(self.len);
        let mut width = 1usize;
        while width < self.len {
            for (from, to) in current.chunks(width * 2).zip(next.chunks_mut(width * 2)) {
                let (mut left, mut right) = from.split_at(width.min(from.len()));
                for dst in to {
                    let side = if right.is_empty()
                        || (!left.is_empty() && !self.compare(left[0], right[0])?.is_gt())
                    {
                        &mut left
                    } else {
                        &mut right
                    };
                    *dst = side[0];
                    *side = &side[1..];
                }
            }
            std::mem::swap(&mut current, &mut next);
            width *= 2;
        }
        for start in 0..self.len {
            let mut at = start;
            while current[at] != start {
                let from = current[at];
                self.swap(at, from);
                current[at] = at;
                at = from;
            }
            current[at] = at;
        }
        Ok(())
    }
}

pub const SEARCH_FAILED: i64 = -2;

/// # Safety
/// The sequence and the key for a keyed search are live, borrowed values of the verified types.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_search))]
pub unsafe extern "C" fn wizzy_search(
    context: *mut Context,
    sequence: *const Sequence,
    action: Search,
    key: *const u8,
    site: SiteId,
) -> i64 {
    // SAFETY: The sequence and any key remain live through the search.
    unsafe {
        let sequence = &*sequence;
        start::inspect(context, Some(site), |table| {
            Elements::window(table, sequence.buffer, sequence.start, sequence.len)
                .search(action, key)
        })
        .unwrap_or(SEARCH_FAILED)
    }
}

/// # Safety
/// The caller exclusively owns the full buffer. No element is moved until all comparisons succeed.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_sort))]
pub unsafe extern "C" fn wizzy_sort(
    context: *mut Context,
    buffer: *mut Buffer,
    site: SiteId,
) -> Status {
    // SAFETY: The caller keeps the exclusive buffer live for the duration of this operation.
    unsafe {
        start::inspect(context, Some(site), |table| {
            Elements::window(table, buffer, 0, (*buffer).len).sort()
        })
        .map_or(UNWINDING, |()| RETURNED)
    }
}

/// # Safety
/// The caller exclusively owns the complete initialized buffer.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_swap))]
pub unsafe extern "C" fn wizzy_swap(
    context: *mut Context,
    buffer: *mut Buffer,
    first: i64,
    second: i64,
    site: SiteId,
) -> Status {
    // SAFETY: This operation borrows the entire buffer exclusively, and checks both indices.
    unsafe {
        let len = (*buffer).len;
        if first as u64 >= len || second as u64 >= len {
            return start::panic_at(
                context,
                site,
                format!("swap({first}, {second}) is out of bounds (length {len})"),
            );
        }
        start::inspect(context, Some(site), |table| {
            Elements::window(table, buffer, 0, len).swap(first as usize, second as usize);
            Ok(())
        })
        .map_or(UNWINDING, |()| RETURNED)
    }
}
