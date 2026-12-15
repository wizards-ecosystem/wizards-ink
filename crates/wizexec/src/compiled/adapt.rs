use std::ptr::{self, NonNull};

use super::Refused;
use super::abi::{Buffer, Header, LayoutId, Sequence, Store, TrapKind};
use super::failure::Cause;
use super::layouts::{Kind, Repr, Slot};
use super::object::{Objects, Release};
use super::stores;

#[derive(Clone, Copy)]
struct Value {
    source: LayoutId,
    src: *const u8,
    target: LayoutId,
    dst: *mut u8,
}

enum Job {
    Value(Value),
    Elements {
        item: Value,
        width: usize,
        stride: usize,
        remaining: usize,
    },
    Rows {
        from: *const Store,
        to: *mut Store,
        cursor: usize,
    },
}

const INVALID: Cause = Cause::Trap(TrapKind::Unreachable);
const EXHAUSTED: Cause = Cause::Memory(Refused::Exhausted);

fn push(stack: &mut Vec<Job>, job: Job) -> Result<(), Cause> {
    stack.try_reserve(1).map_err(|_| EXHAUSTED)?;
    stack.push(job);
    Ok(())
}

fn fields(
    stack: &mut Vec<Job>,
    source: &[Slot],
    src: *const u8,
    target: &[Slot],
    dst: *mut u8,
) -> Result<(), Cause> {
    if source.len() != target.len() {
        return Err(INVALID);
    }
    for (from, to) in source.iter().zip(target).rev() {
        push(
            stack,
            Job::Value(Value {
                source: from.layout,
                src: src.wrapping_add(from.offset as usize),
                target: to.layout,
                dst: dst.wrapping_add(to.offset as usize),
            }),
        )?;
    }
    Ok(())
}

