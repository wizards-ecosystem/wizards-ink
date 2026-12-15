use std::cmp::Ordering;
use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::slice;

use super::abi::{Context, LayoutId, Text};
use super::start::{exhausted, wizzy_alloc};

/// # Safety
/// Both pointers name live, initialized text objects for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_text_compare(left: *const Text, right: *const Text) -> i32 {
    // SAFETY: The caller keeps both immutable text objects live.
    let order = unsafe { text_bytes(left).cmp(text_bytes(right)) };
    match order {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

/// # Safety
/// `context` is active, `layout` is its text layout, and `strings` names `count` live,
/// borrowed text pointers. Each input remains live until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_concat(
    context: *mut Context,
    layout: LayoutId,
    strings: *const *const Text,
    count: u64,
) -> *mut Text {
    let Ok(count) = usize::try_from(count) else {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    };
    let Some(input_bytes) = count.checked_mul(size_of::<*const Text>()) else {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    };
    if input_bytes > isize::MAX as usize {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    }

    let inputs: &[*const Text] = if count == 0 {
        &[]
    } else {
        // SAFETY: The caller supplies an initialized pointer array of this length.
        unsafe { slice::from_raw_parts(strings, count) }
    };
    let mut len = 0u64;
    for &input in inputs {
        // SAFETY: Every borrowed input is a live initialized text object.
        let Some(next) = len.checked_add(unsafe { (*input).len }) else {
            // SAFETY: The caller supplies the active context.
            return unsafe { exhausted(context).cast() };
        };
        len = next;
    }
    let Some(bytes) = (size_of::<Text>() as u64).checked_add(len) else {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    };
    let Ok(size) = usize::try_from(bytes) else {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    };
    if size > isize::MAX as usize {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    }

    // SAFETY: The requested extent is the exact header plus every borrowed input's bytes.
    let result = unsafe { wizzy_alloc(context, layout, bytes).cast::<Text>() };
    let Some(result) = NonNull::new(result) else {
        return ptr::null_mut();
    };
    // SAFETY: The allocation contains a Text header and `len` bytes after it.
    unsafe { (*result.as_ptr()).len = len };
    // SAFETY: The allocation is at least the size of Text.
    let mut destination = unsafe { result.as_ptr().add(1).cast::<u8>() };
    for &input in inputs {
        // SAFETY: Inputs stay live and the new allocation is disjoint from each input.
        let source = unsafe { text_bytes(input) };
        // SAFETY: The sum checked above bounds every copy within the fresh allocation.
        unsafe { ptr::copy_nonoverlapping(source.as_ptr(), destination, source.len()) };
        // SAFETY: The cursor remains within or one past the checked allocation.
        destination = unsafe { destination.add(source.len()) };
    }
    result.as_ptr()
}

/// # Safety
/// `text` names a live text object whose initialized byte extent is its length.
unsafe fn text_bytes<'text>(text: *const Text) -> &'text [u8] {
    // SAFETY: The caller keeps the object live and its byte extent initialized.
    unsafe { slice::from_raw_parts(text.add(1).cast::<u8>(), (*text).len as usize) }
}
