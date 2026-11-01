use std::convert::Infallible;

use crate::compiler_control::materialize::{
    Budget, RetirementPermit, admit_collection_growth, reserve_vec,
};
use crate::compiler_control::{CompilerError, diagnostics as materialize};
use crate::diagnostics::Diagnostic;

use super::{lexer::Lexed, parser::Parsed};

pub(crate) fn diagnostics_with_budget(
    budget: &dyn Budget,
    lexed: &Lexed,
    parsed: &Parsed,
) -> Result<Vec<Diagnostic>, CompilerError> {
    budget.poll()?;
    let mut capacity = 0;
    let collected = collect(
        lexed,
        parsed,
        |work| budget.work(work),
        |collected, diagnostic| {
            let required = collected
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            admit_collection_growth(budget, capacity, required)?;
            reserve_vec(budget, collected, &mut capacity, required)?;
            let slot = RetirementPermit::new(budget, 1)?;
            let diagnostic = materialize::copy(budget, diagnostic)?;
            collected.push(slot.create(|| diagnostic).into_inner());
            Ok(())
        },
        |collected| {
            let count = u64::try_from(collected.len()).map_err(|_| budget.overflow_error())?;
            budget.work(
                count
                    .checked_mul(2)
                    .ok_or_else(|| budget.overflow_error())?,
            )?;
            budget.sort(
                count,
                count
                    .checked_mul(8)
                    .ok_or_else(|| budget.overflow_error())?,
            )
        },
    )?;
    budget.poll()?;
    Ok(collected)
}

pub(crate) fn visit_with_budget<'lexed>(
    budget: &dyn Budget,
    lexed: &'lexed Lexed,
    parsed: &'lexed Parsed,
    mut visit: impl FnMut(&'lexed Diagnostic) -> Result<(), CompilerError>,
) -> Result<usize, CompilerError> {
    budget.poll()?;
    let mut count = 0usize;
    for diagnostic in &lexed.diagnostics {
        budget.work(1)?;
        let mut retracted = false;
        for hole in &parsed.unparsed_holes {
            budget.work(2)?;
            if diagnostic.span.start >= hole.start {
                budget.work(1)?;
                if diagnostic.span.end <= hole.end {
                    retracted = true;
                    break;
                }
            }
        }
        if !retracted {
            visit(diagnostic)?;
            count = count
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    for diagnostic in &parsed.diagnostics {
        budget.work(1)?;
        visit(diagnostic)?;
        count = count
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.poll()?;
    Ok(count)
}

/// Source-ordered syntax diagnostics, excluding lexical complaints inside retracted holes.
pub fn diagnostics(lexed: &Lexed, parsed: &Parsed) -> Vec<Diagnostic> {
    let result: Result<_, Infallible> = collect(
        lexed,
        parsed,
        |_| Ok(()),
        |collected, diagnostic| {
            collected.push(diagnostic.clone());
            Ok(())
        },
        |_| Ok(()),
    );
    result.unwrap_or_else(|never| match never {})
}

fn collect<E>(
    lexed: &Lexed,
    parsed: &Parsed,
    mut work: impl FnMut(u64) -> Result<(), E>,
    mut copy: impl FnMut(&mut Vec<Diagnostic>, &Diagnostic) -> Result<(), E>,
    mut sort: impl FnMut(&[Diagnostic]) -> Result<(), E>,
) -> Result<Vec<Diagnostic>, E> {
    let mut collected = Vec::new();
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
            copy(&mut collected, diagnostic)?;
        }
    }
    for diagnostic in &parsed.diagnostics {
        work(1)?;
        copy(&mut collected, diagnostic)?;
    }
    sort(&collected)?;
    collected.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
    Ok(collected)
}

#[cfg(test)]
mod tests;
