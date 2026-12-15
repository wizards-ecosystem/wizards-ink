use std::borrow::Cow;
use std::cmp::Ordering;
use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::slice;

use wizir::expr::{Align, FmtKind, FormatSpec};
use wizir::numeric::{FixedInt, FloatKind, IntKind, RawFloat};

use super::Refused;
use super::abi::{Buffer, Context, LayoutId, Sequence, SiteId, Text};
use super::layouts::{Repr, Table};
use super::start::{exhausted, wizzy_alloc};
use crate::interp::value::{FormatInput, SliceRequest, format_input};

/// # Safety
/// Both pointers name live, initialized text objects for the duration of the call.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_compare))]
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
/// `text` names a live UTF-8 text object.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_length))]
pub unsafe extern "C" fn wizzy_text_length(text: *const Text, bytes: u32) -> i64 {
    // SAFETY: The caller keeps the text live for this call.
    let text = unsafe { text_str(text) };
    if bytes != 0 {
        text.len() as i64
    } else {
        text.chars().count() as i64
    }
}

/// # Safety
/// `text` and `pattern` name live UTF-8 text objects.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_match))]
pub unsafe extern "C" fn wizzy_text_match(
    text: *const Text,
    pattern: *const Text,
    mode: u32,
) -> u8 {
    // SAFETY: Both inputs remain live throughout this call.
    let (text, pattern) = unsafe { (text_str(text), text_str(pattern)) };
    match mode {
        0 => text.contains(pattern),
        1 => text.starts_with(pattern),
        2 => text.ends_with(pattern),
        _ => unreachable!("a checked string match mode"),
    }
    .into()
}

/// # Safety
/// `context` is active and `text` names a live UTF-8 text object. `layout` is its text layout.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_slice))]
pub unsafe extern "C" fn wizzy_text_slice(
    context: *mut Context,
    layout: LayoutId,
    text: *const Text,
    start: i64,
    end: i64,
    inclusive: u8,
    bytes: u8,
    site: super::abi::SiteId,
) -> *mut Text {
    // SAFETY: The caller keeps the text live while its bytes are read.
    let text = unsafe { text_str(text) };
    match SliceRequest::new(start, end, inclusive != 0).text(text, bytes != 0) {
        // SAFETY: The source stays live and allocation copies its selected bytes.
        Ok(text) => unsafe { copy_text(context, layout, text, site) },
        Err(message) => {
            // SAFETY: The active context records this panic at the builtin call site.
            unsafe { super::start::panic_at(context, site, message) };
            ptr::null_mut()
        }
    }
}

/// # Safety
/// `context` is active and `text` names a live UTF-8 text object. `layout` is its text layout.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_repeat))]
pub unsafe extern "C" fn wizzy_text_repeat(
    context: *mut Context,
    layout: LayoutId,
    text: *const Text,
    count: i64,
    site: super::abi::SiteId,
) -> *mut Text {
    if count < 0 {
        // SAFETY: The active context records this panic at the builtin call site.
        unsafe {
            super::start::panic_at(context, site, format!("repeat count {count} is negative"))
        };
        return ptr::null_mut();
    }
    // SAFETY: The caller keeps the text live for the entire copy.
    let bytes = unsafe { text_bytes(text) };
    if bytes.is_empty() || count == 0 {
        // SAFETY: The empty result still receives its own counted object.
        return unsafe { copy_text(context, layout, "", site) };
    }
    let Some(len) = usize::try_from(count)
        .ok()
        .and_then(|count| bytes.len().checked_mul(count))
        .and_then(|len| len.checked_add(size_of::<Text>()))
    else {
        // SAFETY: The active context records this panic at the builtin call site.
        unsafe { super::start::panic_at(context, site, "repeat result is too large".into()) };
        return ptr::null_mut();
    };
    let Ok(total) = u64::try_from(len) else {
        // SAFETY: The active context records this panic at the builtin call site.
        unsafe { super::start::panic_at(context, site, "repeat result is too large".into()) };
        return ptr::null_mut();
    };
    // SAFETY: The requested size includes the header and all repeated bytes.
    let result = unsafe { wizzy_alloc(context, layout, total).cast::<Text>() };
    let Some(result) = NonNull::new(result) else {
        // SAFETY: The allocation refusal needs the builtin's call-site frame.
        unsafe { super::start::wizzy_trace(context, site) };
        return ptr::null_mut();
    };
    // SAFETY: The fresh allocation has enough room for every repeated copy.
    unsafe {
        (*result.as_ptr()).len = (len - size_of::<Text>()) as u64;
        let mut dst = result.as_ptr().add(1).cast::<u8>();
        for _ in 0..count {
            ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            dst = dst.add(bytes.len());
        }
    }
    result.as_ptr()
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parts {
    Chars,
    Lines,
    Split,
}

enum Pieces<'text> {
    Chars(&'text str, std::str::CharIndices<'text>),
    Lines(std::str::Lines<'text>),
    Split(std::str::Split<'text, &'text str>),
}

impl<'text> Iterator for Pieces<'text> {
    type Item = &'text str;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Chars(text, chars) => {
                let source = *text;
                chars
                    .next()
                    .map(|(offset, character)| &source[offset..offset + character.len_utf8()])
            }
            Self::Lines(lines) => lines.next(),
            Self::Split(parts) => parts.next(),
        }
    }
}

