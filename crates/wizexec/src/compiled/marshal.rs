use super::abi::{Buffer, Header, LayoutId, Sequence, Text};
use super::bridge::Handle;
use super::layouts::{Kind, Repr, Table};
use super::object::Objects;
use super::{Refused, adapt, text};
use crate::interp::value::{Value, WzBytes, WzList};
use std::ptr::{self, NonNull};
use wizir::ids::{EnumId, StructId};
use wizir::numeric::{FixedInt, IntKind, RawFloat};

pub(super) unsafe fn read(
    table: Table<'_>,
    layout: LayoutId,
    src: *const u8,
    floor: usize,
    callbacks: &mut super::callbacks::Registry,
) -> Result<Value, Refused> {
    if ptr::from_ref(&src).addr() <= floor {
        return Err(Refused::Exhausted);
    }
    let row = table.layouts[layout.0 as usize];
    // SAFETY: Every slot is borrowed from an initialized value matching this verified layout.
    unsafe {
        Ok(match row.repr {
            Repr::Unit => Value::Unit,
            Repr::Bool => Value::Bool(src.read() != 0),
            Repr::Float => Value::Float(src.cast::<f64>().read_unaligned()),
            Repr::F32 => Value::Raw(RawFloat::from_f32(src.cast::<f32>().read_unaligned())),
            Repr::F64 => Value::Raw(RawFloat::from_f64(src.cast::<f64>().read_unaligned())),
            Repr::I64 => Value::Int(src.cast::<i64>().read_unaligned()),
            Repr::Sequence => {
                let window = src.cast::<Sequence>().read_unaligned();
                let (kind, stride, _) = table.payload(layout, 0);
                let base = window
                    .buffer
                    .add(1)
                    .cast::<u8>()
                    .add(window.start as usize * stride);
                let len = window.len as usize;
                if kind == Kind::Bytes {
                    let mut bytes = Vec::new();
                    bytes
                        .try_reserve_exact(len)
                        .map_err(|_| Refused::Exhausted)?;
                    bytes.extend_from_slice(std::slice::from_raw_parts(base, len));
                    Value::Bytes(WzBytes::new(bytes))
                } else {
                    let element = table.slots(layout, 0)[0].layout;
                    let mut values = Vec::new();
                    values
                        .try_reserve_exact(len)
                        .map_err(|_| Refused::Exhausted)?;
                    for index in 0..len {
                        values.push(read(
                            table,
                            element,
                            base.add(index * stride),
                            floor,
                            callbacks,
                        )?);
                    }
                    Value::List(WzList::new(values))
                }
            }
            Repr::Pointer => {
                let block = src.cast::<*const Header>().read_unaligned();
                match row.kind {
                    Kind::Callable => callbacks.register(
                        layout,
                        NonNull::new(block.cast_mut().cast()).expect("a live callback"),
                    ),
                    Kind::Handle => (*block.cast::<Handle>()).value.clone(),
                    Kind::Text => Value::str(text::text_str(block.cast())),
                    Kind::Variant | Kind::Desc | Kind::Block | Kind::Denial => {
                        let tag = (*block).tag;
                        let slots = table.slots(layout, tag);
                        let mut children = Vec::new();
                        children
                            .try_reserve_exact(slots.len())
                            .map_err(|_| Refused::Exhausted)?;
                        for slot in slots {
                            children.push(read(
                                table,
                                slot.layout,
                                block.byte_add(slot.offset as usize).cast(),
                                floor,
                                callbacks,
                            )?);
                        }
                        if matches!(row.kind, Kind::Variant | Kind::Desc) {
                            Value::new_enum(EnumId(row.nominal), tag, children)
                        } else if row.nominal == u32::MAX {
                            Value::new_tuple(children)
                        } else {
                            Value::new_struct(StructId(row.nominal), children)
                        }
                    }
                    _ => unreachable!("a host operation requires a transportable argument"),
                }
            }
            repr => {
                let kind = match repr {
                    Repr::I8 => IntKind::I8,
                    Repr::I16 => IntKind::I16,
                    Repr::I32 => IntKind::I32,
                    Repr::I128 => IntKind::I128,
                    Repr::U8 => IntKind::U8,
                    Repr::U16 => IntKind::U16,
                    Repr::U32 => IntKind::U32,
                    Repr::U64 => IntKind::U64,
                    Repr::U128 => IntKind::U128,
                    _ => unreachable!(),
                };
                let mut bytes = [0; 16];
                ptr::copy_nonoverlapping(src, bytes.as_mut_ptr(), adapt::width(repr));
                Value::Fixed(FixedInt::wrap(kind, u128::from_le_bytes(bytes)))
            }
        })
    }
}

