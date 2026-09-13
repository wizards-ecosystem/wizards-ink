use std::convert::Infallible;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, append_text};
use crate::syntax::token;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameClass {
    Snake,
    Binder,
    UpperCamel,
}

pub fn is_canonical(name: &str, class: NameClass) -> bool {
    let result: Result<_, Infallible> = canonical(name, class, &mut |_| Ok(()));
    result.unwrap_or_else(|never| match never {})
}

pub(crate) fn is_canonical_in(
    budget: &dyn Budget,
    name: &str,
    class: NameClass,
) -> Result<bool, CompilerError> {
    budget.poll()?;
    let result = canonical(name, class, &mut |work| budget.work(work))?;
    budget.poll()?;
    Ok(result)
}

pub fn canonicalize(name: &str, class: NameClass) -> Option<String> {
    let result: Result<_, Infallible> = render(
        name,
        class,
        &mut |_| Ok(()),
        &mut |output, _, text| {
            output.push_str(text);
            Ok(())
        },
        &mut || Ok(String::new()),
        &mut |output| {
            drop(output);
            Ok(())
        },
    );
    result.unwrap_or_else(|never| match never {})
}

pub(crate) fn canonicalize_in(
    budget: &dyn Budget,
    name: &str,
    class: NameClass,
) -> Result<Option<String>, CompilerError> {
    budget.poll()?;
    let result = render(
        name,
        class,
        &mut |work| budget.work(work),
        &mut |output, capacity, text| append_text(budget, output, capacity, text),
        &mut || {
            Ok(RetirementPermit::new(budget, 1)?
                .create(String::new)
                .into_inner())
        },
        &mut |output| {
            budget.poll()?;
            budget.work(1)?;
            budget.poll()?;
            drop(output);
            Ok(())
        },
    )?;
    budget.poll()?;
    Ok(result)
}

