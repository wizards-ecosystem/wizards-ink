use std::cmp::Ordering;
use std::mem::size_of;
use std::ptr;

use wizir::numeric::{FloatKind, RawFloat};

use super::Refused;
use super::abi::{Buffer, Header, LayoutId, Sequence, Text};
use super::layouts::{Kind, Repr, Slot, Table};
use super::text::text_bytes;
use super::{queue, stores, table};

enum Step<'data> {
    Pair {
        repr: Repr,
        left: *const u8,
        right: *const u8,
        reverse: bool,
    },
    Fields {
        slots: &'data [Slot],
        next: usize,
        left: *const u8,
        right: *const u8,
        reverse: bool,
    },
    Elements {
        repr: Repr,
        stride: usize,
        left: *const Buffer,
        right: *const Buffer,
        left_start: u64,
        right_start: u64,
        left_len: u64,
        right_len: u64,
        next: u64,
        reverse: bool,
    },
    StoreElements {
        repr: Repr,
        stride: usize,
        left: *const super::abi::Store,
        right: *const super::abi::Store,
        left_len: usize,
        right_len: usize,
        next: usize,
        deque: bool,
        reverse: bool,
    },
    HeapElements {
        repr: Repr,
        stride: usize,
        left: *const super::abi::Store,
        right: *const super::abi::Store,
        left_indices: Vec<usize>,
        right_indices: Vec<usize>,
        next: usize,
        reverse: bool,
    },
    Match(usize),
    Commit {
        matcher: usize,
        right: usize,
        value: Option<(Repr, *const u8, *const u8)>,
    },
}

#[derive(Clone, Copy)]
enum MatchKind {
    Set { element: Slot },
    Map { key: Slot, value: Slot },
}

struct Matcher {
    kind: MatchKind,
    stride: usize,
    left: *const super::abi::Store,
    right: *const super::abi::Store,
    next_left: usize,
    current_left: Option<usize>,
    next_right: usize,
    used: Vec<bool>,
}

struct Candidate {
    repr: Repr,
    left: *const u8,
    right: *const u8,
    right_index: usize,
    value: Option<(Repr, *const u8, *const u8)>,
}

struct Fallback {
    work: usize,
    matcher: usize,
}

impl Matcher {
    unsafe fn new(
        kind: MatchKind,
        stride: usize,
        left: *const super::abi::Store,
        right: *const super::abi::Store,
    ) -> Result<Self, Refused> {
        // SAFETY: Both stores stay live through the comparison.
        let used = unsafe { (*right).used };
        let mut matched = Vec::new();
        matched
            .try_reserve_exact(used)
            .map_err(|_| Refused::Exhausted)?;
        matched.resize(used, false);
        Ok(Self {
            kind,
            stride,
            left,
            right,
            next_left: 0,
            current_left: None,
            next_right: 0,
            used: matched,
        })
    }

    unsafe fn candidate(&mut self) -> Option<Candidate> {
        // SAFETY: The compared stores and their entries are immutable and live.
        unsafe {
            let left_index = match self.current_left {
                Some(index) => index,
                None => {
                    let index = table::advance(self.left, self.next_left);
                    if index >= (*self.left).used {
                        return None;
                    }
                    self.current_left = Some(index);
                    self.next_right = 0;
                    index
                }
            };
            let left = stores::entry(self.left, self.stride, left_index);
            let hash = table::stored_hash(self.left, left_index);
            loop {
                let right_index = table::advance(self.right, self.next_right);
                if right_index >= (*self.right).used {
                    return None;
                }
                self.next_right = right_index + 1;
                if self.used[right_index] || table::stored_hash(self.right, right_index) != hash {
                    continue;
                }
                let right = stores::entry(self.right, self.stride, right_index);
                return Some(match self.kind {
                    MatchKind::Set { element } => Candidate {
                        repr: element.repr,
                        left: left.add(element.offset as usize),
                        right: right.add(element.offset as usize),
                        right_index,
                        value: None,
                    },
                    MatchKind::Map { key, value } => Candidate {
                        repr: key.repr,
                        left: left.add(key.offset as usize),
                        right: right.add(key.offset as usize),
                        right_index,
                        value: Some((
                            value.repr,
                            left.add(value.offset as usize),
                            right.add(value.offset as usize),
                        )),
                    },
                });
            }
        }
    }

