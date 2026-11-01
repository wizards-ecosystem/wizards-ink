use crate::check::transaction::retire::{prepare_diagnostic, push_diagnostic_fixit};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics::new_edits;
use crate::compiler_control::materialize::{Budget, format_text};
use crate::diagnostics::{Applicability, Severity};
use crate::span::Span;

use super::infer::TableStorage;
use super::output;
use super::traits::{self, Trait};
use super::transaction::retire::Transferred;
use super::types::{ModuleId, Ty};
use super::world::{FnInfo, World};
use super::{MainAbi, MainEntry, ModuleTables};

pub(super) fn validate(
    budget: &dyn Budget,
    world: &World,
    entry: ModuleId,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<Transferred<Option<MainEntry>>, CompilerError> {
    budget.work(1)?;
    budget.lookup(4)?;
    let set = world
        .module(entry)
        .values
        .get("main")
        .map_or(&[][..], |def| def.fns());
    budget.work(1)?;
    if set.len() > 1 {
        budget.work(1)?;
        let info = world.fn_info(set[1]);
        signature_error(
            budget,
            tables,
            storage,
            info.span,
            "`main` is the entry point, so a program has exactly one",
        )?;
        return output::no_main(budget);
    }
    budget.work(1)?;
    let Some(&id) = set.first() else {
        return output::no_main(budget);
    };
    budget.work(1)?;
    let info = world.fn_info(id);
    budget.work(1)?;
    let result_main = if let Ty::Enum(id, args) = &info.return_type {
        budget.work(1)?;
        *id == world.result
            && args.len() == 2
            && {
                budget.work(1)?;
                args[0].is_unit()
            }
            && traits::holds_from_in(budget, world, entry, &args[1], Trait::Show, &[])?
    } else {
        false
    };
    let abi = abi(budget, world, info)?;
    if abi.is_none() || info.generics > 0 || {
        budget.work(1)?;
        !(info.return_type.is_unit() || result_main)
    } {
        signature_error(
            budget,
            tables,
            storage,
            info.span,
            "`main` takes no parameters or one by-value `Caps`, and returns `()` or \
             `Result<(), E>` where `E: Show`",
        )?;
        return output::no_main(budget);
    }
    budget.work(1)?;
    budget.nodes(1)?;
    output::main_entry(budget, id, abi.expect("a validated main ABI"))
}

pub(super) fn invalid(
    budget: &dyn Budget,
    entry: usize,
    count: usize,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    let producer = prepare_diagnostic(
        budget,
        Severity::Error,
        "invalid-entry-module",
        Span::new(0, 0),
    )?;
    let prepared = storage.prepare_diagnostic(budget, &mut tables.diagnostics)?;
    prepared.try_publish(producer, || {
        budget.work(2)?;
        format_text(
            budget,
            format_args!(
                "entry module index {entry} is out of range for {count} loaded module{}",
                if count == 1 { "" } else { "s" }
            ),
        )
    })?;
    budget.poll()
}

pub(super) fn linear_constant(
    budget: &dyn Budget,
    span: Span,
    name: &str,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    let producer = prepare_diagnostic(budget, Severity::Error, "linear-constant", span)?;
    let prepared = storage.prepare_diagnostic(budget, &mut tables.diagnostics)?;
    let edits = new_edits(budget)?;
    let mut diagnostic = producer.create(format_args!(
        "`{name}` is a module-level binding, so its value must have `Copy`"
    ))?;
    if let Err(error) = push_diagnostic_fixit(
        budget,
        &mut diagnostic,
        &mut 0,
        format_args!("make it inside the function that consumes it"),
        edits,
        Applicability::MaybeIncorrect,
    ) {
        return diagnostic.finish_in(budget, Err(error));
    }
    prepared.publish(diagnostic)?;
    budget.poll()
}

fn signature_error(
    budget: &dyn Budget,
    tables: &mut ModuleTables,
    storage: &TableStorage,
    span: Span,
    message: &str,
) -> Result<(), CompilerError> {
    let producer = prepare_diagnostic(budget, Severity::Error, "main-signature", span)?;
    let prepared = storage.prepare_diagnostic(budget, &mut tables.diagnostics)?;
    prepared.try_publish(producer, || format_text(budget, format_args!("{message}")))?;
    budget.poll()
}

fn abi(
    budget: &dyn Budget,
    world: &World,
    info: &FnInfo,
) -> Result<Option<MainAbi>, CompilerError> {
    budget.work(1)?;
    Ok(match info.params.as_slice() {
        [] => Some(MainAbi::Ambient),
        [root] => {
            budget.work(1)?;
            if !root.inout && !root.read && root.default.is_none() && {
                budget.work(1)?;
                matches!(&root.ty, Ty::Struct(id, args) if *id == world.caps && args.is_empty())
            } {
                Some(MainAbi::RootCaps)
            } else {
                None
            }
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests;
