use std::convert::Infallible;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, append_text};
use crate::syntax::token;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameClass {
    Snake,
    Binder,
    UpperCamel,
}

struct Rendering {
    text: String,
    capacity: u64,
    after_word: bool,
}

pub fn is_canonical(name: &str, class: NameClass) -> bool {
    let canonical: Result<_, Infallible> = canonical(name, class, &mut |_| Ok(()));
    canonical.unwrap_or_else(|never| match never {})
}

pub(super) fn is_canonical_in(
    budget: &dyn Budget,
    name: &str,
    class: NameClass,
) -> Result<bool, CompilerError> {
    budget.poll()?;
    let canonical = canonical(name, class, &mut |work| budget.work(work))?;
    budget.poll()?;
    Ok(canonical)
}

pub fn canonicalize(name: &str, class: NameClass) -> Option<String> {
    let rendered: Result<_, Infallible> = render(
        name,
        class,
        &mut |_| Ok(()),
        &mut |text, _, piece| {
            text.push_str(piece);
            Ok(())
        },
        &mut || Ok(String::new()),
        &mut |text| {
            drop(text);
            Ok(())
        },
    );
    rendered.unwrap_or_else(|never| match never {})
}

pub(super) fn canonicalize_in(
    budget: &dyn Budget,
    name: &str,
    class: NameClass,
) -> Result<Option<String>, CompilerError> {
    budget.poll()?;
    let rendered = render(
        name,
        class,
        &mut |work| budget.work(work),
        &mut |text, capacity, piece| append_text(budget, text, capacity, piece),
        &mut || {
            Ok(RetirementPermit::new(budget, 1)?
                .create(String::new)
                .into_inner())
        },
        &mut |text| {
            budget.poll()?;
            budget.work(1)?;
            budget.poll()?;
            drop(text);
            Ok(())
        },
    )?;
    budget.poll()?;
    Ok(rendered)
}

fn canonical<E>(
    name: &str,
    class: NameClass,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    work(1)?;
    let bytes = name.as_bytes();
    match class {
        NameClass::Snake => is_snake(bytes, work),
        NameClass::Binder => {
            work(1)?;
            is_snake(bytes.strip_prefix(b"_").unwrap_or(bytes), work)
        }
        NameClass::UpperCamel => is_upper_camel(bytes, work),
    }
}

fn render<E>(
    name: &str,
    class: NameClass,
    work: &mut impl FnMut(u64) -> Result<(), E>,
    append: &mut impl FnMut(&mut String, &mut u64, &str) -> Result<(), E>,
    make_text: &mut impl FnMut() -> Result<String, E>,
    discard_text: &mut impl FnMut(String) -> Result<(), E>,
) -> Result<Option<String>, E> {
    work(1)?;
    let leading_underscore = class == NameClass::Binder && {
        work(1)?;
        name.as_bytes().first() == Some(&b'_')
    };
    let body = if leading_underscore { &name[1..] } else { name };
    for &byte in body.as_bytes() {
        work(1)?;
        if !byte.is_ascii_alphanumeric() && byte != b'_' {
            return Ok(None);
        }
    }
    let mut rendering = Rendering {
        text: make_text()?,
        capacity: 0,
        after_word: false,
    };
    if leading_underscore {
        append(&mut rendering.text, &mut rendering.capacity, "_")?;
    }
    let mut piece_start = 0;
    for end in 0..=body.len() {
        work(1)?;
        if end != body.len() && body.as_bytes()[end] != b'_' {
            continue;
        }
        let piece = &body[piece_start..end];
        piece_start = end + 1;
        if piece.is_empty() {
            continue;
        }
        // Joining `pio2_1` into `pio21` would make another name, so snake_case offers none.
        if !all_digits(piece, work)? {
            render_words(piece, class, &mut rendering, work, append)?;
        } else if rendering.after_word && class == NameClass::UpperCamel {
            append(&mut rendering.text, &mut rendering.capacity, piece)?;
        } else {
            return refuse(rendering.text, work, discard_text);
        }
    }
    let Rendering {
        text, after_word, ..
    } = rendering;
    if !after_word || !canonical(&text, class, work)? {
        return refuse(text, work, discard_text);
    }
    work(text.len() as u64 + 1)?;
    if token::keyword(&text).is_some() {
        return refuse(text, work, discard_text);
    }
    Ok(Some(text))
}