    fn accept(&mut self, right: usize) {
        self.used[right] = true;
        self.next_left = self
            .current_left
            .expect("accepted candidate has a current left entry")
            + 1;
        self.current_left = None;
    }

    unsafe fn complete(&self) -> bool {
        // SAFETY: The store is immutable and live through the comparison.
        unsafe {
            self.current_left.is_none()
                && table::advance(self.left, self.next_left) >= (*self.left).used
        }
    }
}

fn pending<'data>(work: &mut Vec<Step<'data>>, step: Step<'data>) -> Result<(), Refused> {
    work.try_reserve(1).map_err(|_| Refused::Exhausted)?;
    work.push(step);
    Ok(())
}

fn ordered(order: Ordering, reverse: bool) -> Ordering {
    if reverse { order.reverse() } else { order }
}

/// # Safety
/// `left` and `right` address initialized values of `repr`. All reachable counted
/// objects and the immutable layout table remain live for the comparison.
/// Sequence windows lie within their initialized buffers.
pub(super) unsafe fn compare(
    table: Table<'_>,
    repr: Repr,
    left: *const u8,
    right: *const u8,
) -> Result<Ordering, Refused> {
    let mut step = Step::Pair {
        repr,
        left,
        right,
        reverse: false,
    };
    let mut work = Vec::new();
    let mut matches = Vec::new();
    let mut fallbacks = Vec::new();
    loop {
        let order = match step {
            Step::Pair {
                repr,
                left,
                right,
                reverse,
            } => {
                // SAFETY: The caller provides initialized values of this representation.
                unsafe { pair(table, repr, left, right, reverse, &mut work, &mut matches)? }
            }
            Step::Fields {
                slots,
                next,
                left,
                right,
                reverse,
            } => {
                if let Some(slot) = slots.get(next) {
                    if next + 1 < slots.len() {
                        pending(
                            &mut work,
                            Step::Fields {
                                slots,
                                next: next + 1,
                                left,
                                right,
                                reverse,
                            },
                        )?;
                    }
                    let offset = slot.offset as usize;
                    step = Step::Pair {
                        repr: slot.repr,
                        // SAFETY: A typed slot's offset is within each live object.
                        left: unsafe { left.add(offset) },
                        // SAFETY: A typed slot's offset is within each live object.
                        right: unsafe { right.add(offset) },
                        reverse,
                    };
                    continue;
                }
                Ordering::Equal
            }
            Step::Elements {
                repr,
                stride,
                left,
                right,
                left_start,
                right_start,
                left_len,
                right_len,
                next,
                reverse,
            } => {
                if next < left_len.min(right_len) {
                    pending(
                        &mut work,
                        Step::Elements {
                            repr,
                            stride,
                            left,
                            right,
                            left_start,
                            right_start,
                            left_len,
                            right_len,
                            next: next + 1,
                            reverse,
                        },
                    )?;
                    step = Step::Pair {
                        repr,
                        // SAFETY: Verified windows and strides lie within initialized buffers.
                        left: unsafe { element(left, left_start, next, stride)? },
                        // SAFETY: Verified windows and strides lie within initialized buffers.
                        right: unsafe { element(right, right_start, next, stride)? },
                        reverse,
                    };
                    continue;
                }
                ordered(left_len.cmp(&right_len), reverse)
            }
            Step::StoreElements {
                repr,
                stride,
                left,
                right,
                left_len,
                right_len,
                next,
                deque,
                reverse,
            } => {
                if next < left_len.min(right_len) {
                    pending(
                        &mut work,
                        Step::StoreElements {
                            repr,
                            stride,
                            left,
                            right,
                            left_len,
                            right_len,
                            next: next + 1,
                            deque,
                            reverse,
                        },
                    )?;
                    step = Step::Pair {
                        repr,
                        // SAFETY: Logical deque positions and dense heap positions are live.
                        left: unsafe { store_element(left, stride, next, deque)? },
                        // SAFETY: Logical deque positions and dense heap positions are live.
                        right: unsafe { store_element(right, stride, next, deque)? },
                        reverse,
                    };
                    continue;
                }
                ordered(left_len.cmp(&right_len), reverse)
            }
            Step::HeapElements {
                repr,
                stride,
                left,
                right,
                left_indices,
                right_indices,
                next,
                reverse,
            } => {
                if next < left_indices.len().min(right_indices.len()) {
                    let left_index = left_indices[next];
                    let right_index = right_indices[next];
                    pending(
                        &mut work,
                        Step::HeapElements {
                            repr,
                            stride,
                            left,
                            right,
                            left_indices,
                            right_indices,
                            next: next + 1,
                            reverse,
                        },
                    )?;
                    step = Step::Pair {
                        repr,
                        // SAFETY: `queue::ordered` returns live dense heap indices.
                        left: unsafe { stores::entry(left, stride, left_index) },
                        // SAFETY: `queue::ordered` returns live dense heap indices.
                        right: unsafe { stores::entry(right, stride, right_index) },
                        reverse,
                    };
                    continue;
                }
                ordered(left_indices.len().cmp(&right_indices.len()), reverse)
            }
            Step::Match(matcher) => {
                // SAFETY: A matcher owns only pointers borrowed from the compared live stores.
                let candidate = unsafe { matches[matcher].candidate() };
                if let Some(candidate) = candidate {
                    let depth = work.len();
                    pending(
                        &mut work,
                        Step::Commit {
                            matcher,
                            right: candidate.right_index,
                            value: candidate.value,
                        },
                    )?;
                    fallbacks.push(Fallback {
                        work: depth,
                        matcher,
                    });
                    step = Step::Pair {
                        repr: candidate.repr,
                        left: candidate.left,
                        right: candidate.right,
                        reverse: false,
                    };
                    continue;
                }
                // SAFETY: The matcher retains only the two live stores.
                if unsafe { matches[matcher].complete() } {
                    Ordering::Equal
                } else {
                    Ordering::Less
                }
            }
            Step::Commit {
                matcher,
                right,
                value,
            } => {
                let fallback = fallbacks.pop().expect("matched comparison has a fallback");
                debug_assert_eq!(fallback.matcher, matcher);
                matches[matcher].accept(right);
                if let Some((repr, left, right)) = value {
                    pending(&mut work, Step::Match(matcher))?;
                    step = Step::Pair {
                        repr,
                        left,
                        right,
                        reverse: false,
                    };
                    continue;
                }
                step = Step::Match(matcher);
                continue;
            }
        };
        if order != Ordering::Equal {
            if let Some(fallback) = fallbacks.pop() {
                work.truncate(fallback.work);
                step = Step::Match(fallback.matcher);
                continue;
            }
            return Ok(order);
        }
        let Some(next) = work.pop() else {
            return Ok(Ordering::Equal);
        };
        step = next;
    }
}

