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
    collected.dedup_by(|later, kept| {
        later.code == kept.code && later.span == kept.span && later.message == kept.message
    });
    Ok(collected)
}

/// How many of the lexer's diagnostics were made in a hole the parse kept.
pub(crate) fn kept_in_holes(
    budget: &dyn Budget,
    lexed: &Lexed,
    parsed: &Parsed,
) -> Result<usize, CompilerError> {
    let mut count = 0usize;
    for &(_, brace) in &lexed.holes {
        budget.work(1)?;
        if !unparsed(lexed, brace, parsed, |work| budget.work(work))? {
            count = count
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    Ok(count)
}

/// A lexical complaint is retracted when the hole it was made in was not parsed, or when the parse refused the same
/// `::` with the fix its position makes certain.
fn retracted<E>(
    lexed: &Lexed,
    index: usize,
    parsed: &Parsed,
    mut work: impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    let diagnostic = &lexed.diagnostics[index];
    if !parsed.reread_colons.is_empty() && diagnostic.code == "no-path-colons" {
        work(search_work(parsed.reread_colons.len()))?;
        if parsed
            .reread_colons
            .binary_search(&diagnostic.span.start)
            .is_ok()
        {
            return Ok(true);
        }
    }
    if lexed.holes.is_empty() {
        return Ok(false);
    }
    work(search_work(lexed.holes.len()))?;
    let Ok(found) = lexed
        .holes
        .binary_search_by_key(&index, |&(made, _)| made as usize)
    else {
        return Ok(false);
    };
    unparsed(lexed, lexed.holes[found].1, parsed, work)
}

/// Whether this hole, or any hole the lexer nests it in, went unparsed.
fn unparsed<E>(
    lexed: &Lexed,
    brace: u32,
    parsed: &Parsed,
    mut work: impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    let mut hole = Some(brace);
    while let Some(brace) = hole {
        work(search_work(parsed.unparsed_holes.len()))?;
        if parsed.unparsed_holes.binary_search(&brace).is_ok() {
            return Ok(true);
        }
        work(search_work(lexed.hole_parents.len()))?;
        hole = lexed
            .hole_parents
            .binary_search_by_key(&brace, |&(opened, _)| opened)
            .ok()
            .and_then(|found| lexed.hole_parents[found].1);
    }
    Ok(false)
}

fn search_work(len: usize) -> u64 {
    u64::from(usize::BITS - len.leading_zeros()) + 1
}