fn is_snake<E>(bytes: &[u8], work: &mut impl FnMut(u64) -> Result<(), E>) -> Result<bool, E> {
    let mut start = true;
    for &byte in bytes {
        work(1)?;
        if start {
            if !byte.is_ascii_lowercase() {
                return Ok(false);
            }
            start = false;
        } else if byte == b'_' {
            start = true;
        } else if !byte.is_ascii_lowercase() && !byte.is_ascii_digit() {
            return Ok(false);
        }
    }
    Ok(!start)
}

fn is_upper_camel<E>(bytes: &[u8], work: &mut impl FnMut(u64) -> Result<(), E>) -> Result<bool, E> {
    work(1)?;
    if !bytes.first().is_some_and(u8::is_ascii_uppercase) {
        return Ok(false);
    }
    let mut previous_upper = true;
    for &byte in &bytes[1..] {
        work(1)?;
        if !byte.is_ascii_alphanumeric() || byte.is_ascii_uppercase() && previous_upper {
            return Ok(false);
        }
        previous_upper = byte.is_ascii_uppercase();
    }
    Ok(true)
}

fn all_digits<E>(piece: &str, work: &mut impl FnMut(u64) -> Result<(), E>) -> Result<bool, E> {
    for byte in piece.bytes() {
        work(1)?;
        if !byte.is_ascii_digit() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn render_words<E>(
    piece: &str,
    class: NameClass,
    rendering: &mut Rendering,
    work: &mut impl FnMut(u64) -> Result<(), E>,
    append: &mut impl FnMut(&mut String, &mut u64, &str) -> Result<(), E>,
) -> Result<(), E> {
    let bytes = piece.as_bytes();
    let mut start = 0;
    for index in 1..bytes.len() {
        work(2)?;
        let previous = bytes[index - 1];
        let current = bytes[index];
        work(1)?;
        let next_lower = bytes.get(index + 1).is_some_and(u8::is_ascii_lowercase);
        let lower_to_upper = previous.is_ascii_lowercase() && current.is_ascii_uppercase();
        let acronym_to_word = previous.is_ascii_uppercase()
            && current.is_ascii_uppercase()
            && next_lower
            && index - start > 1;
        if lower_to_upper || acronym_to_word {
            render_word(&piece[start..index], class, rendering, work, append)?;
            start = index;
        }
    }
    render_word(&piece[start..], class, rendering, work, append)
}

fn refuse<E>(
    text: String,
    work: &mut impl FnMut(u64) -> Result<(), E>,
    discard_text: &mut impl FnMut(String) -> Result<(), E>,
) -> Result<Option<String>, E> {
    work(1)?;
    discard_text(text)?;
    Ok(None)
}

fn render_word<E>(
    word: &str,
    class: NameClass,
    rendering: &mut Rendering,
    work: &mut impl FnMut(u64) -> Result<(), E>,
    append: &mut impl FnMut(&mut String, &mut u64, &str) -> Result<(), E>,
) -> Result<(), E> {
    if rendering.after_word && class != NameClass::UpperCamel {
        append(&mut rendering.text, &mut rendering.capacity, "_")?;
    }
    for (index, &byte) in word.as_bytes().iter().enumerate() {
        work(1)?;
        let letter = if index == 0 && class == NameClass::UpperCamel {
            byte.to_ascii_uppercase()
        } else {
            byte.to_ascii_lowercase()
        };
        let bytes = [letter];
        append(
            &mut rendering.text,
            &mut rendering.capacity,
            std::str::from_utf8(&bytes).expect("an ASCII name byte"),
        )?;
    }
    rendering.after_word = true;
    Ok(())
}
