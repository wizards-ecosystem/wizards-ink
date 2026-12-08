use crate::ast::MAX_FORMAT_COUNT;
use crate::compiler_control::CompilerError;
use crate::db::phase::{PhaseMeter, scan};
use wizir::expr::{Align, FmtKind, FormatSpec};

struct Cursor<'text, 'meter, 'db> {
    text: &'text str,
    offset: usize,
    meter: &'meter PhaseMeter<'db>,
}

impl<'text, 'meter, 'db> Cursor<'text, 'meter, 'db> {
    fn new(text: &'text str, meter: &'meter PhaseMeter<'db>) -> Self {
        Self {
            text,
            offset: 0,
            meter,
        }
    }

    fn peek(&self) -> Result<Option<char>, CompilerError> {
        scan::character(self.meter, self.text, self.offset)
    }

    fn next(&mut self) -> Result<Option<char>, CompilerError> {
        let value = self.peek()?;
        if let Some(character) = value {
            self.offset += character.len_utf8();
        }
        Ok(value)
    }
}

pub(super) fn digits(meter: &PhaseMeter<'_>, text: &str) -> Result<String, CompilerError> {
    let mut digits = String::new();
    let mut capacity = 0;
    let mut chars = Cursor::new(text, meter);
    while let Some(character) = chars.next()? {
        if character != '_' {
            append_char(meter, &mut digits, &mut capacity, character)?;
        }
    }
    Ok(digits)
}

pub(super) fn nonzero_mantissa(meter: &PhaseMeter<'_>, text: &str) -> Result<bool, CompilerError> {
    let mut chars = Cursor::new(text, meter);
    while let Some(character) = chars.next()? {
        if matches!(character, 'e' | 'E') {
            break;
        }
        if ('1'..='9').contains(&character) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn without_first_line_ending<'text>(
    meter: &PhaseMeter<'_>,
    text: &'text str,
) -> Result<&'text str, CompilerError> {
    if scan::starts_with(meter, text, "\r\n")? {
        Ok(&text[2..])
    } else if matches!(scan::character(meter, text, 0)?, Some('\r' | '\n')) {
        Ok(&text[1..])
    } else {
        Ok(text)
    }
}

pub(super) fn strip_multiline_indent(
    meter: &PhaseMeter<'_>,
    text: &str,
    indent: &str,
    at_line_start: &mut bool,
) -> Result<String, CompilerError> {
    let mut stripped = String::new();
    let mut capacity = 0;
    let mut offset = 0;
    while offset < text.len() {
        let rest = &text[offset..];
        if *at_line_start {
            let leading = scan::indentation(meter, rest)?;
            let after = &rest[leading..];
            if leading > 0 && matches!(scan::character(meter, after, 0)?, Some('\r' | '\n')) {
                offset += leading;
                continue;
            }
            if scan::starts_with(meter, rest, indent)? {
                offset += indent.len();
            }
            *at_line_start = false;
            if offset == text.len() {
                break;
            }
        }
        let rest = &text[offset..];
        if scan::starts_with(meter, rest, "\r\n")? {
            meter.append_text(&mut stripped, &mut capacity, "\n")?;
            offset += 2;
            *at_line_start = true;
        } else if matches!(scan::character(meter, rest, 0)?, Some('\r' | '\n')) {
            meter.append_text(&mut stripped, &mut capacity, "\n")?;
            offset += 1;
            *at_line_start = true;
        } else {
            let character = scan::character(meter, rest, 0)?.expect("text remains");
            append_char(meter, &mut stripped, &mut capacity, character)?;
            offset += character.len_utf8();
        }
    }
    Ok(stripped)
}

pub(super) fn unescape(meter: &PhaseMeter<'_>, text: &str) -> Result<String, CompilerError> {
    let mut unescaped = String::new();
    let mut capacity = 0;
    let mut chars = Cursor::new(text, meter);
    while let Some(character) = chars.next()? {
        let value = match character {
            '\\' => escaped_char(meter, &mut chars)?,
            '{' if chars.peek()? == Some('{') => {
                chars.next()?;
                Some('{')
            }
            '}' if chars.peek()? == Some('}') => {
                chars.next()?;
                Some('}')
            }
            other => Some(other),
        };
        if let Some(value) = value {
            append_char(meter, &mut unescaped, &mut capacity, value)?;
        }
    }
    Ok(unescaped)
}

