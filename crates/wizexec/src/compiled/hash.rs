use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::ptr;
use std::slice;

use super::Refused;
use super::abi::{self, Buffer, Header, Store, Text};
use super::layouts::{Kind, Repr, Slot, Table};

#[derive(Clone, Copy)]
struct Window {
    buffer: *const Buffer,
    start: u64,
    len: u64,
    stride: usize,
    repr: Repr,
}

enum Step<'data> {
    Value(Repr, *const u8),
    Fields {
        base: *const u8,
        slots: &'data [Slot],
        next: usize,
        state: DefaultHasher,
    },
    Sequence {
        window: Window,
        next: u64,
        state: DefaultHasher,
    },
    Deque {
        store: *const Store,
        stride: usize,
        slot: Slot,
        next: usize,
        state: DefaultHasher,
    },
    Bag {
        store: *const Store,
        stride: usize,
        slots: &'data [Slot],
        kind: Kind,
        next: usize,
        phase: u8,
        key: u64,
        sum: u64,
        xor: u64,
    },
}

fn started(tag: u8) -> DefaultHasher {
    let mut state = DefaultHasher::new();
    tag.hash(&mut state);
    state
}

fn nonzero(value: u64) -> u64 {
    if value == 0 { 1 } else { value }
}

fn leaf<T: Hash>(tag: u8, value: T) -> u64 {
    let mut state = started(tag);
    value.hash(&mut state);
    nonzero(state.finish())
}

fn fold(sum: &mut u64, xor: &mut u64, value: u64) {
    *sum = sum.wrapping_add(value);
    *xor ^= value.rotate_left((value & 63) as u32);
}

fn bag_hash(kind: Kind, len: usize, sum: u64, xor: u64) -> u64 {
    let tag = match kind {
        Kind::Map => 20,
        Kind::Set => 21,
        Kind::Heap => 22,
        _ => unreachable!("only unordered stores have bag hashes"),
    };
    let mut state = started(tag);
    len.hash(&mut state);
    sum.hash(&mut state);
    xor.hash(&mut state);
    nonzero(state.finish())
}

fn push<'data>(work: &mut Vec<Step<'data>>, step: Step<'data>) -> Result<(), Refused> {
    work.try_reserve(1).map_err(|_| Refused::Exhausted)?;
    work.push(step);
    Ok(())
}