fn pieces<'text>(text: &'text str, separator: &'text str, mode: Parts) -> Pieces<'text> {
    match mode {
        Parts::Chars => Pieces::Chars(text, text.char_indices()),
        Parts::Lines => Pieces::Lines(text.lines()),
        Parts::Split => Pieces::Split(text.split(separator)),
    }
}

unsafe fn failed_parts(context: *mut Context, buffer: *mut Buffer) {
    // SAFETY: Only initialized children below `len` belong to this unpublished buffer.
    unsafe {
        (*buffer).header.count.set(0);
        super::start::wizzy_free(context, buffer.cast());
    }
}

unsafe fn text_refusal(context: *mut Context, site: SiteId) {
    // SAFETY: The active task records the allocation refusal and its call-site frame.
    unsafe {
        exhausted(context);
        super::start::wizzy_trace(context, site);
    }
}

/// # Safety
/// The active task lends a live UTF-8 `text` and a live `separator` for Split.
/// The layouts describe a List<String> buffer and a String object.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_parts))]
pub unsafe extern "C" fn wizzy_text_parts(
    context: *mut Context,
    buffer_layout: LayoutId,
    text_layout: LayoutId,
    text: *const Text,
    separator: *const Text,
    mode: Parts,
    site: SiteId,
) -> *mut Buffer {
    // SAFETY: The caller keeps both source objects live for the operation.
    let text = unsafe { text_str(text) };
    let separator = if mode == Parts::Split {
        // SAFETY: Split supplies a live separator object.
        unsafe { text_str(separator) }
    } else {
        ""
    };
    if mode == Parts::Split && separator.is_empty() {
        // SAFETY: The active task records the language panic at this site.
        unsafe {
            super::start::panic_at(context, site, "split separator must not be empty".into())
        };
        return ptr::null_mut();
    }
    let count = pieces(text, separator, mode).count();
    let Some(bytes) = count
        .checked_mul(size_of::<*mut Text>())
        .and_then(|size| size.checked_add(size_of::<Buffer>()))
        .filter(|&size| isize::try_from(size).is_ok())
        .and_then(|size| u64::try_from(size).ok())
    else {
        // SAFETY: The size cannot be represented by a live native buffer.
        unsafe { text_refusal(context, site) };
        return ptr::null_mut();
    };
    // SAFETY: The allocation covers the buffer prefix and every pointer element.
    let buffer = unsafe { wizzy_alloc(context, buffer_layout, bytes).cast::<Buffer>() };
    let Some(buffer) = NonNull::new(buffer) else {
        // SAFETY: Allocation refusal has a pending memory failure.
        unsafe { super::start::wizzy_trace(context, site) };
        return ptr::null_mut();
    };
    // SAFETY: The fresh buffer owns no initialized elements yet.
    unsafe {
        (*buffer.as_ptr()).len = 0;
        (*buffer.as_ptr()).capacity = count as u64;
    }
    for part in pieces(text, separator, mode) {
        // SAFETY: The part borrows the live source text until the copy completes.
        let child = unsafe { copy_text(context, text_layout, part, site) };
        if child.is_null() {
            // SAFETY: The initialized prefix owns each child exactly once.
            unsafe { failed_parts(context, buffer.as_ptr()) };
            return ptr::null_mut();
        }
        // SAFETY: The next pointer slot lies within the allocated capacity.
        unsafe {
            let len = (*buffer.as_ptr()).len as usize;
            buffer
                .as_ptr()
                .add(1)
                .cast::<*mut Text>()
                .add(len)
                .write(child);
            (*buffer.as_ptr()).len += 1;
        }
    }
    buffer.as_ptr()
}

