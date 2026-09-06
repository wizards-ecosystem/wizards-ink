use std::convert::Infallible;

use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::compiler_control::{CompilerError, diagnostics as materialize};
use crate::diagnostics::Diagnostic;

use super::{lexer::Lexed, parser::Parsed};

/// Source-ordered syntax diagnostics, excluding lexical complaints inside retracted holes.
pub fn diagnostics(lexed: &Lexed, parsed: &Parsed) -> Vec<Diagnostic> {
    let result: Result<_, Infallible> = collect(
        lexed,
        parsed,
        |_| Ok(()),
        |out, diagnostic| {
            out.push(diagnostic.clone());
            Ok(())
        },
        |_| Ok(()),
    );
    result.unwrap_or_else(|never| match never {})
}

pub(crate) fn diagnostics_with_budget(
    meter: &dyn Budget,
    lexed: &Lexed,
    parsed: &Parsed,
) -> Result<Vec<Diagnostic>, CompilerError> {
    meter.poll()?;
    let mut capacity = 0;
    let out = collect(
        lexed,
        parsed,
        |work| meter.work(work),
        |out, diagnostic| {
            let required = out
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            reserve_vec(meter, out, &mut capacity, required)?;
            out.push(materialize::copy(meter, diagnostic)?);
            Ok(())
        },
        |out| {
            let count = u64::try_from(out.len()).map_err(|_| meter.overflow_error())?;
            meter.work(count.checked_mul(2).ok_or_else(|| meter.overflow_error())?)?;
            meter.sort(
                count,
                count.checked_mul(8).ok_or_else(|| meter.overflow_error())?,
            )
        },
    )?;
    meter.poll()?;
    Ok(out)
}

fn collect<E>(
    lexed: &Lexed,
    parsed: &Parsed,
    mut work: impl FnMut(u64) -> Result<(), E>,
    mut copy: impl FnMut(&mut Vec<Diagnostic>, &Diagnostic) -> Result<(), E>,
    mut sort: impl FnMut(&[Diagnostic]) -> Result<(), E>,
) -> Result<Vec<Diagnostic>, E> {
    let mut out = Vec::new();
    for diagnostic in &lexed.diagnostics {
        work(1)?;
        let mut retracted = false;
        for hole in &parsed.unparsed_holes {
            work(2)?;
            if diagnostic.span.start >= hole.start {
                work(1)?;
                if diagnostic.span.end <= hole.end {
                    retracted = true;
                    break;
                }
            }
        }
        if !retracted {
            copy(&mut out, diagnostic)?;
        }
    }
    for diagnostic in &parsed.diagnostics {
        work(1)?;
        copy(&mut out, diagnostic)?;
    }
    sort(&out)?;
    out.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
    Ok(out)
}

#[cfg(test)]
mod tests;