/// # Safety
/// `slot` addresses an initialized value of `repr`. All reachable typed objects,
/// sequence windows, stores and table metadata remain live for this traversal.
pub(super) unsafe fn hash(table: Table<'_>, repr: Repr, slot: *const u8) -> Result<u64, Refused> {
    let mut work = Vec::new();
    let mut answer = None;
    // SAFETY: The caller supplies an initialized root of this representation.
    unsafe { visit(table, repr, slot, &mut work, &mut answer)? };
    if let Some(value) = answer {
        return Ok(value);
    }
    while let Some(step) = work.pop() {
        match step {
            Step::Value(repr, address) => {
                // SAFETY: Every child address comes from verified typed metadata.
                unsafe { visit(table, repr, address, &mut work, &mut answer)? };
            }
            Step::Fields {
                base,
                slots,
                next,
                mut state,
            } => {
                if let Some(child) = answer.take() {
                    child.hash(&mut state);
                }
                if let Some(slot) = slots.get(next) {
                    push(
                        &mut work,
                        Step::Fields {
                            base,
                            slots,
                            next: next + 1,
                            state,
                        },
                    )?;
                    // SAFETY: The field offset is within the initialized object.
                    let address = unsafe { base.add(slot.offset as usize) };
                    push(&mut work, Step::Value(slot.repr, address))?;
                } else {
                    answer = Some(nonzero(state.finish()));
                }
            }
            Step::Sequence {
                window,
                next,
                mut state,
            } => {
                if let Some(child) = answer.take() {
                    child.hash(&mut state);
                }
                if next < window.len {
                    push(
                        &mut work,
                        Step::Sequence {
                            window,
                            next: next + 1,
                            state,
                        },
                    )?;
                    // SAFETY: The window contains this initialized element.
                    let address = unsafe { element(window, next)? };
                    push(&mut work, Step::Value(window.repr, address))?;
                } else {
                    answer = Some(nonzero(state.finish()));
                }
            }
            Step::Deque {
                store,
                stride,
                slot,
                next,
                mut state,
            } => {
                if let Some(child) = answer.take() {
                    child.hash(&mut state);
                }
                // SAFETY: The live store holds its declared logical length.
                let len = unsafe { (*store).len };
                if next < len {
                    // SAFETY: A nonempty deque has a positive capacity and a live physical slot.
                    let physical = unsafe { ((*store).front + next) % (*store).capacity };
                    // SAFETY: The chosen physical slot and field are initialized.
                    let address = unsafe {
                        super::stores::entry(store, stride, physical).add(slot.offset as usize)
                    };
                    push(
                        &mut work,
                        Step::Deque {
                            store,
                            stride,
                            slot,
                            next: next + 1,
                            state,
                        },
                    )?;
                    push(&mut work, Step::Value(slot.repr, address))?;
                } else {
                    answer = Some(nonzero(state.finish()));
                }
            }
            Step::Bag {
                store,
                stride,
                slots,
                kind,
                next,
                phase,
                key,
                mut sum,
                mut xor,
            } => {
                // SAFETY: The store's live physical range and typed slots are verified.
                let (at, limit, len) = unsafe {
                    let at = if kind == Kind::Heap {
                        next
                    } else {
                        super::stores::advance(store, next)
                    };
                    let limit = if kind == Kind::Heap {
                        (*store).len
                    } else {
                        (*store).used
                    };
                    (at, limit, (*store).len)
                };
                match phase {
                    0 if at >= limit => answer = Some(bag_hash(kind, len, sum, xor)),
                    0 => {
                        let slot = slots[0];
                        // SAFETY: `at` is a live physical entry.
                        let address = unsafe {
                            super::stores::entry(store, stride, at).add(slot.offset as usize)
                        };
                        push(
                            &mut work,
                            Step::Bag {
                                store,
                                stride,
                                slots,
                                kind,
                                next: at,
                                phase: 1,
                                key,
                                sum,
                                xor,
                            },
                        )?;
                        push(&mut work, Step::Value(slot.repr, address))?;
                    }
                    1 if kind == Kind::Map => {
                        let key = answer.take().expect("a hashed map key");
                        let slot = slots[1];
                        // SAFETY: The map's value follows its key in the same live entry.
                        let address = unsafe {
                            super::stores::entry(store, stride, at).add(slot.offset as usize)
                        };
                        push(
                            &mut work,
                            Step::Bag {
                                store,
                                stride,
                                slots,
                                kind,
                                next: at,
                                phase: 2,
                                key,
                                sum,
                                xor,
                            },
                        )?;
                        push(&mut work, Step::Value(slot.repr, address))?;
                    }
                    1 | 2 => {
                        let child = answer.take().expect("a hashed store entry");
                        let value = if kind == Kind::Map {
                            let mut state = started(23);
                            key.hash(&mut state);
                            child.hash(&mut state);
                            nonzero(state.finish())
                        } else {
                            child
                        };
                        fold(&mut sum, &mut xor, value);
                        push(
                            &mut work,
                            Step::Bag {
                                store,
                                stride,
                                slots,
                                kind,
                                next: at + 1,
                                phase: 0,
                                key: 0,
                                sum,
                                xor,
                            },
                        )?;
                    }
                    _ => unreachable!("a store hash phase"),
                }
            }
        }
    }
    Ok(answer.expect("the root has a structural hash"))
}