/// # Safety
/// The active task lends a live List<String> window and a live separator text.
/// `layout` describes the String result.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_join))]
pub unsafe extern "C" fn wizzy_text_join(
    context: *mut Context,
    layout: LayoutId,
    list: *const Sequence,
    separator: *const Text,
    site: SiteId,
) -> *mut Text {
    // SAFETY: The caller keeps the window, buffer and separator live for the operation.
    let (list, separator) = unsafe { (&*list, text_bytes(separator)) };
    // SAFETY: The live List<String> buffer stores one text pointer per element.
    let elements = unsafe {
        let count = (*list.buffer).len;
        assert!(list.start <= count && list.len <= count - list.start);
        let first = list
            .buffer
            .add(1)
            .cast::<*const Text>()
            .add(list.start as usize);
        slice::from_raw_parts(first, list.len as usize)
    };
    let mut content = separator
        .len()
        .checked_mul(elements.len().saturating_sub(1));
    for &element in elements {
        // SAFETY: Each pointer belongs to the lent, initialized window.
        let part = unsafe { text_bytes(element) };
        content = content.and_then(|length| length.checked_add(part.len()));
    }
    let Some(total) = content
        .and_then(|length| length.checked_add(size_of::<Text>()))
        .filter(|&size| isize::try_from(size).is_ok())
        .and_then(|size| u64::try_from(size).ok())
    else {
        // SAFETY: The requested text is too large for a native object.
        unsafe { text_refusal(context, site) };
        return ptr::null_mut();
    };
    // SAFETY: The allocation includes the prefix and all concatenated UTF-8 bytes.
    let result = unsafe { wizzy_alloc(context, layout, total).cast::<Text>() };
    let Some(result) = NonNull::new(result) else {
        // SAFETY: Allocation refusal has a pending memory failure.
        unsafe { super::start::wizzy_trace(context, site) };
        return ptr::null_mut();
    };
    // SAFETY: The result is fresh, and the measured lengths fit its allocated extent.
    unsafe {
        (*result.as_ptr()).len = total - size_of::<Text>() as u64;
        let mut target = result.as_ptr().add(1).cast::<u8>();
        for (index, &element) in elements.iter().enumerate() {
            if index > 0 {
                ptr::copy_nonoverlapping(separator.as_ptr(), target, separator.len());
                target = target.add(separator.len());
            }
            let part = text_bytes(element);
            ptr::copy_nonoverlapping(part.as_ptr(), target, part.len());
            target = target.add(part.len());
        }
    }
    result.as_ptr()
}

#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum Transform {
    Upper,
    Lower,
    Trim,
}

/// # Safety
/// The caller lends a live text object with the indicated layout on the active task.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_text_transform))]
pub unsafe extern "C" fn wizzy_text_transform(
    context: *mut Context,
    layout: LayoutId,
    text: *const Text,
    transform: Transform,
    site: super::abi::SiteId,
) -> *mut Text {
    // SAFETY: The source remains live while the operation borrows its UTF-8.
    unsafe {
        let text = text_str(text);
        let changed = match transform {
            Transform::Upper => Cow::Owned(text.to_uppercase()),
            Transform::Lower => Cow::Owned(text.to_lowercase()),
            Transform::Trim => Cow::Borrowed(text.trim()),
        };
        copy_text(context, layout, &changed, site)
    }
}