unsafe fn pair<'data>(
    table: Table<'data>,
    repr: Repr,
    left: *const u8,
    right: *const u8,
    reverse: bool,
    work: &mut Vec<Step<'data>>,
    matches: &mut Vec<Matcher>,
) -> Result<Ordering, Refused> {
    // SAFETY: Both slots have the verified representation. Their buffers, blocks and all
    // referenced fields remain live for the entire comparison. Scalar slots can be unaligned.
    let order = unsafe {
        match repr {
            Repr::Unit => Ordering::Equal,
            Repr::Bool | Repr::U8 => read::<u8>(left).cmp(&read::<u8>(right)),
            Repr::I8 => read::<i8>(left).cmp(&read::<i8>(right)),
            Repr::I16 => read::<i16>(left).cmp(&read::<i16>(right)),
            Repr::U16 => read::<u16>(left).cmp(&read::<u16>(right)),
            Repr::I32 => read::<i32>(left).cmp(&read::<i32>(right)),
            Repr::U32 => read::<u32>(left).cmp(&read::<u32>(right)),
            Repr::I64 => read::<i64>(left).cmp(&read::<i64>(right)),
            Repr::U64 => read::<u64>(left).cmp(&read::<u64>(right)),
            Repr::I128 => (wide(left) as i128).cmp(&(wide(right) as i128)),
            Repr::U128 => wide(left).cmp(&wide(right)),
            Repr::Float => read::<f64>(left)
                .partial_cmp(&read::<f64>(right))
                .expect("a finite Float survived checking"),
            Repr::F32 => raw(
                FloatKind::F32,
                u64::from(read::<u32>(left)),
                u64::from(read::<u32>(right)),
            ),
            Repr::F64 => raw(FloatKind::F64, read::<u64>(left), read::<u64>(right)),
            Repr::Pointer => {
                let (left_object, right_object) =
                    (read::<*const Header>(left), read::<*const Header>(right));
                if left_object == right_object {
                    return Ok(Ordering::Equal);
                }
                let (left_header, right_header) = (&*left_object, &*right_object);
                let id = left_header.layout;
                debug_assert_eq!(id, right_header.layout);
                let tag_order = left_header.tag.cmp(&right_header.tag);
                if tag_order != Ordering::Equal {
                    return Ok(ordered(tag_order, reverse));
                }
                let (kind, _, _) = table.payload(id, left_header.tag);
                match kind {
                    Kind::Text => {
                        let left = text_bytes(left_object.cast::<Text>());
                        let right = text_bytes(right_object.cast::<Text>());
                        left.cmp(right)
                    }
                    Kind::Block
                    | Kind::Variant
                    | Kind::Desc
                    | Kind::Denial
                    | Kind::Arena
                    | Kind::Graph => {
                        let slots = table.slots(id, left_header.tag);
                        if !slots.is_empty() {
                            pending(
                                work,
                                Step::Fields {
                                    slots,
                                    next: 0,
                                    left: left_object.cast(),
                                    right: right_object.cast(),
                                    reverse: reverse ^ (kind == Kind::Desc),
                                },
                            )?;
                        }
                        Ordering::Equal
                    }
                    Kind::Map | Kind::Set => {
                        let (left, right) = (left_object.cast(), right_object.cast());
                        let (kind, stride, _) = table.payload(id, 0);
                        debug_assert!(matches!(kind, Kind::Map | Kind::Set));
                        let slots = table.slots(id, 0);
                        // SAFETY: The two compared objects are stores of the same layout.
                        let lengths = unsafe { ((*left).len, (*right).len) };
                        if lengths.0 != lengths.1 {
                            lengths.0.cmp(&lengths.1)
                        } else {
                            let kind = match kind {
                                Kind::Map => {
                                    let [key, value] = slots else {
                                        unreachable!("a map has key and value slots")
                                    };
                                    MatchKind::Map {
                                        key: *key,
                                        value: *value,
                                    }
                                }
                                Kind::Set => {
                                    let [element] = slots else {
                                        unreachable!("a set has one element slot")
                                    };
                                    MatchKind::Set { element: *element }
                                }
                                _ => unreachable!(),
                            };
                            // SAFETY: The same live stores are retained by the surrounding pair.
                            let matcher = unsafe { Matcher::new(kind, stride, left, right)? };
                            matches.try_reserve(1).map_err(|_| Refused::Exhausted)?;
                            let index = matches.len();
                            matches.push(matcher);
                            pending(work, Step::Match(index))?;
                            Ordering::Equal
                        }
                    }
                    Kind::Deque => {
                        let [slot] = table.slots(id, 0) else {
                            unreachable!("a deque has one element slot")
                        };
                        let (_, stride, _) = table.payload(id, 0);
                        let (left, right) = (left_object.cast(), right_object.cast());
                        // SAFETY: The objects have the deque store representation.
                        let (left_len, right_len) = unsafe { ((*left).len, (*right).len) };
                        pending(
                            work,
                            Step::StoreElements {
                                repr: slot.repr,
                                stride,
                                left,
                                right,
                                left_len,
                                right_len,
                                next: 0,
                                deque: true,
                                reverse,
                            },
                        )?;
                        Ordering::Equal
                    }
                    Kind::Heap => {
                        let [slot] = table.slots(id, 0) else {
                            unreachable!("a heap has one element slot")
                        };
                        let (_, stride, _) = table.payload(id, 0);
                        let (left, right) = (left_object.cast(), right_object.cast());
                        // SAFETY: The objects have the heap store representation.
                        let (left_len, right_len) = unsafe { ((*left).len, (*right).len) };
                        if left_len != right_len {
                            left_len.cmp(&right_len)
                        } else {
                            // SAFETY: Queue ordering reads only the live dense entries.
                            let left_indices = unsafe { queue::ordered(table, left)? };
                            // SAFETY: Queue ordering reads only the live dense entries.
                            let right_indices = unsafe { queue::ordered(table, right)? };
                            pending(
                                work,
                                Step::HeapElements {
                                    repr: slot.repr,
                                    stride,
                                    left,
                                    right,
                                    left_indices,
                                    right_indices,
                                    next: 0,
                                    reverse,
                                },
                            )?;
                            Ordering::Equal
                        }
                    }
                    Kind::Scalar | Kind::Buffer | Kind::Bytes => {
                        unreachable!("ordered pointers name values")
                    }
                }
            }
            Repr::Sequence => {
                let (left, right) = (
                    ptr::read_unaligned(left.cast::<Sequence>()),
                    ptr::read_unaligned(right.cast::<Sequence>()),
                );
                let left_buffer = left.buffer;
                let right_buffer = right.buffer;
                let (left_header, right_header) = (&(*left_buffer).header, &(*right_buffer).header);
                let id: LayoutId = left_header.layout;
                debug_assert_eq!(id, right_header.layout);
                let (kind, stride, _) = table.payload(id, 0);
                debug_assert!(matches!(kind, Kind::Buffer | Kind::Bytes));
                let [slot] = table.slots(id, 0) else {
                    unreachable!("a buffer has one typed element slot")
                };
                debug_assert_eq!(slot.offset, 0);
                pending(
                    work,
                    Step::Elements {
                        repr: slot.repr,
                        stride,
                        left: left_buffer,
                        right: right_buffer,
                        left_start: left.start,
                        right_start: right.start,
                        left_len: left.len,
                        right_len: right.len,
                        next: 0,
                        reverse,
                    },
                )?;
                Ordering::Equal
            }
        }
    };
    Ok(ordered(order, reverse))
}

