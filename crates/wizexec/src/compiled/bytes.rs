use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::slice;

use super::Refused;
use super::abi::{Buffer, Context, Header, LayoutId, Sequence, SiteId, Status, Text};
use super::layouts::{Kind, Repr, Table};
use super::start::{exhausted, inspect, panic_at, wizzy_alloc, wizzy_free};
use super::text::{owned_text, text_bytes};

/// # Safety
/// The active task reports a failed numeric write at `site`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_byte_error(
    context: *mut Context,
    offset: i64,
    len: i64,
    width: u32,
    site: SiteId,
) -> Status {
    // SAFETY: This call belongs to the active task and its source site.
    unsafe {
        panic_at(
            context,
            site,
            format!("write of {width} bytes at {offset} is out of bounds (length {len})"),
        )
    }
}

unsafe fn buffer(context: *mut Context, layout: LayoutId, bytes: &[u8]) -> *mut Buffer {
    let Some(total) = size_of::<Buffer>()
        .checked_add(bytes.len())
        .filter(|&size| isize::try_from(size).is_ok())
        .and_then(|size| u64::try_from(size).ok())
    else {
        // SAFETY: The requested object cannot fit a native allocation.
        unsafe { exhausted(context) };
        return ptr::null_mut();
    };
    // SAFETY: The allocation covers the buffer prefix and its exact byte capacity.
    let result = unsafe { wizzy_alloc(context, layout, total).cast::<Buffer>() };
    let Some(result) = NonNull::new(result) else {
        return ptr::null_mut();
    };
    // SAFETY: The fresh allocation has space for the initialized byte extent.
    unsafe {
        (*result.as_ptr()).len = bytes.len() as u64;
        (*result.as_ptr()).capacity = bytes.len() as u64;
        ptr::copy_nonoverlapping(bytes.as_ptr(), result.as_ptr().add(1).cast(), bytes.len());
    }
    result.as_ptr()
}

unsafe fn byte_window<'source>(
    context: *mut Context,
    source: *const Sequence,
    expected: Kind,
) -> Option<&'source [u8]> {
    // SAFETY: The source window and its buffer remain live while the task is stopped.
    unsafe {
        inspect(context, None, |table| {
            let source = &*source;
            let buffer = &*source.buffer;
            let (kind, stride, _) = table.payload(buffer.header.layout, 0);
            assert_eq!(kind, expected);
            assert_eq!(stride, 1);
            let [element] = table.slots(buffer.header.layout, 0) else {
                unreachable!("a byte buffer has one element")
            };
            assert_eq!(element.repr, Repr::U8);
            let end = source
                .start
                .checked_add(source.len)
                .ok_or(Refused::Exhausted)?;
            assert!(end <= buffer.len);
            let start = usize::try_from(source.start).map_err(|_| Refused::Exhausted)?;
            let len = usize::try_from(source.len).map_err(|_| Refused::Exhausted)?;
            let bytes = slice::from_raw_parts(source.buffer.add(1).cast::<u8>().add(start), len);
            Ok(bytes)
        })
    }
}

/// # Safety
/// The active task lends a live UTF-8 text and `layout` is the Bytes buffer layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_encode_utf8(
    context: *mut Context,
    layout: LayoutId,
    source: *const Text,
) -> *mut Buffer {
    // SAFETY: The borrowed text stays live through the copy.
    unsafe { buffer(context, layout, text_bytes(source)) }
}

/// # Safety
/// The active task lends a live List<Byte> window and `layout` is the Bytes buffer layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_list_to_bytes(
    context: *mut Context,
    layout: LayoutId,
    source: *const Sequence,
) -> *mut Buffer {
    // SAFETY: The compiler supplies a typed List<Byte> window.
    let Some(bytes) = (unsafe { byte_window(context, source, Kind::Buffer) }) else {
        return ptr::null_mut();
    };
    // SAFETY: The borrowed window stays live through the copy.
    unsafe { buffer(context, layout, bytes) }
}

#[derive(Clone, Copy)]
struct Variant {
    bytes: u64,
    child: usize,
}

