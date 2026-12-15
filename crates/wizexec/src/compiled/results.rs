use std::ptr;

use super::abi::{Context, Header, LayoutId};
use super::layouts::Repr;
use super::start::{inspect, wizzy_alloc, wizzy_free};

pub(super) enum Field {
    Empty,
    Int(i64),
    Float(f64),
    Single(f32),
    Owned(*mut Header),
}

/// # Safety
/// The task is active. The field matches the checked constructor and transfers
/// one live count for a pointer. A null child carries a pending allocation failure.
#[expect(
    clippy::needless_pass_by_value,
    reason = "an owned field transfers its count to the constructor"
)]
pub(super) unsafe fn construct(
    context: *mut Context,
    layout: LayoutId,
    tag: u32,
    field: Field,
) -> *mut Header {
    if matches!(&field, Field::Owned(child) if child.is_null()) {
        return ptr::null_mut();
    }
    // SAFETY: The caller supplies the concrete constructor and its sole field, if any.
    let (bytes, offset) = unsafe {
        inspect(context, None, |table| {
            let slots = table.slots(layout, tag);
            let offset = match (&field, slots) {
                (Field::Empty, []) => 0,
                (Field::Int(_), [slot]) if slot.repr == Repr::I64 => slot.offset,
                (Field::Float(_), [slot]) if slot.repr == Repr::Float => slot.offset,
                (Field::Single(_), [slot]) if slot.repr == Repr::F32 => slot.offset,
                (Field::Owned(_), [slot]) if slot.repr == Repr::Pointer => slot.offset,
                _ => unreachable!("constructor and field representation disagree"),
            };
            Ok((table.variant(layout, tag).1.bytes, offset))
        })
        .expect("reading fixed constructor metadata cannot allocate")
    };
    // SAFETY: The layout's fixed size includes its header and field.
    let block = unsafe { wizzy_alloc(context, layout, u64::from(bytes)) };
    if block.is_null() {
        if let Field::Owned(child) = field {
            // SAFETY: Construction consumed this child's count even on refusal.
            unsafe {
                let count = &(*child).count;
                count.set(count.get() - 1);
                if count.get() == 0 {
                    wizzy_free(context, child);
                }
            }
        }
        return block;
    }
    // SAFETY: The fresh block has the checked field representation at this offset.
    unsafe {
        (*block).tag = tag;
        let slot = block.byte_add(offset as usize);
        match field {
            Field::Empty => {}
            Field::Int(value) => slot.cast::<i64>().write_unaligned(value),
            Field::Float(value) => slot.cast::<f64>().write_unaligned(value),
            Field::Single(value) => slot.cast::<f32>().write_unaligned(value),
            Field::Owned(child) => slot.cast::<*mut Header>().write_unaligned(child),
        }
    }
    block
}