impl Objects<'_> {
    fn empty(&mut self, layout: LayoutId, bytes: usize) -> Result<*mut Header, Cause> {
        let object = self
            .allocate(layout, bytes)
            .map_err(Cause::Memory)?
            .as_ptr();
        // SAFETY: All unfilled counted fields must be null until their jobs complete.
        unsafe { ptr::write_bytes(object.add(1).cast::<u8>(), 0, bytes - size_of::<Header>()) }
        Ok(object)
    }

    pub(super) unsafe fn adapt(
        &mut self,
        source: LayoutId,
        src: *const u8,
        target: LayoutId,
        dst: *mut u8,
    ) -> Result<(), Cause> {
        let root = Value {
            source,
            src,
            target,
            dst,
        };
        let repr = self.table().layouts[target.0 as usize].repr;
        let counted = matches!(repr, Repr::Pointer | Repr::Sequence);
        // SAFETY: A counted representation always starts with its owning pointer.
        unsafe {
            if counted {
                dst.cast::<*mut Header>().write_unaligned(ptr::null_mut());
            }
            let result = self.convert(root);
            if result.is_err()
                && counted
                && let Some(header) = NonNull::new(dst.cast::<*mut Header>().read_unaligned())
            {
                let count = &header.as_ref().count;
                count.set(count.get() - 1);
                if count.get() == 0 {
                    self.drain(Some(header), &mut Vec::new(), Release::Consumed);
                }
            }
            result
        }
    }

    unsafe fn convert(&mut self, root: Value) -> Result<(), Cause> {
        let table = self.table();
        let mut stack = Vec::new();
        push(&mut stack, Job::Value(root))?;
        // SAFETY: Parent jobs attach zeroed destinations to the root before scheduling
        // children. The borrowed source keeps every field and sequence window alive.
        unsafe {
            while let Some(job) = stack.pop() {
                let value = match job {
                    Job::Value(value) => value,
                    Job::Elements {
                        item,
                        width,
                        stride,
                        remaining,
                    } => {
                        if remaining > 1 {
                            let next = Value {
                                src: item.src.add(width),
                                dst: item.dst.add(stride),
                                ..item
                            };
                            push(
                                &mut stack,
                                Job::Elements {
                                    item: next,
                                    width,
                                    stride,
                                    remaining: remaining - 1,
                                },
                            )?;
                        }
                        item
                    }
                    Job::Rows {
                        from,
                        to,
                        mut cursor,
                    } => {
                        if let Some(index) = stores::next(from, &mut cursor) {
                            let a = (*from).header.layout;
                            let b = (*to).header.layout;
                            let (_, width, _) = table.payload(a, 0);
                            let (_, stride, _) = table.payload(b, 0);
                            push(&mut stack, Job::Rows { from, to, cursor })?;
                            fields(
                                &mut stack,
                                table.slots(a, 0),
                                stores::entry(from, width, index),
                                table.slots(b, 0),
                                stores::entry(to, stride, index).cast_mut(),
                            )?;
                        }
                        continue;
                    }
                };
                let Value {
                    source,
                    src,
                    target,
                    dst,
                } = value;
                let a = table.layouts.get(source.0 as usize).ok_or(INVALID)?;
                let b = table.layouts.get(target.0 as usize).ok_or(INVALID)?;
                if source == target
                    || a.kind == b.kind && matches!(a.kind, Kind::Dictionary | Kind::Erased)
                {
                    copy(a.repr, src, dst);
                } else if a.kind == Kind::Erased {
                    let object = src.cast::<*const Header>().read_unaligned();
                    let id = (*object).layout;
                    if table.layouts[id.0 as usize].kind != Kind::Boxed {
                        return Err(INVALID);
                    }
                    let field = table.slots(id, 0)[0];
                    push(
                        &mut stack,
                        Job::Value(Value {
                            source: field.layout,
                            src: object.cast::<u8>().add(field.offset as usize),
                            ..value
                        }),
                    )?;
                } else if b.kind == Kind::Erased {
                    if a.boxed == LayoutId::ABSENT {
                        return Err(INVALID);
                    }
                    let (_, size, _) = table.payload(a.boxed, 0);
                    let field = table.slots(a.boxed, 0)[0];
                    let object = self.empty(a.boxed, size)?;
                    dst.cast::<*mut Header>().write_unaligned(object);
                    copy(a.repr, src, object.cast::<u8>().add(field.offset as usize));
                } else if a.kind != b.kind {
                    return Err(INVALID);
                } else {
                    match b.kind {
                        Kind::Buffer | Kind::Bytes => {
                            let window = src.cast::<Sequence>().read_unaligned();
                            let len = window.len as usize;
                            let (_, width, _) = table.payload(source, 0);
                            let (_, stride, _) = table.payload(target, 0);
                            let size = len
                                .checked_mul(stride)
                                .and_then(|n| n.checked_add(size_of::<Buffer>()))
                                .ok_or(EXHAUSTED)?;
                            let buffer = self.empty(target, size)?.cast::<Buffer>();
                            (*buffer).capacity = window.len;
                            (*buffer).len = window.len;
                            dst.cast::<Sequence>().write_unaligned(Sequence {
                                buffer,
                                start: 0,
                                len: window.len,
                            });
                            if len != 0 {
                                let item = Value {
                                    source: table.slots(source, 0)[0].layout,
                                    src: window
                                        .buffer
                                        .add(1)
                                        .cast::<u8>()
                                        .add(window.start as usize * width),
                                    target: table.slots(target, 0)[0].layout,
                                    dst: buffer.add(1).cast::<u8>(),
                                };
                                push(
                                    &mut stack,
                                    Job::Elements {
                                        item,
                                        width,
                                        stride,
                                        remaining: len,
                                    },
                                )?;
                            }
                        }
                        Kind::Map | Kind::Set | Kind::Deque | Kind::Heap => {
                            let from = src.cast::<*const Store>().read_unaligned();
                            let capacity = (*from).capacity;
                            let (_, stride, _) = table.payload(target, 0);
                            let size = stores::size(b.kind, capacity, stride).ok_or(EXHAUSTED)?;
                            let prefix = stores::size(b.kind, capacity, 0).ok_or(EXHAUSTED)?;
                            let to = self.empty(target, size)?.cast::<Store>();
                            let first = size_of::<Header>();
                            ptr::copy_nonoverlapping(
                                from.cast::<u8>().add(first),
                                to.cast::<u8>().add(first),
                                prefix - first,
                            );
                            dst.cast::<*mut Store>().write_unaligned(to);
                            push(
                                &mut stack,
                                Job::Rows {
                                    from,
                                    to,
                                    cursor: 0,
                                },
                            )?;
                        }
                        Kind::Block
                        | Kind::Variant
                        | Kind::Desc
                        | Kind::Denial
                        | Kind::Arena
                        | Kind::Graph => {
                            let from = src.cast::<*const Header>().read_unaligned();
                            let tag = (*from).tag;
                            let (_, bytes, _) = table.payload(target, tag);
                            let to = self.empty(target, bytes)?;
                            (*to).tag = tag;
                            dst.cast::<*mut Header>().write_unaligned(to);
                            fields(
                                &mut stack,
                                table.slots(source, tag),
                                from.cast(),
                                table.slots(target, tag),
                                to.cast(),
                            )?;
                        }
                        _ => return Err(INVALID),
                    }
                }
            }
        }
        Ok(())
    }
}

fn width(repr: Repr) -> usize {
    match repr {
        Repr::Unit => 0,
        Repr::Bool | Repr::I8 | Repr::U8 => 1,
        Repr::I16 | Repr::U16 => 2,
        Repr::I32 | Repr::U32 | Repr::F32 => 4,
        Repr::I64 | Repr::U64 | Repr::Float | Repr::F64 | Repr::Pointer => 8,
        Repr::I128 | Repr::U128 => 16,
        Repr::Sequence => size_of::<Sequence>(),
    }
}

unsafe fn retain(pointer: *mut Header) {
    // SAFETY: The source owns a live count throughout native adaptation.
    unsafe {
        let count = &(*pointer).count;
        count.set(count.get() + 1);
    }
}

unsafe fn copy(repr: Repr, src: *const u8, dst: *mut u8) {
    // SAFETY: The caller supplies disjoint initialized source and writable destination slots.
    unsafe {
        match repr {
            Repr::Pointer => {
                let pointer = src.cast::<*mut Header>().read_unaligned();
                retain(pointer);
                dst.cast::<*mut Header>().write_unaligned(pointer);
            }
            Repr::Sequence => {
                let sequence = src.cast::<Sequence>().read_unaligned();
                retain(sequence.buffer.cast());
                dst.cast::<Sequence>().write_unaligned(sequence);
            }
            _ => ptr::copy_nonoverlapping(src, dst, width(repr)),
        }
    }
}