pub(super) fn parse_format_spec(
    meter: &PhaseMeter<'_>,
    spec: &str,
) -> Result<Result<FormatSpec, String>, CompilerError> {
    meter.nodes(1)?;
    let mut format = FormatSpec::default();
    let mut chars = Cursor::new(spec, meter);
    format.align = match chars.peek()? {
        Some('<') => Some(Align::Left),
        Some('>') => Some(Align::Right),
        Some('^') => Some(Align::Center),
        _ => None,
    };
    if format.align.is_some() {
        chars.next()?;
    }
    if chars.peek()? == Some('+') {
        format.plus = true;
        chars.next()?;
    }
    if chars.peek()? == Some('0') {
        format.zero = true;
        chars.next()?;
    }
    let width = count(&mut chars)?;
    if !width.is_empty() {
        let parsed = bounded_count(
            meter,
            &width,
            format_args!("width is too large"),
            format_args!("width exceeds the maximum of {MAX_FORMAT_COUNT}"),
        )?;
        format.width = match parsed {
            Ok(value) => Some(value),
            Err(message) => return Ok(Err(message)),
        };
    } else if format.zero {
        return bad_format(
            meter,
            format_args!("`0` must be followed by a width, e.g. `{{n:08}}`"),
        );
    }
    if chars.peek()? == Some(',') {
        format.comma = true;
        chars.next()?;
    }
    if chars.peek()? == Some('.') {
        chars.next()?;
        let precision = count(&mut chars)?;
        if precision.is_empty() {
            return bad_format(
                meter,
                format_args!("`.` must be followed by a precision, e.g. `{{price:.2}}`"),
            );
        }
        let parsed = bounded_count(
            meter,
            &precision,
            format_args!("precision is too large"),
            format_args!("precision exceeds the maximum of {MAX_FORMAT_COUNT}"),
        )?;
        format.precision = match parsed {
            Ok(value) => Some(value),
            Err(message) => return Ok(Err(message)),
        };
    }
    format.kind = match chars.next()? {
        None => None,
        Some('x') => Some(FmtKind::HexLower),
        Some('X') => Some(FmtKind::HexUpper),
        Some('b') => Some(FmtKind::Binary),
        Some('e') => Some(FmtKind::Scientific),
        Some('%') => Some(FmtKind::Percent),
        Some(other) => {
            meter.work(1)?;
            return bad_format(
                meter,
                format_args!(
                    "`{other}` is not part of a format spec: the grammar is [align][sign][0][width][,][.prec][type]"
                ),
            );
        }
    };
    if let Some(rest) = chars.next()? {
        meter.work(1)?;
        return bad_format(
            meter,
            format_args!("unexpected `{rest}` after the format type letter"),
        );
    }
    Ok(Ok(format))
}

fn append_char(
    meter: &PhaseMeter<'_>,
    text: &mut String,
    capacity: &mut u64,
    character: char,
) -> Result<(), CompilerError> {
    meter.work(1)?;
    meter.append_text(text, capacity, character.encode_utf8(&mut [0; 4]))
}

fn escaped_char(
    meter: &PhaseMeter<'_>,
    chars: &mut Cursor<'_, '_, '_>,
) -> Result<Option<char>, CompilerError> {
    Ok(match chars.next()? {
        Some('n') => Some('\n'),
        Some('t') => Some('\t'),
        Some('r') => Some('\r'),
        Some('0') => Some('\0'),
        Some('u') => return unicode_escape(meter, chars),
        other => other,
    })
}

fn count(chars: &mut Cursor<'_, '_, '_>) -> Result<String, CompilerError> {
    let mut digits = String::new();
    let mut capacity = 0;
    while chars.peek()?.is_some_and(|digit| digit.is_ascii_digit()) {
        let digit = chars.next()?.expect("a format count digit");
        append_char(chars.meter, &mut digits, &mut capacity, digit)?;
    }
    Ok(digits)
}

fn bounded_count(
    meter: &PhaseMeter<'_>,
    digits: &str,
    too_large: std::fmt::Arguments<'_>,
    past_maximum: std::fmt::Arguments<'_>,
) -> Result<Result<u32, String>, CompilerError> {
    meter.work(digits.len() as u64)?;
    meter.work(1)?;
    let Ok(value) = digits.parse::<u32>() else {
        return bad_format(meter, too_large);
    };
    if value > MAX_FORMAT_COUNT {
        meter.work(1)?;
        return bad_format(meter, past_maximum);
    }
    Ok(Ok(value))
}

fn bad_format<T>(
    meter: &PhaseMeter<'_>,
    message: std::fmt::Arguments<'_>,
) -> Result<Result<T, String>, CompilerError> {
    Ok(Err(meter.format_text(message)?))
}

fn unicode_escape(
    meter: &PhaseMeter<'_>,
    chars: &mut Cursor<'_, '_, '_>,
) -> Result<Option<char>, CompilerError> {
    if chars.peek()? != Some('{') {
        return Ok(None);
    }
    chars.next()?;
    let mut hex = String::new();
    let mut hex_capacity = 0;
    while let Some(digit) = chars.peek()? {
        if digit == '}' {
            chars.next()?;
            break;
        }
        append_char(meter, &mut hex, &mut hex_capacity, digit)?;
        chars.next()?;
    }
    meter.work(hex.len() as u64)?;
    meter.work(1)?;
    Ok(Some(
        u32::from_str_radix(&hex, 16)
            .ok()
            .and_then(char::from_u32)
            .unwrap_or(char::REPLACEMENT_CHARACTER),
    ))
}
