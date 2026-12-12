//! Long-form explanations, one per diagnostic code: why the language is like that.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{push_admitting_shell, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest};

const SOURCE: &str = include_str!("standard/explanations.md");

type Explanation = (&'static str, &'static str);

fn explanations() -> &'static [Explanation] {
    static ROWS: OnceLock<Vec<Explanation>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let sections = SOURCE
            .strip_prefix("# ")
            .and_then(|source| source.strip_suffix('\n'))
            .expect("an explanation catalogue begins with a heading and ends with a newline");
        let mut seen = HashSet::new();
        sections
            .split("\n\n# ")
            .map(|entry| {
                let (code, text) = entry
                    .split_once("\n\n")
                    .expect("each explanation has a heading and a body");
                assert!(
                    code.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                        && code.split('-').all(|part| {
                            !part.is_empty()
                                && part
                                    .bytes()
                                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                        }),
                    "invalid explanation code: {code:?}"
                );
                assert!(!text.trim().is_empty(), "empty explanation for {code}");
                assert!(seen.insert(code), "duplicate explanation for {code}");
                (code, text)
            })
            .collect()
    })
}

pub fn explain(code: &str) -> Option<&'static str> {
    explanations()
        .iter()
        .find(|(name, _)| *name == code)
        .map(|(_, text)| *text)
}

pub fn explain_with_request(
    request: &CompilerRequest,
    code: &str,
) -> Result<Option<&'static str>, CompilerError> {
    let meter = request.control();
    for (name, text) in explanations() {
        if text_eq(meter, name, code)? {
            request.poll()?;
            return Ok(Some(*text));
        }
    }
    request.poll()?;
    Ok(None)
}

/// Every code that has a long-form explanation, sorted.
pub fn explained() -> Result<Vec<&'static str>, CompilerError> {
    crate::api::publish_unbounded(explained_with_request)
}

pub fn explained_with_request(
    request: &CompilerRequest,
) -> Result<Vec<&'static str>, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    let mut codes = Vec::new();
    let mut capacity = 0;
    for (name, _) in explanations() {
        meter.work(1)?;
        push_admitting_shell(meter, &mut codes, &mut capacity, *name)?;
    }
    let items = u64::try_from(codes.len()).map_err(|_| meter.overflow_error())?;
    let key_bytes = explanations().iter().try_fold(0u64, |total, (name, _)| {
        meter.work(1)?;
        total
            .checked_add(u64::try_from(name.len()).map_err(|_| meter.overflow_error())?)
            .ok_or_else(|| meter.overflow_error())
    })?;
    meter.sort(items, key_bytes)?;
    codes.sort_unstable();
    meter.poll()?;
    Ok(codes)
}
