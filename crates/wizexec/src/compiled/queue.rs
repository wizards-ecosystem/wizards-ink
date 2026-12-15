use std::cmp::Ordering;
use std::ptr;

use super::Refused;
use super::abi::Store;
use super::layouts::{Kind, Repr, Table};
use super::{order, stores};

unsafe fn element(store: *const Store, stride: usize, index: usize) -> *const u8 {
    // SAFETY: The caller supplies a physical position inside the Store allocation.
    unsafe { stores::entry(store, stride, index) }
}

unsafe fn compare(
    table: Table<'_>,
    store: *const Store,
    stride: usize,
    repr: Repr,
    offset: usize,
    left: usize,
    right: *const u8,
) -> Result<Ordering, Refused> {
    // SAFETY: Both positions hold initialized values of the verified element type.
    unsafe { order::compare(table, repr, element(store, stride, left).add(offset), right) }
}

/// # Safety
/// `store` is uniquely owned with `len < capacity`. `value` points to a live owned
/// element of its layout, disjoint from Store storage, which the caller transfers on success.
pub(super) unsafe fn push(
    table: Table<'_>,
    store: *mut Store,
    front: bool,
    value: *const u8,
) -> Result<(), Refused> {
    // SAFETY: The caller owns the Store and a disjoint initialized element.
    unsafe {
        let layout = (*store).header.layout;
        let (kind, stride, _) = table.payload(layout, 0);
        let len = (*store).len;
        debug_assert!(len < (*store).capacity);
        match kind {
            Kind::Deque => {
                let index = if front {
                    let index = ((*store).front + (*store).capacity - 1) % (*store).capacity;
                    (*store).front = index;
                    index
                } else {
                    ((*store).front + len) % (*store).capacity
                };
                if stride != 0 {
                    ptr::copy_nonoverlapping(
                        value,
                        element(store, stride, index).cast_mut(),
                        stride,
                    );
                }
            }
            Kind::Heap => {
                let slot = table.slots(layout, 0)[0];
                let mut target = len;
                while target > 0 {
                    let parent = (target - 1) / 2;
                    if order::compare(
                        table,
                        slot.repr,
                        value.add(slot.offset as usize),
                        element(store, stride, parent).add(slot.offset as usize),
                    )? != Ordering::Less
                    {
                        break;
                    }
                    target = parent;
                }
                let mut hole = len;
                while hole > target {
                    let parent = (hole - 1) / 2;
                    if stride != 0 {
                        ptr::copy(
                            element(store, stride, parent),
                            element(store, stride, hole).cast_mut(),
                            stride,
                        );
                    }
                    hole = parent;
                }
                if stride != 0 {
                    ptr::copy_nonoverlapping(
                        value,
                        element(store, stride, target).cast_mut(),
                        stride,
                    );
                }
            }
            _ => unreachable!("only Deque and Heap use queue insertion"),
        }
        (*store).len = len + 1;
        (*store).used = len + 1;
        Ok(())
    }
}

