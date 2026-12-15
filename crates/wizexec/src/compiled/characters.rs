use std::ptr;

use wizir::builtin::Builtin as B;

use super::abi::{Context, Header, LayoutId, SiteId, Text};
use super::results::{Field, construct};
use super::start::{exhausted, panic_at, wizzy_alloc};
use super::text::{owned_text, text_str};
use crate::interp::builtins::{character_class, code_point};
use crate::interp::value::checked_float;

const CLASSES: [B; 6] = [
    B::StrIsAsciiDigit,
    B::StrIsAsciiAlpha,
    B::StrIsAsciiAlphanumeric,
    B::StrIsAsciiSpace,
    B::StrIsAlpha,
    B::StrIsSpace,
];

pub fn class(kind: B) -> Option<u32> {
    CLASSES
        .iter()
        .position(|&entry| entry == kind)
        .map(|index| index as u32)
}

#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum Parse {
    Int,
    Float,
    Single,
}

/// # Safety
/// The caller borrows initialized text and uses a predicate returned by `class`.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_class))]
pub unsafe extern "C" fn wizzy_class(source: *const Text, predicate: u32) -> u8 {
    // SAFETY: The caller keeps the source live throughout this operation.
    u8::from(character_class(CLASSES[predicate as usize], unsafe {
        text_str(source)
    }))
}

/// # Safety
/// The task lends live UTF-8 text. A negative return signals a pending failure at the site.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_code_point))]
pub unsafe extern "C" fn wizzy_code_point(
    context: *mut Context,
    source: *const Text,
    site: SiteId,
) -> i64 {
    // SAFETY: Both the site and the lent text belong to the current task.
    unsafe {
        match code_point(text_str(source)) {
            Ok(value) => value,
            Err(message) => {
                panic_at(context, site, message);
                -1
            }
        }
    }
}

/// # Safety
/// The active task supplies the layouts of `Option<String>` and its text.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_character))]
pub unsafe extern "C" fn wizzy_character(
    context: *mut Context,
    option: LayoutId,
    text: LayoutId,
    point: i64,
) -> *mut Header {
    let character = u32::try_from(point).ok().and_then(char::from_u32);
    // SAFETY: A valid scalar yields a single UTF-8 text owned by Some.
    unsafe {
        match character {
            Some(character) => {
                let value = owned_text(context, text, character.encode_utf8(&mut [0; 4]));
                construct(context, option, 0, Field::Owned(value.cast()))
            }
            None => construct(context, option, 1, Field::Empty),
        }
    }
}

/// # Safety
/// The task lends live UTF-8 and supplies the concrete result and parse-error layouts.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_parse))]
pub unsafe extern "C" fn wizzy_parse(
    context: *mut Context,
    result: LayoutId,
    error: LayoutId,
    source: *const Text,
    mode: Parse,
) -> *mut Header {
    // SAFETY: The source remains live through the parse and any error construction.
    let text = unsafe { text_str(source) };
    let value = match mode {
        Parse::Int => text.parse().ok().map(Field::Int),
        Parse::Float => text
            .parse()
            .ok()
            .and_then(|value| checked_float(value).ok())
            .map(Field::Float),
        Parse::Single => text.parse().ok().map(Field::Single),
    };
    // SAFETY: The error owns a separate count of the source. Each constructor consumes its field.
    unsafe {
        if let Some(value) = value {
            return construct(context, result, 0, value);
        }
        let count = &(*source).header.count;
        count.set(count.get() + 1);
        let child = construct(context, error, 0, Field::Owned(source.cast_mut().cast()));
        construct(context, result, 1, Field::Owned(child))
    }
}

/// # Safety
/// The active task lends three live strings, and the result layout is String.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_replace))]
pub unsafe extern "C" fn wizzy_replace(
    context: *mut Context,
    layout: LayoutId,
    source: *const Text,
    from: *const Text,
    to: *const Text,
) -> *mut Text {
    // SAFETY: All three inputs remain initialized until the last copy.
    let (text, from, to) = unsafe { (text_str(source), text_str(from), text_str(to)) };
    let matches = text.match_indices(from).count();
    let unchanged = text.len() - matches * from.len();
    let Some(total) = matches
        .checked_mul(to.len())
        .and_then(|bytes| bytes.checked_add(unchanged))
        .and_then(|bytes| bytes.checked_add(size_of::<Text>()))
        .filter(|&bytes| isize::try_from(bytes).is_ok())
    else {
        // SAFETY: Allocation failure belongs to the active task.
        return unsafe { exhausted(context).cast() };
    };
    // SAFETY: The fresh block is disjoint from the sources and sized for every match
    // and intervening span, including zero-width matches at character boundaries.
    unsafe {
        let output = wizzy_alloc(context, layout, total as u64).cast::<Text>();
        if output.is_null() {
            return output;
        }
        (*output).len = (total - size_of::<Text>()) as u64;
        let mut cursor = output.add(1).cast::<u8>();
        let mut copy = |part: &str| {
            ptr::copy_nonoverlapping(part.as_ptr(), cursor, part.len());
            cursor = cursor.add(part.len());
        };
        let mut previous = 0;
        for (at, matched) in text.match_indices(from) {
            copy(&text[previous..at]);
            copy(to);
            previous = at + matched.len();
        }
        copy(&text[previous..]);
        output
    }
}
