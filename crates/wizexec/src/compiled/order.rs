use std::cmp::Ordering;
use std::mem::size_of;
use std::ptr;
use std::slice;

use wizir::numeric::{FloatKind, RawFloat};

use super::Refused;
use super::abi::{Buffer, Header, LayoutId, Sequence, Text};
use super::layouts::{Kind, Repr, Slot, Table};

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
    loop {
        let order = match step {
            Step::Pair {
                repr,
                left,
                right,
                reverse,
            } => {
                // SAFETY: The caller provides initialized values of this representation.
                unsafe { pair(table, repr, left, right, reverse, &mut work)? }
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
        };
        if order != Ordering::Equal {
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

unsafe fn text_bytes<'text>(text: *const Text) -> &'text [u8] {
    // SAFETY: The object's length names its initialized bytes after the fixed text prefix.
    unsafe { slice::from_raw_parts(text.add(1).cast(), (*text).len as usize) }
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