pub(super) unsafe fn write(
    memory: &mut Objects<'_>,
    layout: LayoutId,
    value: &Value,
    dst: *mut u8,
    floor: usize,
) -> Result<(), Refused> {
    if ptr::from_ref(&dst).addr() <= floor {
        return Err(Refused::Exhausted);
    }
    let table = memory.table();
    let row = table.layouts[layout.0 as usize];
    // SAFETY: A checked host signature supplies one destination slot of the matching width.
    unsafe {
        match value {
            Value::Unit => debug_assert_eq!(row.repr, Repr::Unit),
            Value::Bool(value) => dst.write(u8::from(*value)),
            Value::Int(value) => dst.cast::<i64>().write_unaligned(*value),
            Value::Float(value) => dst.cast::<f64>().write_unaligned(*value),
            Value::Fixed(value) => ptr::copy_nonoverlapping(
                value.bits().to_le_bytes().as_ptr(),
                dst,
                adapt::width(row.repr),
            ),
            Value::Raw(value) => ptr::copy_nonoverlapping(
                value.bits().to_le_bytes().as_ptr(),
                dst,
                adapt::width(row.repr),
            ),
            Value::List(_) | Value::Bytes(_) => sequence(memory, layout, value, dst, floor)?,
            _ => {
                debug_assert_eq!(row.repr, Repr::Pointer);
                let object = pointer(memory, layout, value, floor)?;
                dst.cast::<*mut Header>().write_unaligned(object.as_ptr());
            }
        }
    }
    Ok(())
}

unsafe fn pointer(
    memory: &mut Objects<'_>,
    layout: LayoutId,
    value: &Value,
    floor: usize,
) -> Result<NonNull<Header>, Refused> {
    let table = memory.table();
    // SAFETY: Constructors publish a complete object. Every unfilled counted field is null on failure.
    unsafe {
        match value {
            Value::Host(_) | Value::Secret(_) => {
                assert_eq!(table.layouts[layout.0 as usize].kind, Kind::Handle);
                value
                    .admit_host(memory.memory(), memory.task())
                    .map_err(|limit| Refused::Limit(Box::new(limit)))?;
                let owner = memory.allocate(layout, size_of::<Handle>())?;
                let handle = owner.cast::<Handle>().as_ptr();
                ptr::addr_of_mut!((*handle).value).write(value.clone());
                Ok(owner)
            }
            Value::Str(text) => {
                let bytes = text.as_ref().as_bytes();
                let owner = memory.allocate(layout, size_of::<Text>() + bytes.len())?;
                let block = owner.cast::<Text>().as_ptr();
                (*block).len = bytes.len() as u64;
                ptr::copy_nonoverlapping(bytes.as_ptr(), block.add(1).cast(), bytes.len());
                Ok(owner)
            }
            Value::Enum(fields) | Value::Struct(fields) | Value::Tuple(fields) => {
                let tag = fields.variant();
                let slots = table.slots(layout, tag);
                assert_eq!(slots.len(), fields.len());
                let (_, bytes, offsets) = table.payload(layout, tag);
                let owner = memory.allocate(layout, bytes)?;
                let block = owner.as_ptr();
                (*block).tag = tag;
                for &offset in offsets {
                    block
                        .byte_add(offset as usize)
                        .cast::<*mut Header>()
                        .write_unaligned(ptr::null_mut());
                }
                for (slot, value) in slots.iter().zip(fields.iter()) {
                    let dst = block.byte_add(slot.offset as usize).cast();
                    if let Err(error) = write(memory, slot.layout, value, dst, floor) {
                        memory.consume(owner);
                        return Err(error);
                    }
                }
                Ok(owner)
            }
            _ => unreachable!("a checked host result has a known representation"),
        }
    }
}

unsafe fn sequence(
    memory: &mut Objects<'_>,
    layout: LayoutId,
    value: &Value,
    dst: *mut u8,
    floor: usize,
) -> Result<(), Refused> {
    let table = memory.table();
    let (_, stride, _) = table.payload(layout, 0);
    let len = match value {
        Value::Bytes(bytes) => bytes.as_slice().len(),
        Value::List(values) => values.len(),
        _ => unreachable!(),
    };
    let bytes = len
        .checked_mul(stride)
        .and_then(|n| n.checked_add(size_of::<Buffer>()))
        .ok_or(Refused::Exhausted)?;
    let owner = memory.allocate(layout, bytes)?;
    let buffer = owner.cast::<Buffer>().as_ptr();
    // SAFETY: Capacity covers the checked extent, and only initialized elements count as live.
    unsafe {
        (*buffer).capacity = len as u64;
        (*buffer).len = 0;
        let base = buffer.add(1).cast::<u8>();
        match value {
            Value::Bytes(bytes) => {
                assert_eq!(stride, 1);
                ptr::copy_nonoverlapping(bytes.as_slice().as_ptr(), base, len);
                (*buffer).len = len as u64;
            }
            Value::List(values) => {
                let element = table.slots(layout, 0)[0].layout;
                for (index, item) in values.iter().enumerate() {
                    if let Err(error) =
                        write(memory, element, &item, base.add(index * stride), floor)
                    {
                        memory.consume(owner);
                        return Err(error);
                    }
                    (*buffer).len += 1;
                }
            }
            _ => unreachable!(),
        }
        dst.cast::<Sequence>().write_unaligned(Sequence {
            buffer,
            start: 0,
            len: len as u64,
        });
    }
    Ok(())
}