fn canonical<E>(
    name: &str,
    class: NameClass,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    work(1)?;
    let mut bytes = name.as_bytes();
    match class {
        NameClass::Snake | NameClass::Binder => {
            if class == NameClass::Binder {
                work(1)?;
                if bytes.first() == Some(&b'_') {
                    bytes = &bytes[1..];
                }
            }
            let mut start = true;
            let mut index = 0;
            while index < bytes.len() {
                work(1)?;
                let byte = bytes[index];
                index += 1;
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
        NameClass::UpperCamel => {
            work(1)?;
            if !bytes.first().is_some_and(u8::is_ascii_uppercase) {
                return Ok(false);
            }
            let mut previous_upper = true;
            let mut index = 1;
            while index < bytes.len() {
                work(1)?;
                let byte = bytes[index];
                index += 1;
                if !byte.is_ascii_alphanumeric() || byte.is_ascii_uppercase() && previous_upper {
                    return Ok(false);
                }
                previous_upper = byte.is_ascii_uppercase();
            }
            Ok(true)
        }
    }
}

fn render<E>(
    name: &str,
    class: NameClass,
    work: &mut impl FnMut(u64) -> Result<(), E>,
    append: &mut impl FnMut(&mut String, &mut u64, &str) -> Result<(), E>,
    make_output: &mut impl FnMut() -> Result<String, E>,
    discard_output: &mut impl FnMut(String) -> Result<(), E>,
) -> Result<Option<String>, E> {
    work(1)?;
    let leading_underscore = class == NameClass::Binder && {
        work(1)?;
        name.as_bytes().first() == Some(&b'_')
    };
    let body = if leading_underscore { &name[1..] } else { name };
    for index in 0..body.len() {
        work(1)?;
        let byte = body.as_bytes()[index];
        if !byte.is_ascii_alphanumeric() && byte != b'_' {
            return Ok(None);
        }
    }
    let mut rendered = make_output()?;
    let mut capacity = 0;
    if leading_underscore {
        append(&mut rendered, &mut capacity, "_")?;
    }
    let mut has_word = false;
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
        let mut digits = true;
        for index in 0..piece.len() {
            work(1)?;
            if !piece.as_bytes()[index].is_ascii_digit() {
                digits = false;
                break;
            }
        }
        if digits {
            if !has_word {
                work(1)?;
                discard_output(rendered)?;
                return Ok(None);
            }
            append(&mut rendered, &mut capacity, piece)?;
            continue;
        }
        let mut start = 0;
        for index in 1..piece.len() {
            work(2)?;
            let previous = piece.as_bytes()[index - 1];
            let current = piece.as_bytes()[index];
            work(1)?;
            let next_lower = piece
                .as_bytes()
                .get(index + 1)
                .is_some_and(u8::is_ascii_lowercase);
            let lower_to_upper = previous.is_ascii_lowercase() && current.is_ascii_uppercase();
            let acronym_to_word = previous.is_ascii_uppercase()
                && current.is_ascii_uppercase()
                && next_lower
                && index - start > 1;
            if lower_to_upper || acronym_to_word {
                render_word(
                    &piece[start..index],
                    class,
                    has_word,
                    &mut rendered,
                    &mut capacity,
                    work,
                    append,
                )?;
                has_word = true;
                start = index;
            }
        }
        render_word(
            &piece[start..],
            class,
            has_word,
            &mut rendered,
            &mut capacity,
            work,
            append,
        )?;
        has_word = true;
    }
    if !has_word || !canonical(&rendered, class, work)? {
        work(1)?;
        discard_output(rendered)?;
        return Ok(None);
    }
    work(rendered.len() as u64 + 1)?;
    if token::keyword(&rendered).is_some() {
        work(1)?;
        discard_output(rendered)?;
        return Ok(None);
    }
    Ok(Some(rendered))
}

fn render_word<E>(
    word: &str,
    class: NameClass,
    has_word: bool,
    rendered: &mut String,
    capacity: &mut u64,
    work: &mut impl FnMut(u64) -> Result<(), E>,
    append: &mut impl FnMut(&mut String, &mut u64, &str) -> Result<(), E>,
) -> Result<(), E> {
    if has_word && class != NameClass::UpperCamel {
        append(rendered, capacity, "_")?;
    }
    for index in 0..word.len() {
        work(1)?;
        let byte = word.as_bytes()[index];
        let letter = if index == 0 && class == NameClass::UpperCamel {
            byte.to_ascii_uppercase()
        } else {
            byte.to_ascii_lowercase()
        };
        let bytes = [letter];
        append(
            rendered,
            capacity,
            std::str::from_utf8(&bytes).expect("an ASCII name byte"),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod metering_tests;

#[cfg(test)]
mod tests {
    use super::{NameClass, canonicalize, is_canonical};

    #[test]
    fn exact_name_classes() {
        for name in ["a", "sha256", "http2_server", "parse_url"] {
            assert!(is_canonical(name, NameClass::Snake), "{name}");
        }
        for name in ["_a", "_sha256", "http2_server"] {
            assert!(is_canonical(name, NameClass::Binder), "{name}");
        }
        for name in ["T", "E9", "Uuid", "HttpClient", "Http2Client"] {
            assert!(is_canonical(name, NameClass::UpperCamel), "{name}");
        }
        for name in ["_name", "foo_2", "parseURL", "foo__bar"] {
            assert!(!is_canonical(name, NameClass::Snake), "{name}");
        }
        for name in ["_", "__name", "_Name", "Name"] {
            assert!(!is_canonical(name, NameClass::Binder), "{name}");
        }
        for name in ["HTTPClient", "UUID", "Foo_Bar", "foo", "AB"] {
            assert!(!is_canonical(name, NameClass::UpperCamel), "{name}");
        }
    }

    #[test]
    fn one_canonicalizer_renders_both_classes() {
        for (written, upper, snake) in [
            ("HTTPClient", "HttpClient", "http_client"),
            ("parseURL", "ParseUrl", "parse_url"),
            ("UUID", "Uuid", "uuid"),
            ("XMLReader", "XmlReader", "xml_reader"),
            ("IPv6", "Ipv6", "ipv6"),
            ("foo_2", "Foo2", "foo2"),
        ] {
            assert_eq!(
                canonicalize(written, NameClass::UpperCamel).as_deref(),
                Some(upper)
            );
            assert_eq!(
                canonicalize(written, NameClass::Snake).as_deref(),
                Some(snake)
            );
        }
        assert_eq!(
            canonicalize("_Name", NameClass::Binder).as_deref(),
            Some("_name")
        );
    }

    #[test]
    fn canonicalizer_refuses_empty_and_reserved_results() {
        assert_eq!(canonicalize("___", NameClass::Snake), None);
        assert_eq!(canonicalize("For", NameClass::Snake), None);
        assert_eq!(
            canonicalize("foo", NameClass::UpperCamel).as_deref(),
            Some("Foo")
        );
    }
}