#[derive(Clone, Copy)]
struct Decode {
    ok: Variant,
    err: Variant,
    error_bytes: u64,
    error_at: usize,
}

fn decode_layouts(table: Table<'_>, result: LayoutId, text: LayoutId, error: LayoutId) -> Decode {
    assert_eq!(table.payload(text, 0).0, Kind::Text);
    let (kind, ok_size, _) = table.payload(result, 0);
    assert_eq!(kind, Kind::Variant);
    let (kind, err_size, _) = table.payload(result, 1);
    assert_eq!(kind, Kind::Variant);
    let (kind, error_size, _) = table.payload(error, 0);
    assert_eq!(kind, Kind::Block);
    let [ok_child] = table.slots(result, 0) else {
        unreachable!("Ok has one String payload")
    };
    let [err_child] = table.slots(result, 1) else {
        unreachable!("Err has one Utf8Error payload")
    };
    let [at] = table.slots(error, 0) else {
        unreachable!("Utf8Error has one Int field")
    };
    assert_eq!(ok_child.repr, Repr::Pointer);
    assert_eq!(err_child.repr, Repr::Pointer);
    assert_eq!(at.repr, Repr::I64);
    Decode {
        ok: Variant {
            bytes: ok_size as u64,
            child: ok_child.offset as usize,
        },
        err: Variant {
            bytes: err_size as u64,
            child: err_child.offset as usize,
        },
        error_bytes: error_size as u64,
        error_at: at.offset as usize,
    }
}

unsafe fn free_child(context: *mut Context, child: *mut Header) {
    // SAFETY: The unpublished child holds its sole count and all of its fields are initialized.
    unsafe {
        (*child).count.set(0);
        wizzy_free(context, child);
    }
}

/// # Safety
/// The active task lends a live Bytes window. `result`, `text_layout` and `error` are the
/// concrete `Result<String, Utf8Error>`, `String` and `Utf8Error` layouts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_decode_utf8(
    context: *mut Context,
    result: LayoutId,
    text_layout: LayoutId,
    error: LayoutId,
    source: *const Sequence,
) -> *mut Header {
    // SAFETY: The compiler supplies a typed Bytes window.
    let Some(bytes) = (unsafe { byte_window(context, source, Kind::Bytes) }) else {
        return ptr::null_mut();
    };
    // SAFETY: The table borrow ends before any allocation and only plain offsets survive.
    let Some(layouts) = (unsafe {
        inspect(context, None, |table| {
            Ok(decode_layouts(table, result, text_layout, error))
        })
    }) else {
        return ptr::null_mut();
    };
    let (tag, variant, child) = match std::str::from_utf8(bytes) {
        Ok(text) => {
            // SAFETY: Validation established that the borrowed bytes are UTF-8.
            let child = unsafe { owned_text(context, text_layout, text).cast::<Header>() };
            (0, layouts.ok, child)
        }
        Err(reason) => {
            // SAFETY: The error allocation is large enough for its one Int field.
            let child = unsafe { wizzy_alloc(context, error, layouts.error_bytes) };
            if !child.is_null() {
                // SAFETY: The field offset comes from this concrete Utf8Error layout.
                unsafe {
                    ptr::write_unaligned(
                        child.cast::<u8>().add(layouts.error_at).cast::<i64>(),
                        reason.valid_up_to() as i64,
                    );
                }
            }
            (1, layouts.err, child)
        }
    };
    if child.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: The chosen variant size includes its one counted child field.
    let parent = unsafe { wizzy_alloc(context, result, variant.bytes) };
    if parent.is_null() {
        // SAFETY: The unpublished child has no other owner.
        unsafe { free_child(context, child) };
        return ptr::null_mut();
    }
    // SAFETY: Both concrete variants hold one child pointer at the copied typed offset.
    unsafe {
        (*parent).tag = tag;
        ptr::write_unaligned(
            parent.cast::<u8>().add(variant.child).cast::<*mut Header>(),
            child,
        );
    }
    parent
}
