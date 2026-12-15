use std::borrow::Cow;
use std::cmp::Ordering;
use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::slice;

use wizir::expr::{Align, FmtKind, FormatSpec};
use wizir::numeric::{FixedInt, FloatKind, IntKind, RawFloat};

use super::abi::{Context, LayoutId, Text};
use super::start::{exhausted, wizzy_alloc};
use crate::interp::value::{FormatInput, format_input};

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

#[repr(u32)]
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Text,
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
    pub text: *const Text,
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

unsafe fn display<'input>(part: &'input Part, spec: &FormatSpec) -> Cow<'input, str> {
    let input = match part.kind {
        Kind::Text => {
            // SAFETY: The renderer borrows the live text for the duration of this call.
            let text = unsafe { std::str::from_utf8_unchecked(text_bytes(part.text)) };
            if spec.width.is_none() {
                return Cow::Borrowed(text);
            }
            FormatInput::Text(text.to_owned())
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
    Cow::Owned(format_input(input, spec))
}

/// # Safety
/// The active task borrows a contiguous array of initialized parts. Only the text
/// kind names a live string. Format words and integer indices come from the compiler.
#[unsafe(no_mangle)]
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
    let mut fragments = Vec::new();
    if fragments.try_reserve_exact(parts.len()).is_err() {
        // SAFETY: The caller supplies the active context.
        return unsafe { exhausted(context).cast() };
    }
    let mut bytes = size_of::<Text>();
    for part in parts {
        // SAFETY: All borrowed strings stay live until concatenation finishes.
        let text = unsafe { display(part, &spec) };
        let Some(next) = bytes.checked_add(text.len()) else {
            // SAFETY: The caller supplies the active context.
            return unsafe { exhausted(context).cast() };
        };
        bytes = next;
        fragments.push(text);
    }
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
unsafe fn text_bytes<'text>(text: *const Text) -> &'text [u8] {
    // SAFETY: The caller keeps the object live and its byte extent initialized.
    unsafe { slice::from_raw_parts(text.add(1).cast::<u8>(), (*text).len as usize) }
}
