//! Which types can hold a value at all: least and greatest fixed points of each declaration
//! at the argument patterns declarations apply each other at ([spec/03](../../../../docs/spec/03-types.md)).

mod table;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::diagnostics::new_edits;
use crate::compiler_control::materialize::reserve_vec;
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use wizir::ids::ModuleId;
use wizir::span::Span;

use super::ModuleTables;
use super::infer::TableStorage;
use super::transaction::retire::{admit, prepare_diagnostic, push_diagnostic_fixit};
use super::world::World;
use table::{Seed, Table};
use wizir::language::std_modules;

fn user_module_index(
    budget: &dyn Budget,
    module: ModuleId,
    count: usize,
) -> Result<Option<usize>, CompilerError> {
    budget.work(1)?;
    Ok((module.0 as usize)
        .checked_sub(std_modules())
        .filter(|index| *index < count))
}

/// The argument patterns one declaration's inhabitation may reach, a program limit (spec chapter 9).
pub const MAX_INHABITATION_POINTS: usize = 1_024;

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

/// The diagnostics for types that cannot hold a value because their recursion cannot bottom out.
pub fn check(
    request: &CompilerRequest,
    world: &World,
) -> Result<Vec<Vec<Diagnostic>>, CompilerError> {
    let budget = request.control();
    budget.work(1)?;
    let count = world.modules.len().saturating_sub(std_modules());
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

pub(super) fn check_tables_in(
    budget: &dyn Budget,
    world: &World,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    check_slots(budget, world, tables, storage)
}

fn check_in(
    budget: &dyn Budget,
    world: &World,
    diagnostics: &mut [Vec<Diagnostic>],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    check_slots(budget, world, diagnostics, storage)
}

fn check_slots<D: DiagnosticSlots + ?Sized>(
    budget: &dyn Budget,
    world: &World,
    diagnostics: &mut D,
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    // From true a cycle reads as inhabited: uninhabited both ways has another cause, not ours.
    let least = Table::solve(budget, world, Seed::Never)?;
    if least.over() {
        report_limit(budget, world, diagnostics, storage, &least)?;
        return least.prepare_drop(budget);
    }
    let greatest = Table::solve(budget, world, Seed::Always)?;
    if greatest.over() {
        report_limit(budget, world, diagnostics, storage, &greatest)?;
        least.prepare_drop(budget)?;
        return greatest.prepare_drop(budget);
    }
    for index in 0..world.structs.len() {
        budget.work(1)?;
        if !blames_recursion(&least, &greatest, true, index) {
            continue;
        }
        let info = &world.structs[index];
        let Some(slot) = user_module_index(budget, info.module, diagnostics.len())? else {
            continue;
        };
        let name = &info.name;
        emit(
            budget,
            "unconstructible-type",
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
        if !blames_recursion(&least, &greatest, false, index) {
            continue;
        }
        let info = &world.enums[index];
        let Some(slot) = user_module_index(budget, info.module, diagnostics.len())? else {
            continue;
        };
        let name = &info.name;
        emit(
            budget,
            "unconstructible-type",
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
    least.prepare_drop(budget)?;
    greatest.prepare_drop(budget)?;
    budget.poll()
}

/// The declarations that need more argument patterns than the limit, where the check stops.
fn report_limit<D: DiagnosticSlots + ?Sized>(
    budget: &dyn Budget,
    world: &World,
    diagnostics: &mut D,
    storage: &[TableStorage],
    table: &Table,
) -> Result<(), CompilerError> {
    for (is_struct, index) in table.past_limit() {
        budget.work(1)?;
        let (module, name, span) = if is_struct {
            let info = &world.structs[index];
            (info.module, &info.name, info.name_span)
        } else {
            let info = &world.enums[index];
            (info.module, &info.name, info.name_span)
        };
        let Some(slot) = user_module_index(budget, module, diagnostics.len())? else {
            continue;
        };
        emit(
            budget,
            "inhabitation-limit",
            diagnostics.diagnostics_mut(slot),
            &storage[slot],
            span,
            format_args!(
                "whether `{name}` can hold a value depends on more than {MAX_INHABITATION_POINTS} patterns of its type arguments, the limit for one declaration"
            ),
            format_args!(
                "pass fewer type parameters on to `{name}` in its own fields, in a different order each time"
            ),
        )?;
    }
    budget.poll()
}

fn blames_recursion(least: &Table, greatest: &Table, is_struct: bool, index: usize) -> bool {
    !least.inhabited(is_struct, index) && greatest.inhabited(is_struct, index)
}

fn emit(
    budget: &dyn Budget,
    code: &'static str,
    diagnostics: &mut Vec<Diagnostic>,
    storage: &TableStorage,
    span: Span,
    message: std::fmt::Arguments<'_>,
    fixit: std::fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let producer = prepare_diagnostic(budget, Severity::Error, code, span)?;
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