unsafe fn visit<'data>(
    table: Table<'data>,
    repr: Repr,
    address: *const u8,
    work: &mut Vec<Step<'data>>,
    answer: &mut Option<u64>,
) -> Result<(), Refused> {
    *answer = Some(match repr {
        Repr::Pointer => {
            // SAFETY: The typed pointer slot names a live object.
            let object = unsafe { read::<*const Header>(address) };
            // SAFETY: Its header and payload belong to the immutable layout table.
            let header = unsafe { &*object };
            let (kind, stride, _) = table.payload(header.layout, header.tag);
            match kind {
                Kind::Text => {
                    // SAFETY: Text's declared bytes are initialized UTF-8.
                    leaf(14, unsafe {
                        super::text::text_bytes(object.cast::<Text>())
                    })
                }
                Kind::Boxed => {
                    let slot = table.slots(header.layout, 0)[0];
                    push(
                        work,
                        Step::Value(
                            slot.repr,
                            object.cast::<u8>().wrapping_add(slot.offset as usize),
                        ),
                    )?;
                    return Ok(());
                }
                Kind::Block
                | Kind::Variant
                | Kind::Desc
                | Kind::Denial
                | Kind::Arena
                | Kind::Graph => {
                    let slots = table.slots(header.layout, header.tag);
                    let mut state = started(15);
                    (kind as u32).hash(&mut state);
                    header.tag.hash(&mut state);
                    slots.len().hash(&mut state);
                    push(
                        work,
                        Step::Fields {
                            base: object.cast(),
                            slots,
                            next: 0,
                            state,
                        },
                    )?;
                    return Ok(());
                }
                Kind::Map | Kind::Set | Kind::Heap => {
                    let slots = table.slots(header.layout, 0);
                    debug_assert_eq!(slots.len(), if kind == Kind::Map { 2 } else { 1 });
                    push(
                        work,
                        Step::Bag {
                            store: object.cast(),
                            stride,
                            slots,
                            kind,
                            next: 0,
                            phase: 0,
                            key: 0,
                            sum: 0,
                            xor: 0,
                        },
                    )?;
                    return Ok(());
                }
                Kind::Deque => {
                    let [slot] = table.slots(header.layout, 0) else {
                        unreachable!("a deque stores one typed element")
                    };
                    let mut state = started(16);
                    // SAFETY: The live deque has its declared logical length.
                    unsafe { (*object.cast::<Store>()).len.hash(&mut state) };
                    push(
                        work,
                        Step::Deque {
                            store: object.cast(),
                            stride,
                            slot: *slot,
                            next: 0,
                            state,
                        },
                    )?;
                    return Ok(());
                }
                Kind::Channel
                | Kind::Task
                | Kind::Handle
                | Kind::Fault
                | Kind::Callable
                | Kind::Bridge
                | Kind::Erased
                | Kind::Dictionary
                | Kind::Scalar
                | Kind::Buffer
                | Kind::Bytes => {
                    unreachable!("a typed pointer names a value object")
                }
            }
        }
        Repr::Sequence => {
            // SAFETY: An in-place sequence contains a pointer and two u64 fields.
            let (buffer_ptr, start, len) = unsafe {
                (
                    read::<*const Buffer>(address.add(abi::SEQUENCE_BUFFER as usize)),
                    read::<u64>(address.add(abi::SEQUENCE_START as usize)),
                    read::<u64>(address.add(abi::SEQUENCE_LEN as usize)),
                )
            };
            // SAFETY: Its buffer and layout remain live for this traversal.
            let buffer = unsafe { &*buffer_ptr };
            let (kind, stride, _) = table.payload(buffer.header.layout, 0);
            let [slot] = table.slots(buffer.header.layout, 0) else {
                unreachable!("a sequence buffer stores one typed element")
            };
            if kind == Kind::Bytes {
                debug_assert_eq!(stride, 1);
                let start = usize::try_from(start).map_err(|_| Refused::Exhausted)?;
                let len = usize::try_from(len).map_err(|_| Refused::Exhausted)?;
                // SAFETY: The verified window lies within the byte buffer.
                let bytes = unsafe {
                    slice::from_raw_parts(buffer_ptr.add(1).cast::<u8>().add(start), len)
                };
                leaf(17, bytes)
            } else {
                debug_assert_eq!(kind, Kind::Buffer);
                let mut state = started(18);
                len.hash(&mut state);
                push(
                    work,
                    Step::Sequence {
                        window: Window {
                            buffer: buffer_ptr,
                            start,
                            len,
                            stride,
                            repr: slot.repr,
                        },
                        next: 0,
                        state,
                    },
                )?;
                return Ok(());
            }
        }
        // SAFETY: Each scalar is read at its verified width from a live slot.
        _ => unsafe {
            match repr {
                Repr::Unit => leaf(0, ()),
                Repr::Bool | Repr::U8 => leaf(1, read::<u8>(address)),
                Repr::I8 => leaf(2, read::<i8>(address)),
                Repr::I16 => leaf(3, read::<i16>(address)),
                Repr::I32 => leaf(4, read::<i32>(address)),
                Repr::I64 => leaf(5, read::<i64>(address)),
                Repr::I128 => leaf(6, wide(address) as i128),
                Repr::U16 => leaf(7, read::<u16>(address)),
                Repr::U32 => leaf(8, read::<u32>(address)),
                Repr::U64 => leaf(9, read::<u64>(address)),
                Repr::U128 => leaf(10, wide(address)),
                Repr::Float => {
                    let bits = read::<u64>(address);
                    leaf(11, if bits & !(1u64 << 63) == 0 { 0 } else { bits })
                }
                Repr::F32 => leaf(12, read::<u32>(address)),
                Repr::F64 => leaf(13, read::<u64>(address)),
                Repr::Pointer | Repr::Sequence => unreachable!(),
            }
        },
    });
    Ok(())
}

unsafe fn read<T: Copy>(address: *const u8) -> T {
    // SAFETY: A typed address carries initialized bytes for this scalar.
    unsafe { ptr::read_unaligned(address.cast::<T>()) }
}

unsafe fn wide(address: *const u8) -> u128 {
    // SAFETY: A 128-bit scalar occupies two successive initialized u64 words.
    let (low, high) = unsafe { (read::<u64>(address), read::<u64>(address.add(8))) };
    u128::from(low) | (u128::from(high) << 64)
}

unsafe fn element(window: Window, index: u64) -> Result<*const u8, Refused> {
    let position = window.start.checked_add(index).ok_or(Refused::Exhausted)?;
    let offset = usize::try_from(position)
        .ok()
        .and_then(|position| position.checked_mul(window.stride))
        .and_then(|bytes| bytes.checked_add(size_of::<Buffer>()))
        .ok_or(Refused::Exhausted)?;
    // SAFETY: The verified window spans this initialized element.
    Ok(unsafe { window.buffer.cast::<u8>().add(offset) })
}
