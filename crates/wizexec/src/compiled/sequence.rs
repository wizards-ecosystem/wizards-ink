use std::mem::size_of;
use std::ptr::{self, NonNull};

use super::{Extent, Objects, Release};
use crate::compiled::abi::{Buffer, Header, LayoutId, Sequence};
use crate::compiled::alloc::Refused;
use crate::compiled::layouts::Kind;

impl Objects<'_> {
    /// # Safety
    /// The buffer is live and the selected list slot has transferred its value.
    pub(in crate::compiled) unsafe fn retire_index(
        &mut self,
        buffer: NonNull<Buffer>,
        index: u64,
    ) -> bool {
        // SAFETY: A move out of an indexed slot separates the backing buffer first.
        let source = unsafe { buffer.as_ref() };
        if source.header.count.get() != 1 || index >= source.len {
            return false;
        }
        let (kind, stride, offsets) = self.table.payload(source.header.layout, 0);
        if kind != Kind::Buffer {
            return false;
        }
        let tail = (source.len - index - 1) as usize;
        // SAFETY: The buffer is exclusive, and the initialized suffix is moved left once.
        // A counted element must have given up every pointer in its selected slot.
        unsafe {
            let slot = buffer
                .as_ptr()
                .add(1)
                .cast::<u8>()
                .add(index as usize * stride);
            for &offset in offsets {
                if !slot
                    .add(offset as usize)
                    .cast::<*mut Header>()
                    .read_unaligned()
                    .is_null()
                {
                    return false;
                }
            }
            ptr::copy(slot.add(stride), slot, tail * stride);
            (*buffer.as_ptr()).len -= 1;
        }
        true
    }

    /// # Safety
    /// Both windows borrow live initialized buffers of the same layout for this call. Their
    /// lengths and starts are within the buffers' initialized elements, and every counted
    /// element owns its recorded child counts.
    pub unsafe fn concat(
        &mut self,
        left: &Sequence,
        right: &Sequence,
    ) -> Result<NonNull<Buffer>, Refused> {
        let left_buffer = NonNull::new(left.buffer).expect("a sequence has an initialized buffer");
        let right_buffer =
            NonNull::new(right.buffer).expect("a sequence has an initialized buffer");
        // SAFETY: Both borrowed windows keep their buffers live throughout the call.
        let (left_source, right_source) = unsafe { (left_buffer.as_ref(), right_buffer.as_ref()) };
        let layout = left_source.header.layout;
        assert_eq!(right_source.header.layout, layout);
        let (kind, stride, offsets) = self.table.payload(layout, 0);
        assert!(matches!(kind, Kind::Buffer | Kind::Bytes));
        let (left_start, left_bytes) = window(left, left_source, stride)?;
        let (right_start, right_bytes) = window(right, right_source, stride)?;
        let len = left.len.checked_add(right.len).ok_or(Refused::Exhausted)?;
        let bytes = buffer_bytes(len, stride)?;
        let count = usize::try_from(len).map_err(|_| Refused::Exhausted)?;

        let result = self.allocate(layout, bytes)?.cast::<Buffer>();
        // SAFETY: The new allocation is disjoint from both live source buffers and spans
        // exactly the two copied windows, including the zero-width element case.
        unsafe {
            (*result.as_ptr()).len = len;
            (*result.as_ptr()).capacity = len;
            let destination = result.as_ptr().add(1).cast::<u8>();
            let left_data = left_buffer.as_ptr().add(1).cast::<u8>().add(left_start);
            let right_data = right_buffer.as_ptr().add(1).cast::<u8>().add(right_start);
            ptr::copy_nonoverlapping(left_data, destination, left_bytes);
            ptr::copy_nonoverlapping(right_data, destination.add(left_bytes), right_bytes);
            retain_range(result, 0, count, stride, offsets);
        }
        Ok(result)
    }

    /// # Safety
    /// `destination` owns one count of its initialized buffer. `replacement` borrows a live
    /// initialized buffer with its own count, including when both windows share storage.
    /// Both buffers have the same layout, the replacement descriptor remains live independently
    /// of destination mutation, and removed list elements need no guest closer.
    pub unsafe fn splice(
        &mut self,
        destination: &mut Sequence,
        from: u64,
        removed: u64,
        replacement: &Sequence,
    ) -> Result<(), Refused> {
        let original =
            NonNull::new(destination.buffer).expect("a sequence has an initialized buffer");
        let source =
            NonNull::new(replacement.buffer).expect("a sequence has an initialized buffer");
        // SAFETY: The owned destination and borrowed replacement stay live through preflight.
        let (original_buffer, source_buffer) = unsafe { (original.as_ref(), source.as_ref()) };
        let layout = original_buffer.header.layout;
        assert_eq!(source_buffer.header.layout, layout);
        if original == source {
            assert!(original_buffer.header.count.get() > 1);
        }
        let (kind, stride, offsets) = self.table.payload(layout, 0);
        assert!(matches!(kind, Kind::Buffer | Kind::Bytes));
        window(destination, original_buffer, stride)?;
        let (source_start, source_bytes) = window(replacement, source_buffer, stride)?;
        assert!(from <= destination.len && removed <= destination.len - from);
        let len = (destination.len - removed)
            .checked_add(replacement.len)
            .ok_or(Refused::Exhausted)?;
        buffer_bytes(len, stride)?;
        let prefix_bytes = element_bytes(from, stride)?;
        let removed_bytes = element_bytes(removed, stride)?;
        let tail = destination.len - from - removed;
        let tail_bytes = element_bytes(tail, stride)?;
        let source_count = usize::try_from(replacement.len).map_err(|_| Refused::Exhausted)?;
        let removed_count = usize::try_from(removed).map_err(|_| Refused::Exhausted)?;
        let mut pending = Vec::new();
        let direct = removed_count
            .checked_mul(offsets.len())
            .ok_or(Refused::Exhausted)?;
        pending
            .try_reserve(direct)
            .map_err(|_| Refused::Exhausted)?;
        if removed == 0 && replacement.len == 0 {
            return Ok(());
        }

        let growth = replacement.len.saturating_sub(removed);
        // SAFETY: All fallible sizing and range work is complete. `reserve` either preserves
        // the destination on refusal or returns a unique buffer with a zero-based window.
        unsafe { self.reserve(destination, layout, growth)? };
        let target = NonNull::new(destination.buffer).expect("reserve keeps an initialized buffer");
        debug_assert_ne!(target, source);
        // SAFETY: The source remains borrowed, the target is unique, and all byte extents
        // were checked before reserve changed the destination.
        unsafe {
            retain_range(source, source_start, source_count, stride, offsets);

            let dropped = Extent {
                bytes: 0,
                rows: super::Rows::Contiguous {
                    base: size_of::<Buffer>() + prefix_bytes,
                    count: removed_count,
                },
                stride,
                offsets,
            };
            dropped.children(target.cast::<Header>(), |child| {
                let count = &child.as_ref().count;
                let remaining = count.get() - 1;
                count.set(remaining);
                if remaining == 0 {
                    pending.push(child);
                }
            });
            let retired = self.drain(None, &mut pending, Release::Consumed);
            debug_assert!(retired.is_none());

            let elements = target.as_ptr().add(1).cast::<u8>();
            let old_tail = elements.add(prefix_bytes + removed_bytes);
            let new_tail = elements.add(prefix_bytes + source_bytes);
            ptr::copy(old_tail, new_tail, tail_bytes);
            let incoming = source.as_ptr().add(1).cast::<u8>().add(source_start);
            ptr::copy_nonoverlapping(incoming, elements.add(prefix_bytes), source_bytes);
            (*target.as_ptr()).len = len;
            destination.len = len;
        }
        Ok(())
    }

    /// # Safety
    /// `sequence` owns one count of an initialized buffer of `layout`. Its window is within
    /// the buffer's initialized length. A partial window contains no elements requiring a
    /// guest closer when its excluded elements retire.
    pub unsafe fn reserve(
        &mut self,
        sequence: &mut Sequence,
        layout: LayoutId,
        additional: u64,
    ) -> Result<(), Refused> {
        let source = NonNull::new(sequence.buffer).expect("a sequence has an initialized buffer");
        // SAFETY: The caller owns one count of this initialized buffer.
        let old = unsafe { source.as_ref() };
        assert_eq!(old.header.layout, layout);
        let (kind, stride, offsets) = self.table.payload(layout, 0);
        assert!(matches!(kind, Kind::Buffer | Kind::Bytes));
        assert!(sequence.start <= old.len);
        assert!(sequence.len <= old.len - sequence.start);
        assert!(old.len <= old.capacity);
        buffer_bytes(old.capacity, stride)?;
        let required = sequence
            .len
            .checked_add(additional)
            .ok_or(Refused::Exhausted)?;
        let unique = old.header.count.get() == 1;
        let full_window = sequence.start == 0 && sequence.len == old.len;
        if unique && old.capacity >= required {
            if !full_window {
                let start_bytes = element_bytes(sequence.start, stride)?;
                let active_bytes = element_bytes(sequence.len, stride)?;
                // SAFETY: The unique buffer owns every initialized element. The excluded
                // elements have no guest closer by the caller's verified slice contract.
                unsafe {
                    self.compact(source, sequence, stride, offsets, start_bytes, active_bytes);
                };
            }
            return Ok(());
        }

        let capacity = capacity(old.capacity, required, stride)?;
        let bytes = buffer_bytes(capacity, stride)?;
        let active_bytes = element_bytes(sequence.len, stride)?;
        let start_bytes = element_bytes(sequence.start, stride)?;
        let live_count = usize::try_from(sequence.len).map_err(|_| Refused::Exhausted)?;

        let fresh = self.allocate(layout, bytes)?.cast::<Buffer>();
        // SAFETY: The fresh allocation has room for the buffer prefix and its active window.
        unsafe {
            (*fresh.as_ptr()).len = sequence.len;
            (*fresh.as_ptr()).capacity = capacity;
            let source_bytes = source.as_ptr().add(1).cast::<u8>().add(start_bytes);
            let target_bytes = fresh.as_ptr().add(1).cast::<u8>();
            ptr::copy_nonoverlapping(source_bytes, target_bytes, active_bytes);
            retain_range(fresh, 0, live_count, stride, offsets);
            if unique {
                old.header.count.set(0);
                let retired = self.drain(
                    Some(source.cast::<Header>()),
                    &mut Vec::new(),
                    Release::Consumed,
                );
                debug_assert!(retired.is_none());
            } else {
                old.header.count.set(old.header.count.get() - 1);
            }
            sequence.buffer = fresh.as_ptr();
            sequence.start = 0;
        }
        Ok(())
    }
}