/// # Safety
/// `text` names a live UTF-8 text object.
pub(super) unsafe fn text_str<'text>(text: *const Text) -> &'text str {
    // SAFETY: Text objects contain initialized UTF-8 bytes.
    unsafe { std::str::from_utf8_unchecked(text_bytes(text)) }
}

unsafe fn copy_text(
    context: *mut Context,
    layout: LayoutId,
    text: &str,
    site: SiteId,
) -> *mut Text {
    // SAFETY: The active task and text layout come from the builtin call.
    let result = unsafe { owned_text(context, layout, text) };
    if result.is_null() {
        // SAFETY: The pending allocation failure belongs to this builtin.
        unsafe { super::start::wizzy_trace(context, site) };
    }
    result
}

/// # Safety
/// The task is active and the layout is String.
pub(super) unsafe fn owned_text(context: *mut Context, layout: LayoutId, text: &str) -> *mut Text {
    let Some(total) = size_of::<Text>()
        .checked_add(text.len())
        .filter(|&size| isize::try_from(size).is_ok())
    else {
        // SAFETY: The active task records the exhausted allocation.
        return unsafe { exhausted(context).cast() };
    };
    // SAFETY: The allocation includes the header and all copied UTF-8 bytes.
    let result = unsafe { wizzy_alloc(context, layout, total as u64).cast::<Text>() };
    if !result.is_null() {
        // SAFETY: The new object is disjoint from the borrowed source.
        unsafe {
            (*result).len = text.len() as u64;
            ptr::copy_nonoverlapping(text.as_ptr(), result.add(1).cast(), text.len());
        }
    }
    result
}

#[repr(u32)]
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Text,
    Sequence,
    Block,
    Unit,
    Bool,
    Integer,
    Float,
    Raw32,
    Raw64,
}

#[repr(C)]
#[derive(Debug)]
pub struct Part {
    pub kind: Kind,
    pub integer: u32,
    pub low: u64,
    pub high: u64,
    pub data: *const u8,
}

const ALIGN: [Option<Align>; 4] = [
    None,
    Some(Align::Left),
    Some(Align::Right),
    Some(Align::Center),
];
const FORMAT: [Option<FmtKind>; 6] = [
    None,
    Some(FmtKind::HexLower),
    Some(FmtKind::HexUpper),
    Some(FmtKind::Binary),
    Some(FmtKind::Scientific),
    Some(FmtKind::Percent),
];
const PLUS: u32 = 1 << 5;
const ZERO: u32 = 1 << 6;
const COMMA: u32 = 1 << 7;
const PRECISION: u32 = 1 << 8;

pub fn format_words(spec: FormatSpec) -> [u32; 3] {
    let align = ALIGN
        .iter()
        .position(|&v| v == spec.align)
        .expect("known alignment") as u32;
    let kind = FORMAT
        .iter()
        .position(|&v| v == spec.kind)
        .expect("known format") as u32;
    let flags = align
        | (kind << 2)
        | (u32::from(spec.plus) * PLUS)
        | (u32::from(spec.zero) * ZERO)
        | (u32::from(spec.comma) * COMMA)
        | (u32::from(spec.precision.is_some()) * PRECISION);
    [flags, spec.width.unwrap_or(0), spec.precision.unwrap_or(0)]
}

fn format_spec(flags: u32, width: u32, precision: u32) -> FormatSpec {
    FormatSpec {
        align: ALIGN[(flags & 3) as usize],
        kind: FORMAT[((flags >> 2) & 7) as usize],
        plus: flags & PLUS != 0,
        zero: flags & ZERO != 0,
        comma: flags & COMMA != 0,
        width: (width != 0).then_some(width),
        precision: (flags & PRECISION != 0).then_some(precision),
    }
}

