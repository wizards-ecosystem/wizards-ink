use super::infer::TableStorage;
use super::traits::{self, Trait};
use super::types::{ModuleId, Ty};
use super::world::{FnInfo, World};
use super::{MainAbi, MainEntry, ModuleTables};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics::{new, new_with, push_fixit};
use crate::compiler_control::materialize::{Budget, format_text};
use crate::diagnostics::{Applicability, Severity};
use crate::span::Span;

pub(super) fn validate(
    budget: &dyn Budget,
    world: &World,
    entry: ModuleId,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<Option<MainEntry>, CompilerError> {
    budget.work(1)?;
    budget.lookup(4)?;
    let set = world
        .module(entry)
        .values
        .get("main")
        .map(|def| def.fns())
        .unwrap_or(&[]);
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
        return Ok(None);
    }
    budget.work(1)?;
    let Some(&id) = set.first() else {
        return Ok(None);
    };
    budget.work(1)?;
    let info = world.fn_info(id);
    budget.work(1)?;
    let result_main = if let Ty::Enum(id, args) = &info.ret {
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
        !(info.ret.is_unit() || result_main)
    } {
        signature_error(
            budget,
            tables,
            storage,
            info.span,
            "`main` takes no parameters or one by-value `Caps`, and returns `()` or \
             `Result<(), E>` where `E: Show`",
        )?;
        return Ok(None);
    }
    budget.work(1)?;
    budget.nodes(1)?;
    budget.poll()?;
    Ok(Some(MainEntry {
        function: id,
        abi: abi.expect("a validated main ABI"),
    }))
}

fn signature_error(
    budget: &dyn Budget,
    tables: &mut ModuleTables,
    storage: &TableStorage,
    span: Span,
    message: &str,
) -> Result<(), CompilerError> {
    let diagnostic = new(
        budget,
        Severity::Error,
        "main-signature",
        span,
        format_args!("{message}"),
    )?;
    storage.append_diagnostic(budget, &mut tables.diagnostics, diagnostic)?;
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
            if !root.inout && root.default.is_none() && {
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

pub(super) fn invalid(
    budget: &dyn Budget,
    entry: usize,
    count: usize,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    let diagnostic = new_with(
        budget,
        Severity::Error,
        "invalid-entry-module",
        Span::new(0, 0),
        || {
            budget.work(2)?;
            format_text(
                budget,
                format_args!(
                    "entry module index {entry} is out of range for {count} loaded module{}",
                    if count == 1 { "" } else { "s" }
                ),
            )
        },
    )?;
    storage.append_diagnostic(budget, &mut tables.diagnostics, diagnostic)?;
    budget.poll()
}

pub(super) fn linear_constant(
    budget: &dyn Budget,
    span: Span,
    name: &str,
    tables: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    let mut diagnostic = new(
        budget,
        Severity::Error,
        "linear-constant",
        span,
        format_args!("`{name}` is a module-level binding, so its value must have `Copy`"),
    )?;
    push_fixit(
        budget,
        &mut diagnostic,
        &mut 0,
        format_args!("make it inside the function that consumes it"),
        Vec::new(),
        Applicability::MaybeIncorrect,
    )?;
    storage.append_diagnostic(budget, &mut tables.diagnostics, diagnostic)?;
    budget.poll()
}

#[cfg(test)]
mod tests;
