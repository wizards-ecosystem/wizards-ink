use crate::ast::{Align, FmtKind, FormatSpec, MAX_FORMAT_COUNT};
use crate::compiler_control::CompilerError;
use crate::db::phase::{PhaseMeter, scan};

struct Cursor<'text, 'meter, 'db> {
    text: &'text str,
    offset: usize,
    meter: &'meter PhaseMeter<'db>,
}

impl Cursor<'_, '_, '_> {
    fn peek(&self) -> Result<Option<char>, CompilerError> {
        scan::character(self.meter, self.text, self.offset)
    }

    fn next(&mut self) -> Result<Option<char>, CompilerError> {
        let value = self.peek()?;
        if let Some(c) = value {
            self.offset += c.len_utf8();
        }
        Ok(value)
    }
}

pub(super) fn digits(meter: &PhaseMeter<'_>, text: &str) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    let mut chars = Cursor {
        text,
        offset: 0,
        meter,
    };
    while let Some(c) = chars.next()? {
        if c != '_' {
            append_char(meter, &mut output, &mut capacity, c)?;
        }
    }
    Ok(output)
}

pub(super) fn nonzero_mantissa(meter: &PhaseMeter<'_>, text: &str) -> Result<bool, CompilerError> {
    let mut chars = Cursor {
        text,
        offset: 0,
        meter,
    };
    while let Some(c) = chars.next()? {
        if matches!(c, 'e' | 'E') {
            break;
        }
        if ('1'..='9').contains(&c) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn first_line_ending<'text>(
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
    let mut output = String::new();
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
            meter.append_text(&mut output, &mut capacity, "\n")?;
            offset += 2;
            *at_line_start = true;
        } else if matches!(scan::character(meter, rest, 0)?, Some('\r' | '\n')) {
            meter.append_text(&mut output, &mut capacity, "\n")?;
            offset += 1;
            *at_line_start = true;
        } else {
            let c = scan::character(meter, rest, 0)?.expect("text remains");
            append_char(meter, &mut output, &mut capacity, c)?;
            offset += c.len_utf8();
        }
    }
    Ok(output)
}

pub(super) fn unescape(meter: &PhaseMeter<'_>, text: &str) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    let mut chars = Cursor {
        text,
        offset: 0,
        meter,
    };
    while let Some(c) = chars.next()? {
        let value = match c {
            '\\' => match chars.next()? {
                Some('n') => Some('\n'),
                Some('t') => Some('\t'),
                Some('r') => Some('\r'),
                Some('0') => Some('\0'),
                Some('\\') => Some('\\'),
                Some('"') => Some('"'),
                Some('u') => {
                    if chars.peek()? == Some('{') {
                        chars.next()?;
                        let mut hex = String::new();
                        let mut hex_capacity = 0;
                        while let Some(d) = chars.peek()? {
                            if d == '}' {
                                chars.next()?;
                                break;
                            }
                            append_char(meter, &mut hex, &mut hex_capacity, d)?;
                            chars.next()?;
                        }
                        meter.work(hex.len() as u64)?;
                        meter.work(1)?;
                        Some(
                            u32::from_str_radix(&hex, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .unwrap_or(char::REPLACEMENT_CHARACTER),
                        )
                    } else {
                        None
                    }
                }
                Some(other) => Some(other),
                None => None,
            },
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
            append_char(meter, &mut output, &mut capacity, value)?;
        }
    }
    Ok(output)
}

pub(super) fn parse_format_spec(
    meter: &PhaseMeter<'_>,
    spec: &str,
) -> Result<Result<FormatSpec, String>, CompilerError> {
    meter.nodes(1)?;
    let mut output = FormatSpec::default();
    let mut chars = Cursor {
        text: spec,
        offset: 0,
        meter,
    };
    output.align = match chars.peek()? {
        Some('<') => Some(Align::Left),
        Some('>') => Some(Align::Right),
        Some('^') => Some(Align::Center),
        _ => None,
    };
    if output.align.is_some() {
        chars.next()?;
    }
    if chars.peek()? == Some('+') {
        output.plus = true;
        chars.next()?;
    }
    if chars.peek()? == Some('0') {
        output.zero = true;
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
        output.width = match parsed {
            Ok(value) => Some(value),
            Err(message) => return Ok(Err(message)),
        };
    } else if output.zero {
        return bad_format(
            meter,
            format_args!("`0` must be followed by a width, e.g. `{{n:08}}`"),
        );
    }
    if chars.peek()? == Some(',') {
        output.comma = true;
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
        output.precision = match parsed {
            Ok(value) => Some(value),
            Err(message) => return Ok(Err(message)),
        };
    }
    output.kind = match chars.next()? {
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
    Ok(Ok(output))
}

fn append_char(
    meter: &PhaseMeter<'_>,
    output: &mut String,
    capacity: &mut u64,
    c: char,
) -> Result<(), CompilerError> {
    meter.work(1)?;
    meter.append_text(output, capacity, c.encode_utf8(&mut [0; 4]))
}

fn count(chars: &mut Cursor<'_, '_, '_>) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    while chars.peek()?.is_some_and(|digit| digit.is_ascii_digit()) {
        let c = chars.next()?.expect("a format count digit");
        append_char(chars.meter, &mut output, &mut capacity, c)?;
    }
    Ok(output)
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