unsafe fn display<'input>(
    table: Table<'_>,
    part: &'input Part,
    spec: &FormatSpec,
) -> Result<Cow<'input, str>, Refused> {
    let input = match part.kind {
        Kind::Text => {
            // SAFETY: The renderer borrows the live text for the duration of this call.
            let text = unsafe { text_str(part.data.cast()) };
            if spec.width.is_none() {
                return Ok(Cow::Borrowed(text));
            }
            FormatInput::Text(text.to_owned())
        }
        Kind::Sequence | Kind::Block => {
            let repr = if matches!(part.kind, Kind::Block) {
                Repr::Pointer
            } else {
                Repr::Sequence
            };
            // SAFETY: The part borrows a typed slot and the entire object graph stays live.
            let text = unsafe { super::display::render(table, repr, part.data)? };
            if spec.width.is_none() {
                return Ok(Cow::Owned(text));
            }
            FormatInput::Text(text)
        }
        Kind::Unit => FormatInput::Text("()".to_owned()),
        Kind::Bool => FormatInput::Text((part.low != 0).to_string()),
        Kind::Integer => {
            let bits = u128::from(part.low) | (u128::from(part.high) << 64);
            let value = FixedInt::wrap(IntKind::ALL[part.integer as usize], bits);
            FormatInput::Integer(value.exact())
        }
        Kind::Float => FormatInput::Float(f64::from_bits(part.low)),
        Kind::Raw32 | Kind::Raw64 => {
            let kind = if matches!(part.kind, Kind::Raw32) {
                FloatKind::F32
            } else {
                FloatKind::F64
            };
            FormatInput::Text(RawFloat::from_bits(kind, part.low).to_string())
        }
    };
    Ok(Cow::Owned(format_input(input, spec)))
}

/// # Safety
/// The calling frame borrows initialized parts. Each data pointer names live text or a
/// typed aggregate slot as specified by its kind. Format words and domains are verified.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_render))]
pub unsafe extern "C" fn wizzy_render(
    context: *mut Context,
    layout: LayoutId,
    parts: *const Part,
    count: u32,
    flags: u32,
    width: u32,
    precision: u32,
) -> *mut Text {
    let spec = format_spec(flags, width, precision);
    // SAFETY: The compiler reserves an aligned stack slot even for zero parts.
    let parts = unsafe { slice::from_raw_parts(parts, count as usize) };
    // SAFETY: The task and all borrowed arguments stay live until the result is copied.
    let rendered = unsafe {
        super::start::inspect(context, None, |table| {
            let mut fragments = Vec::new();
            fragments
                .try_reserve_exact(parts.len())
                .map_err(|_| Refused::Exhausted)?;
            let mut bytes = size_of::<Text>();
            for part in parts {
                let text = display(table, part, &spec)?;
                bytes = bytes.checked_add(text.len()).ok_or(Refused::Exhausted)?;
                fragments.push(text);
            }
            Ok((fragments, bytes))
        })
    };
    let Some((fragments, bytes)) = rendered else {
        return ptr::null_mut();
    };
    // SAFETY: The allocation includes the text header followed by exactly the rendered bytes.
    let result = unsafe { wizzy_alloc(context, layout, bytes as u64).cast::<Text>() };
    let Some(result) = NonNull::new(result) else {
        return ptr::null_mut();
    };
    // SAFETY: All inputs are separate from the fresh block and their sum determined its extent.
    unsafe {
        (*result.as_ptr()).len = (bytes - size_of::<Text>()) as u64;
        let mut dst = result.as_ptr().add(1).cast::<u8>();
        for text in fragments {
            ptr::copy_nonoverlapping(text.as_ptr(), dst, text.len());
            dst = dst.add(text.len());
        }
    }
    result.as_ptr()
}

/// # Safety
/// `text` names a live text object whose initialized byte extent is its length.
pub(super) unsafe fn text_bytes<'text>(text: *const Text) -> &'text [u8] {
    // SAFETY: The caller keeps the object live and its byte extent initialized.
    unsafe { slice::from_raw_parts(text.add(1).cast::<u8>(), (*text).len as usize) }
}
