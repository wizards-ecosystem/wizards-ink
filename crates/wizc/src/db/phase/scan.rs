use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;

pub(crate) fn nth(
    meter: &(impl Budget + ?Sized),
    text: &str,
    index: usize,
) -> Result<Option<char>, CompilerError> {
    let mut offset = 0;
    for position in 0..=index {
        let Some(character) = character(meter, text, offset)? else {
            return Ok(None);
        };
        if position == index {
            return Ok(Some(character));
        }
        offset += character.len_utf8();
    }
    unreachable!("the walk returns at its last position")
}

pub(crate) fn starts_with(
    meter: &(impl Budget + ?Sized),
    text: &str,
    prefix: &str,
) -> Result<bool, CompilerError> {
    meter.poll()?;
    if text.len() < prefix.len() {
        return Ok(false);
    }
    for index in 0..prefix.len() {
        meter.work(2)?;
        if text.as_bytes()[index] != prefix.as_bytes()[index] {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn indentation(
    meter: &(impl Budget + ?Sized),
    text: &str,
) -> Result<usize, CompilerError> {
    let mut offset = 0;
    while let Some(character) = character(meter, text, offset)? {
        if !matches!(character, ' ' | '\t') {
            break;
        }
        offset += character.len_utf8();
    }
    Ok(offset)
}

pub(crate) fn line_start(
    meter: &(impl Budget + ?Sized),
    source: &str,
    mut offset: usize,
) -> Result<usize, CompilerError> {
    while offset != 0 {
        meter.work(1)?;
        if matches!(source.as_bytes()[offset - 1], b'\n' | b'\r') {
            return Ok(offset);
        }
        offset -= 1;
    }
    Ok(0)
}

pub(crate) fn line_end(
    meter: &(impl Budget + ?Sized),
    source: &str,
    mut offset: usize,
) -> Result<usize, CompilerError> {
    while offset != source.len() {
        meter.work(1)?;
        if matches!(source.as_bytes()[offset], b'\n' | b'\r') {
            return Ok(offset);
        }
        offset += 1;
    }
    Ok(offset)
}

/// `text` from the first character on its line that is no space, or nothing when none is left.
pub(crate) fn next_on_line<'text>(
    meter: &(impl Budget + ?Sized),
    text: &'text str,
) -> Result<&'text str, CompilerError> {
    let mut start = 0;
    while let Some(character) = character(meter, text, start)? {
        if matches!(character, '\n' | '\r') {
            return Ok("");
        }
        if !character.is_whitespace() {
            break;
        }
        start += character.len_utf8();
    }
    Ok(&text[start..])
}

pub(crate) fn trim<'text>(
    meter: &(impl Budget + ?Sized),
    text: &'text str,
) -> Result<&'text str, CompilerError> {
    let mut start = 0;
    while let Some(character) = character(meter, text, start)? {
        if !character.is_whitespace() {
            break;
        }
        start += character.len_utf8();
    }
    trim_end(meter, &text[start..])
}

pub(crate) fn trim_end<'text>(
    meter: &(impl Budget + ?Sized),
    text: &'text str,
) -> Result<&'text str, CompilerError> {
    meter.poll()?;
    let mut end = text.len();
    while end > 0 {
        let mut offset = end;
        loop {
            offset -= 1;
            meter.work(1)?;
            if text.as_bytes()[offset] & 0xc0 != 0x80 {
                break;
            }
        }
        let character = text[offset..end]
            .chars()
            .next()
            .expect("complete UTF-8 scalar");
        if !character.is_whitespace() {
            break;
        }
        end = offset;
    }
    Ok(&text[..end])
}

pub(crate) fn character(
    meter: &(impl Budget + ?Sized),
    text: &str,
    offset: usize,
) -> Result<Option<char>, CompilerError> {
    if offset == text.len() {
        meter.poll()?;
        return Ok(None);
    }
    meter.work(1)?;
    let first = text.as_bytes()[offset];
    let width = if first < 0x80 {
        1
    } else {
        first.leading_ones() as usize
    };
    meter.work((width - 1) as u64)?;
    Ok(text[offset..offset + width].chars().next())
}
