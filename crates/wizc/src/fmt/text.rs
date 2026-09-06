use super::*;

pub(super) fn normalize_line_endings(meter: &dyn Budget, text: &str) -> FResult<String> {
    let mut output = String::new();
    let mut capacity = 0;
    let mut offset = 0;
    while let Some(c) = scan::character(meter, text, offset)? {
        let start = offset;
        offset += c.len_utf8();
        if c == '\r' {
            if scan::starts_with(meter, &text[offset..], "\n")? {
                offset += 1;
            }
            append_text(meter, &mut output, &mut capacity, "\n")?;
        } else {
            append_text(meter, &mut output, &mut capacity, &text[start..offset])?;
        }
    }
    Ok(output)
}

pub(super) fn flatten(meter: &dyn Budget, rendered: &str) -> FResult<String> {
    let mut output = String::new();
    let mut capacity = 0;
    let mut offset = 0;
    while let Some(c) = scan::character(meter, rendered, offset)? {
        let start = offset;
        offset += c.len_utf8();
        if c == '\n' {
            while scan::starts_with(meter, &rendered[offset..], " ")? {
                offset += 1;
            }
            append_text(meter, &mut output, &mut capacity, " ")?;
        } else {
            append_text(meter, &mut output, &mut capacity, &rendered[start..offset])?;
        }
    }
    Ok(output)
}

pub(super) fn sort_paths(meter: &dyn Budget, paths: &mut Buffer<String>) -> FResult<()> {
    let mut bytes = 0u64;
    for path in paths.iter() {
        meter.work(1)?;
        bytes = bytes
            .checked_add(path.len() as u64)
            .ok_or_else(|| meter.overflow_error())?;
    }
    meter.sort(paths.len() as u64, bytes)?;
    paths.sort_unstable();
    let mut write = 0;
    for read in 0..paths.len() {
        meter.work(1)?;
        if write == 0 || !text_eq(meter, &paths[write - 1], &paths[read])? {
            paths.swap(write, read);
            write += 1;
        }
    }
    meter.work((paths.len() - write) as u64)?;
    paths.truncate(write);
    meter.poll()
}