/// # Safety
/// `store` is uniquely owned and nonempty. `out` points to writable storage for
/// one element and is disjoint from Store storage. The caller takes its ownership on success.
pub(super) unsafe fn pop(
    table: Table<'_>,
    store: *mut Store,
    front: bool,
    out: *mut u8,
) -> Result<(), Refused> {
    // SAFETY: The caller owns a nonempty Store and a disjoint output slot.
    unsafe {
        let layout = (*store).header.layout;
        let (kind, stride, _) = table.payload(layout, 0);
        let len = (*store).len;
        debug_assert!(len > 0);
        match kind {
            Kind::Deque => {
                let index = if front {
                    (*store).front
                } else {
                    ((*store).front + len - 1) % (*store).capacity
                };
                if stride != 0 {
                    ptr::copy_nonoverlapping(element(store, stride, index), out, stride);
                }
                if front && len > 1 {
                    (*store).front = (index + 1) % (*store).capacity;
                }
                if len == 1 {
                    (*store).front = 0;
                }
            }
            Kind::Heap => {
                let slot = table.slots(layout, 0)[0];
                let last = len - 1;
                let candidate = element(store, stride, last).add(slot.offset as usize);
                let mut path = [0usize; usize::BITS as usize];
                let mut depth = 0;
                let mut index = 0usize;
                loop {
                    let Some(left) = index.checked_mul(2).and_then(|next| next.checked_add(1))
                    else {
                        break;
                    };
                    if left >= last {
                        break;
                    }
                    let right = left + 1;
                    let mut least = left;
                    if compare(
                        table,
                        store,
                        stride,
                        slot.repr,
                        slot.offset as usize,
                        left,
                        candidate,
                    )? != Ordering::Less
                    {
                        if right >= last
                            || compare(
                                table,
                                store,
                                stride,
                                slot.repr,
                                slot.offset as usize,
                                right,
                                candidate,
                            )? != Ordering::Less
                        {
                            break;
                        }
                        least = right;
                    } else if right < last
                        && compare(
                            table,
                            store,
                            stride,
                            slot.repr,
                            slot.offset as usize,
                            right,
                            element(store, stride, left).add(slot.offset as usize),
                        )? == Ordering::Less
                    {
                        least = right;
                    }
                    path[depth] = least;
                    depth += 1;
                    index = least;
                }
                if stride != 0 {
                    ptr::copy_nonoverlapping(element(store, stride, 0), out, stride);
                    let mut parent = 0;
                    for &child in &path[..depth] {
                        ptr::copy(
                            element(store, stride, child),
                            element(store, stride, parent).cast_mut(),
                            stride,
                        );
                        parent = child;
                    }
                    if last > 0 {
                        ptr::copy(
                            element(store, stride, last),
                            element(store, stride, parent).cast_mut(),
                            stride,
                        );
                    }
                }
            }
            _ => unreachable!("only Deque and Heap use queue removal"),
        }
        (*store).len = len - 1;
        (*store).used = len - 1;
        Ok(())
    }
}

/// # Safety
/// `store` is a live Heap whose first `len` elements are initialized and remain
/// unchanged through the call. Its layout table stays live for each comparison.
pub(super) unsafe fn ordered(table: Table<'_>, store: *const Store) -> Result<Vec<usize>, Refused> {
    // SAFETY: The caller supplies a live Heap and verified element layout.
    unsafe {
        let layout = (*store).header.layout;
        let (kind, stride, _) = table.payload(layout, 0);
        debug_assert_eq!(kind, Kind::Heap);
        let slot = table.slots(layout, 0)[0];
        let len = (*store).len;
        let mut heap = Vec::new();
        heap.try_reserve_exact(len)
            .map_err(|_| Refused::Exhausted)?;
        heap.extend(0..len);
        let mut result = Vec::new();
        result
            .try_reserve_exact(len)
            .map_err(|_| Refused::Exhausted)?;
        while !heap.is_empty() {
            result.push(heap[0]);
            let last = heap.pop().expect("a nonempty index heap");
            if heap.is_empty() {
                break;
            }
            heap[0] = last;
            let mut index = 0usize;
            loop {
                let Some(left) = index.checked_mul(2).and_then(|next| next.checked_add(1)) else {
                    break;
                };
                if left >= heap.len() {
                    break;
                }
                let mut least = index;
                for child in [left, left + 1] {
                    if child < heap.len()
                        && compare(
                            table,
                            store,
                            stride,
                            slot.repr,
                            slot.offset as usize,
                            heap[child],
                            element(store, stride, heap[least]).add(slot.offset as usize),
                        )? == Ordering::Less
                    {
                        least = child;
                    }
                }
                if least == index {
                    break;
                }
                heap.swap(index, least);
                index = least;
            }
        }
        Ok(result)
    }
}
