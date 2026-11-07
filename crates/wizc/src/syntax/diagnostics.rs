use std::convert::Infallible;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    RetirementPermit, admit_collection_growth, reserve_vec,
};
use crate::diagnostics::Diagnostic;

use super::{lexer::Lexed, parser::Parsed};

pub(crate) fn diagnostics_in(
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
            let diagnostic = crate::compiler_control::diagnostics::copy(budget, diagnostic)?;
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

pub(crate) fn visit_in<'lexed>(
    budget: &dyn Budget,
    lexed: &'lexed Lexed,
    parsed: &'lexed Parsed,
    mut visit: impl FnMut(&'lexed Diagnostic) -> Result<(), CompilerError>,
) -> Result<usize, CompilerError> {
    budget.poll()?;
    let mut count = 0usize;
    for (index, diagnostic) in lexed.diagnostics.iter().enumerate() {
        budget.work(1)?;
        if !retracted(lexed, index, parsed, |work| budget.work(work))? {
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
    let collected: Result<_, Infallible> = collect(
        lexed,
        parsed,
        |_| Ok(()),
        |collected, diagnostic| {
            collected.push(diagnostic.clone());
            Ok(())
        },
        |_| Ok(()),
    );
    collected.unwrap_or_else(|never| match never {})
}

fn collect<E>(
    lexed: &Lexed,
    parsed: &Parsed,
    mut work: impl FnMut(u64) -> Result<(), E>,
    mut copy: impl FnMut(&mut Vec<Diagnostic>, &Diagnostic) -> Result<(), E>,
    mut sort: impl FnMut(&[Diagnostic]) -> Result<(), E>,
) -> Result<Vec<Diagnostic>, E> {
    let mut collected = Vec::new();
    for (index, diagnostic) in lexed.diagnostics.iter().enumerate() {
        work(1)?;
        if !retracted(lexed, index, parsed, &mut work)? {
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

/// How many of the lexer's diagnostics were made in a hole the parse kept.
pub(crate) fn kept_in_holes(
    budget: &dyn Budget,
    lexed: &Lexed,
    parsed: &Parsed,
) -> Result<usize, CompilerError> {
    if !lexed.holes.iter().any(Option::is_some) {
        return Ok(0);
    }
    let mut count = 0usize;
    for (index, hole) in lexed.holes.iter().enumerate() {
        budget.work(1)?;
        if hole.is_some() && !retracted(lexed, index, parsed, |work| budget.work(work))? {
            count = count
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    Ok(count)
}

/// A lexical complaint is retracted when the hole it was made in was not parsed.
fn retracted<E>(
    lexed: &Lexed,
    index: usize,
    parsed: &Parsed,
    mut work: impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    let Some(brace) = lexed.holes.get(index).copied().flatten() else {
        return Ok(false);
    };
    let holes = &parsed.unparsed_holes;
    work(u64::from(usize::BITS - holes.len().leading_zeros()) + 1)?;
    Ok(holes.binary_search(&brace).is_ok())
}

#[cfg(test)]
mod tests;