fn window(sequence: &Sequence, buffer: &Buffer, stride: usize) -> Result<(usize, usize), Refused> {
    assert!(sequence.start <= buffer.len);
    assert!(sequence.len <= buffer.len - sequence.start);
    assert!(buffer.len <= buffer.capacity);
    buffer_bytes(buffer.capacity, stride)?;
    Ok((
        element_bytes(sequence.start, stride)?,
        element_bytes(sequence.len, stride)?,
    ))
}

/// # Safety
/// The indicated initialized elements each hold their recorded counted children.
unsafe fn retain_range(
    buffer: NonNull<Buffer>,
    start: usize,
    count: usize,
    stride: usize,
    offsets: &[u32],
) {
    let range = Extent {
        bytes: 0,
        rows: super::Rows::Contiguous {
            base: size_of::<Buffer>() + start,
            count,
        },
        stride,
        offsets,
    };
    // SAFETY: The caller supplies live initialized elements and matching pointer offsets.
    unsafe {
        range.children(buffer.cast::<Header>(), |child| {
            let count = &child.as_ref().count;
            count.set(count.get() + 1);
        });
    }
}

impl Objects<'_> {
    unsafe fn compact(
        &mut self,
        source: NonNull<Buffer>,
        sequence: &mut Sequence,
        stride: usize,
        offsets: &[u32],
        start_bytes: usize,
        active_bytes: usize,
    ) {
        // SAFETY: The caller owns this buffer uniquely and its window is in bounds.
        unsafe {
            let old = source.as_ref();
            let end = sequence.start + sequence.len;
            let mut pending = Vec::new();
            for (base, count) in [
                (size_of::<Buffer>(), sequence.start),
                (
                    size_of::<Buffer>() + start_bytes + active_bytes,
                    old.len - end,
                ),
            ] {
                let excluded = Extent {
                    bytes: 0,
                    rows: super::Rows::Contiguous {
                        base,
                        count: count as usize,
                    },
                    stride,
                    offsets,
                };
                excluded.children(source.cast::<Header>(), |child| {
                    let count = &child.as_ref().count;
                    let remaining = count.get() - 1;
                    count.set(remaining);
                    if remaining == 0 {
                        pending.push(child);
                    }
                });
            }
            let retired = self.drain(None, &mut pending, Release::Consumed);
            debug_assert!(retired.is_none());
            let elements = source.as_ptr().add(1).cast::<u8>();
            ptr::copy(elements.add(start_bytes), elements, active_bytes);
            (*source.as_ptr()).len = sequence.len;
            sequence.start = 0;
        }
    }
}

fn capacity(old: u64, required: u64, stride: usize) -> Result<u64, Refused> {
    let maximum = (isize::MAX as usize - size_of::<Buffer>())
        .checked_div(stride)
        .unwrap_or(isize::MAX as usize) as u64;
    if required > maximum {
        return Err(Refused::Exhausted);
    }
    let wanted = if old >= required {
        required.max(1)
    } else {
        old.saturating_mul(2).max(required).max(1)
    };
    Ok(wanted.min(maximum))
}

fn element_bytes(count: u64, stride: usize) -> Result<usize, Refused> {
    let count = usize::try_from(count).map_err(|_| Refused::Exhausted)?;
    count.checked_mul(stride).ok_or(Refused::Exhausted)
}

fn buffer_bytes(capacity: u64, stride: usize) -> Result<usize, Refused> {
    let elements = element_bytes(capacity, stride)?;
    let bytes = size_of::<Buffer>()
        .checked_add(elements)
        .ok_or(Refused::Exhausted)?;
    if bytes > isize::MAX as usize {
        Err(Refused::Exhausted)
    } else {
        Ok(bytes)
    }
}
