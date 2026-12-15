use std::mem::size_of;
use std::ptr::{self, NonNull};

use super::abi::{Buffer, Context, Header, LayoutId, Text};
use super::layouts::{Kind, Repr};
use super::results::{Field, construct};
use super::start::{exhausted, inspect, wizzy_alloc, wizzy_free};
use super::text::owned_text;

unsafe fn field_layout(context: *mut Context, layout: LayoutId, tag: u32) -> LayoutId {
    // SAFETY: The active task owns the immutable metadata table.
    unsafe {
        inspect(context, None, |table| {
            let [slot] = table.slots(layout, tag) else {
                unreachable!("ambient constructor has one field")
            };
            Ok(slot.layout)
        })
        .expect("ambient constructor metadata is fixed")
    }
}

/// # Safety
/// The task is active and `layout` is `Result<Option<String>, Utf8Error>`.
pub(super) unsafe fn line(
    context: *mut Context,
    layout: LayoutId,
    bytes: Option<Vec<u8>>,
) -> *mut Header {
    // SAFETY: The concrete nested layouts are present in the active table.
    unsafe {
        let (tag, child) = match bytes {
            None => {
                let option = field_layout(context, layout, 0);
                (0, construct(context, option, 1, Field::Empty))
            }
            Some(mut bytes) => {
                if bytes.last() == Some(&b'\n') {
                    bytes.pop();
                    if bytes.last() == Some(&b'\r') {
                        bytes.pop();
                    }
                }
                match std::str::from_utf8(&bytes) {
                    Ok(line) => {
                        let option = field_layout(context, layout, 0);
                        let text = field_layout(context, option, 0);
                        let value = owned_text(context, text, line);
                        (0, construct(context, option, 0, Field::Owned(value.cast())))
                    }
                    Err(error) => {
                        let layout = field_layout(context, layout, 1);
                        let value =
                            construct(context, layout, 0, Field::Int(error.valid_up_to() as i64));
                        (1, value)
                    }
                }
            }
        };
        construct(context, layout, tag, Field::Owned(child))
    }
}

/// # Safety
/// The task is active and `layout` is Option<Bytes>.
pub(super) unsafe fn bytes(
    context: *mut Context,
    layout: LayoutId,
    bytes: Option<Vec<u8>>,
) -> *mut Header {
    // SAFETY: The concrete Bytes layout is the Some field's layout.
    unsafe {
        match bytes {
            None => construct(context, layout, 1, Field::Empty),
            Some(bytes) => {
                let buffer_layout = field_layout(context, layout, 0);
                let buffer = super::bytes::buffer(context, buffer_layout, &bytes);
                construct(context, layout, 0, Field::Sequence(buffer))
            }
        }
    }
}

/// # Safety
/// The task is active and `layout` is Option<String>.
pub(super) unsafe fn optional(
    context: *mut Context,
    layout: LayoutId,
    value: Option<&str>,
) -> *mut Header {
    // SAFETY: The concrete String layout is the Some field's layout.
    unsafe {
        match value {
            None => construct(context, layout, 1, Field::Empty),
            Some(value) => {
                let text_layout = field_layout(context, layout, 0);
                let text = owned_text(context, text_layout, value);
                construct(context, layout, 0, Field::Owned(text.cast()))
            }
        }
    }
}

/// # Safety
/// The task is active and `layout` is List<String>.
pub(super) unsafe fn strings(
    context: *mut Context,
    layout: LayoutId,
    values: &[String],
) -> *mut Buffer {
    // SAFETY: The active task owns the immutable metadata table.
    let text_layout = unsafe {
        inspect(context, None, |table| {
            let (kind, stride, _) = table.payload(layout, 0);
            let [slot] = table.slots(layout, 0) else {
                unreachable!("List<String> has one element")
            };
            assert_eq!(kind, Kind::Buffer);
            assert_eq!(stride, size_of::<*mut Text>());
            assert_eq!(slot.repr, Repr::Pointer);
            Ok(slot.layout)
        })
        .expect("List<String> metadata is fixed")
    };
    let Some(total) = values
        .len()
        .checked_mul(size_of::<*mut Text>())
        .and_then(|bytes| bytes.checked_add(size_of::<Buffer>()))
        .filter(|&bytes| isize::try_from(bytes).is_ok())
        .and_then(|bytes| u64::try_from(bytes).ok())
    else {
        // SAFETY: The requested buffer cannot fit a native allocation.
        unsafe { exhausted(context) };
        return ptr::null_mut();
    };
    // SAFETY: The allocation includes the buffer prefix and every pointer slot.
    let buffer = unsafe { wizzy_alloc(context, layout, total).cast::<Buffer>() };
    let Some(buffer) = NonNull::new(buffer) else {
        return ptr::null_mut();
    };
    // SAFETY: No elements are initialized yet.
    unsafe {
        (*buffer.as_ptr()).len = 0;
        (*buffer.as_ptr()).capacity = values.len() as u64;
    }
    for value in values {
        // SAFETY: Each fresh text transfers its count to one initialized buffer slot.
        let text = unsafe { owned_text(context, text_layout, value) };
        if text.is_null() {
            // SAFETY: Only the initialized prefix is visited when the buffer is freed.
            unsafe {
                (*buffer.as_ptr()).header.count.set(0);
                wizzy_free(context, buffer.as_ptr().cast());
            }
            return ptr::null_mut();
        }
        // SAFETY: The current len is strictly below the allocated capacity.
        unsafe {
            let index = (*buffer.as_ptr()).len as usize;
            buffer
                .as_ptr()
                .add(1)
                .cast::<*mut Text>()
                .add(index)
                .write(text);
            (*buffer.as_ptr()).len += 1;
        }
    }
    buffer.as_ptr()
}