unsafe fn read<T: Copy>(at: *const u8) -> T {
    // SAFETY: The typed representation provides initialized bytes at this address.
    unsafe { ptr::read_unaligned(at.cast::<T>()) }
}

unsafe fn wide(at: *const u8) -> u128 {
    // SAFETY: A 128-bit value is two initialized machine words aligned to eight bytes.
    let (low, high) = unsafe { (read::<u64>(at), read::<u64>(at.add(8))) };
    u128::from(low) | (u128::from(high) << 64)
}

fn raw(kind: FloatKind, left: u64, right: u64) -> Ordering {
    RawFloat::from_bits(kind, left)
        .total_key()
        .compare(RawFloat::from_bits(kind, right).total_key())
}

unsafe fn element(
    buffer: *const Buffer,
    start: u64,
    index: u64,
    stride: usize,
) -> Result<*const u8, Refused> {
    let position = start.checked_add(index).ok_or(Refused::Exhausted)?;
    let offset = usize::try_from(position)
        .ok()
        .and_then(|position| position.checked_mul(stride))
        .and_then(|bytes| bytes.checked_add(size_of::<Buffer>()))
        .ok_or(Refused::Exhausted)?;
    // SAFETY: The verified window and layout keep this byte offset inside the buffer.
    Ok(unsafe { buffer.cast::<u8>().add(offset) })
}

unsafe fn store_element(
    store: *const super::abi::Store,
    stride: usize,
    logical: usize,
    deque: bool,
) -> Result<*const u8, Refused> {
    // SAFETY: The caller supplies a live store and a logical position below its length.
    let index = unsafe {
        if deque {
            let capacity = (*store).capacity;
            if capacity == 0 {
                return Err(Refused::Exhausted);
            }
            (*store)
                .front
                .checked_add(logical)
                .ok_or(Refused::Exhausted)?
                % capacity
        } else {
            logical
        }
    };
    // SAFETY: The computed physical position names one initialized entry.
    Ok(unsafe { stores::entry(store, stride, index) })
}
