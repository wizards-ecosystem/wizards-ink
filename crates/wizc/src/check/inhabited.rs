//! Which types can hold a value at all: a fixed point over monotone boolean functions
//! of a definition's parameters, kept as minimal DNF ([spec/03](../../../../docs/spec/03-types.md)).

mod formula;
mod table;

use crate::compiler_control::diagnostics::new_edits;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

use super::ModuleTables;
use super::infer::TableStorage;
use super::transaction::retire::{admit, prepare_diagnostic, push_diagnostic_fixit};
use super::world::{STD_MODULES, World};
use formula::Formula;
use table::Table;

const MAX_CLAUSES: usize = 32;

trait DiagnosticSlots {
    fn len(&self) -> usize;
    fn diagnostics_mut(&mut self, index: usize) -> &mut Vec<Diagnostic>;
}

impl DiagnosticSlots for [Vec<Diagnostic>] {
    fn len(&self) -> usize {
        <[Vec<Diagnostic>]>::len(self)
    }

    fn diagnostics_mut(&mut self, index: usize) -> &mut Vec<Diagnostic> {
        &mut self[index]
    }
}

impl DiagnosticSlots for [ModuleTables] {
    fn len(&self) -> usize {
        <[ModuleTables]>::len(self)
    }

    fn diagnostics_mut(&mut self, index: usize) -> &mut Vec<Diagnostic> {
        &mut self[index].diagnostics
    }
}

/// Reports types that cannot hold a value because their recursion cannot bottom out.
pub fn check(
    request: &CompilerRequest,
    world: &World,
) -> Result<Vec<Vec<Diagnostic>>, CompilerError> {
    let budget = request.control();
    budget.work(1)?;
    let count = world.modules.len().saturating_sub(STD_MODULES);
    let mut diagnostics = admit(budget, 1, Vec::new)?;
    let mut storage = admit(budget, 1, Vec::new)?;
    reserve_vec(budget, &mut diagnostics, &mut 0, count)?;
    reserve_vec(budget, &mut storage, &mut 0, count)?;
    for _ in 0..count {
        budget.work(1)?;
        budget.nodes(2)?;
        diagnostics.push(admit(budget, 1, Vec::new)?);
        storage.push(admit(budget, 1, TableStorage::default)?);
    }
    check_in(budget, world, diagnostics.as_mut_slice(), &storage)?;
    budget.work(
        u64::try_from(count)
            .map_err(|_| budget.overflow_error())?
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    budget.poll()?;
    Ok(diagnostics)
}

pub(crate) fn check_in(
    budget: &dyn Budget,
    world: &World,
    diagnostics: &mut [Vec<Diagnostic>],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    check_slots(budget, world, diagnostics, storage)
}

pub(crate) fn check_tables_in(
    budget: &dyn Budget,
    world: &World,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    check_slots(budget, world, tables, storage)
}

fn check_slots<D: DiagnosticSlots + ?Sized>(
    budget: &dyn Budget,
    world: &World,
    diagnostics: &mut D,
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    // Minimal DNF is canonical for monotone functions, so iteration from false terminates.
    // From true a cycle reads as inhabited: uninhabited both ways has another cause, not ours.
    let truth = Table::solve(budget, world, false)?;
    let bottomed_out = Table::solve(budget, world, true)?;
    for index in 0..world.structs.len() {
        budget.work(1)?;
        if !blames_recursion(budget, &truth.structs[index], &bottomed_out.structs[index])? {
            continue;
        }
        let info = &world.structs[index];
        let Some(slot) = slot(budget, info.module.0, diagnostics.len())? else {
            continue;
        };
        let name = &info.name;
        emit(
            budget,
            diagnostics.diagnostics_mut(slot),
            &storage[slot],
            info.name_span,
            format_args!("`{name}` contains itself, so no value of it can ever be built"),
            format_args!(
                "hold it behind something that can be empty: `List<{name}>`, `Map<K, {name}>`, or `Option<{name}>`"
            ),
        )?;
    }
    for index in 0..world.enums.len() {
        budget.work(1)?;
        if !blames_recursion(budget, &truth.enums[index], &bottomed_out.enums[index])? {
            continue;
        }
        let info = &world.enums[index];
        let Some(slot) = slot(budget, info.module.0, diagnostics.len())? else {
            continue;
        };
        let name = &info.name;
        emit(
            budget,
            diagnostics.diagnostics_mut(slot),
            &storage[slot],
            info.name_span,
            format_args!(
                "every variant of `{name}` leads back to `{name}`, so no value of it can ever be built"
            ),
            format_args!(
                "give it a variant that does not, since that variant is where a `{name}` starts"
            ),
        )?;
    }
    truth.prepare_drop(budget)?;
    bottomed_out.prepare_drop(budget)?;
    budget.poll()
}

fn blames_recursion(
    budget: &dyn Budget,
    truth: &Formula,
    bottomed_out: &Formula,
) -> Result<bool, CompilerError> {
    Ok(truth.is_never(budget)? && !bottomed_out.is_never(budget)?)
}

fn slot(budget: &dyn Budget, module: u32, len: usize) -> Result<Option<usize>, CompilerError> {
    budget.work(1)?;
    Ok((module as usize)
        .checked_sub(STD_MODULES)
        .filter(|slot| *slot < len))
}

fn emit(
    budget: &dyn Budget,
    diagnostics: &mut Vec<Diagnostic>,
    storage: &TableStorage,
    span: Span,
    message: std::fmt::Arguments<'_>,
    fixit: std::fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let producer = prepare_diagnostic(budget, Severity::Error, "unconstructible-type", span)?;
    let prepared = storage.prepare_diagnostic(budget, diagnostics)?;
    let edits = new_edits(budget)?;
    let mut diagnostic = producer.create(message)?;
    if let Err(error) = push_diagnostic_fixit(
        budget,
        &mut diagnostic,
        &mut 0,
        fixit,
        edits,
        Applicability::MaybeIncorrect,
    ) {
        return diagnostic.finish_in(budget, Err(error));
    }
    prepared.publish(diagnostic)
}

#[cfg(test)]
mod tests;
