pub(super) mod cleanup;

use std::collections::BTreeSet;
use std::fmt;

use crate::check::infer::TableStorage;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::{Applicability, Diagnostic};
use wizir::ids::{FnId, ModuleId, StructId};

use super::materialize;
use super::policy::{DeclarationPolicy, with_diagnostic_batch};
use super::shapes::{Reach, Shapes, UnboundedShapes};
use super::{FnInfo, StructInfo, ValueDef, World};
use wizir::ids::Close;

impl World {
    pub(in crate::check) fn refresh_shapes_and_trait_tables_in(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        self.refresh_shapes_and_trait_tables_with(&Controlled(budget))
    }

    pub(super) fn refresh_shapes_and_trait_tables_with<M: Producer>(
        &mut self,
        meter: &M,
    ) -> Result<(), M::Error> {
        let resources = Shapes::solve(self, Reach::Resource, meter)?;
        let capabilities = Shapes::solve(self, Reach::Capability, meter)?;
        let functions = Shapes::solve(self, Reach::Function, meter)?;
        let unbounded = UnboundedShapes::solve(self, meter)?;
        let holds = super::holds::Holds::solve(self, meter)?;
        let mut owners = traits::OpaqueOwners::new(meter)?;
        for (module, opaque) in self
            .structs
            .iter()
            .map(|info| (info.module, info.opaque))
            .chain(self.enums.iter().map(|info| (info.module, info.opaque)))
        {
            meter.work(1)?;
            if opaque {
                owners.insert(module, meter)?;
            }
        }
        let mut trait_tables = traits::TableCache::settled(owners, meter)?;
        self.resource_shapes.prepare_drop(meter)?;
        self.capability_shapes.prepare_drop(meter)?;
        self.function_shapes.prepare_drop(meter)?;
        self.unbounded_shapes.prepare_drop(meter)?;
        self.holds.prepare_drop(meter)?;
        self.trait_tables.prepare_drop(meter)?;
        meter.poll()?;
        self.resource_shapes = resources;
        self.capability_shapes = capabilities;
        self.function_shapes = functions;
        self.unbounded_shapes = unbounded;
        self.holds = holds;
        std::mem::swap(&mut self.trait_tables, &mut trait_tables);
        Ok(())
    }

    pub(in crate::check) fn holds_resource_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<bool, CompilerError> {
        self.holds_resource_with_bounds_in(budget, ty, &[])
    }

    /// Uses the closed bounds of the type's lexical owner.
    pub fn holds_resource_with_bounds(&self, ty: &Ty, bounds: &[TraitSet]) -> bool {
        ordinary(self.holds_resource_with(ty, bounds, &Ordinary))
    }

    pub fn cleanup_params(&self, ty: &Ty) -> BTreeSet<u32> {
        ordinary(self.resource_params_with(ty, &Ordinary))
            .into_iter()
            .collect()
    }

    pub(in crate::check) fn cleanup_params_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<u32>, CompilerError> {
        self.resource_params_with(ty, &Controlled(budget))
    }

    pub(in crate::check) fn resolve_resource_cleanups_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.resolve_resource_cleanups_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    pub(in crate::check) fn holds_resource_with_bounds_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        bounds: &[TraitSet],
    ) -> Result<bool, CompilerError> {
        self.holds_resource_with(ty, bounds, &Controlled(budget))
    }

    fn holds_resource_with<M: Producer>(
        &self,
        ty: &Ty,
        bounds: &[TraitSet],
        meter: &M,
    ) -> Result<bool, M::Error> {
        self.reaches_with(Reach::Resource, ty, meter, |index| {
            meter.work(1)?;
            match bounds.get(index as usize) {
                Some(bounds) => Ok(!bounds.contains_with(Trait::Copy, meter)?),
                None => Ok(true),
            }
        })
    }

    fn resolve_resource_cleanups_with<M: DeclarationPolicy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let assignments = with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            let mut assignments = materialize::vector(meter)?;
            let mut assignment_capacity = 0;
            for (index, info) in self.structs.iter().enumerate() {
                meter.work(1)?;
                if !info.resource || info.module != module_id {
                    continue;
                }
                let id = StructId(index as u32);
                meter.work(6)?;
                let candidates = self
                    .module(module_id)
                    .values
                    .get("close")
                    .map(ValueDef::fns)
                    .unwrap_or_default();
                let named = self.named_close(meter, candidates, id)?;
                let assignment = materialize::record(meter, || Ok((index, named.map(Close::Fn))))?;
                meter.grow(&mut assignments, &mut assignment_capacity, 1)?;
                assignments.push(assignment);
                if let Some(close) = named {
                    report_close_contract(meter, staged, info, self.fn_info(close))?;
                } else {
                    report_missing_close(meter, staged, info, candidates.is_empty())?;
                }
            }
            meter.poll()?;
            Ok(assignments)
        })?;
        for (index, close) in assignments {
            self.structs[index].close = close;
        }
        Ok(())
    }

    fn named_close<M: Materializer>(
        &self,
        meter: &M,
        candidates: &[FnId],
        id: StructId,
    ) -> Result<Option<FnId>, M::Error> {
        for &fn_id in candidates {
            meter.work(1)?;
            let close = self.fn_info(fn_id);
            if close.params.len() == 1
                && !close.params[0].inout
                && !close.params[0].read
                && matches!(close.params[0].ty, Ty::Struct(owner, _) if owner == id)
            {
                return Ok(Some(fn_id));
            }
        }
        Ok(None)
    }
}

fn copyable_at(bounds: &[TraitSet], at: usize) -> bool {
    bounds.get(at).is_some_and(|set| set.contains(&Trait::Copy))
}

/// Whether `close` takes its resource over exactly its own parameters, distinct, each bounded by no more than the resource's parameter at that position.
fn takes_every_instance(close: &FnInfo, info: &StructInfo, args: &[Ty]) -> bool {
    close.generic_names.len() == args.len()
        && args.iter().enumerate().all(|(field, arg)| {
            let Ty::Param(index) = arg else {
                return false;
            };
            let repeated = args[..field]
                .iter()
                .any(|earlier| matches!(earlier, Ty::Param(other) if other == index));
            let allowed = info.bounds.get(field);
            let demanded = close.bounds.get(*index as usize);
            !repeated
                && demanded.is_none_or(|demanded| {
                    demanded
                        .iter()
                        .all(|bound| allowed.is_some_and(|allowed| allowed.contains(bound)))
                })
        })
}

/// The `close` signature cleanup can run for every instance of `info`.
struct CloseShape<'info>(&'info StructInfo);

impl fmt::Display for CloseShape<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let info = self.0;
        f.write_str("fn close<")?;
        for (index, name) in info.generic_names.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            let bounds = info.bounds.get(index);
            if !copyable_at(&info.bounds, index) {
                f.write_str("resource ")?;
            }
            f.write_str(name)?;
            let mut joint = ": ";
            for bound in bounds.into_iter().flatten() {
                let implied = *bound == Trait::Copy
                    || bounds
                        .into_iter()
                        .flatten()
                        .any(|source| source.implied().contains(bound));
                if !implied {
                    write!(f, "{joint}{}", bound.name())?;
                    joint = " + ";
                }
            }
        }
        write!(f, ">(value: {}<", info.name)?;
        for (index, name) in info.generic_names.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            f.write_str(name)?;
        }
        f.write_str(">)")
    }
}

fn report_close_contract<M: DeclarationPolicy>(
    meter: &M,
    staged: &mut M::DiagnosticStaging,
    info: &StructInfo,
    close: &FnInfo,
) -> Result<(), M::Error> {
    if !close.witnesses.is_empty() {
        meter.staged_diagnostic(
            staged,
            "bounded-close",
            close.span,
            format_args!(
                "this `close` for `{}` has an interface bound, and cleanup runs it where no call chooses a conformance: a resource's `close` takes no interface bound",
                info.name
            ),
        )?;
    }
    if let Some(Ty::Struct(_, args)) = close.params.first().map(|param| &param.ty) {
        meter.work(meter.add(args.len(), 1)?)?;
        if !takes_every_instance(close, info, args) {
            meter.staged_diagnostic_with_fixit(
                staged,
                "close-signature",
                close.name_span,
                format_args!(
                    "cleanup runs this `close` for every `{}`, whatever its type arguments hold, so it takes the resource over exactly the resource's parameters, each its own and used once, asking no more than the resource's do",
                    info.name
                ),
                format_args!("write `{}`", CloseShape(info)),
                Applicability::MaybeIncorrect,
            )?;
        }
    }
    if info.public && !close.public {
        meter.staged_diagnostic_with_fixit(
            staged,
            "resource-close-private",
            close.span,
            format_args!("`{}` is `pub`, so its `close` has to be too", info.name),
            format_args!("another module can hold this resource, and needs a way to end it"),
            Applicability::MaybeIncorrect,
        )?;
    }
    Ok(())
}

fn report_missing_close<M: DeclarationPolicy>(
    meter: &M,
    staged: &mut M::DiagnosticStaging,
    info: &StructInfo,
    no_candidates: bool,
) -> Result<(), M::Error> {
    if no_candidates {
        meter.staged_diagnostic_with_fixit(
            staged,
            "resource-without-close",
            info.span,
            format_args!(
                "`{}` is a resource, so this module needs a `close`",
                info.name
            ),
            format_args!(
                "write `fn close(r: {})`: a `return` or a failing `try` abandons the value to it",
                info.name
            ),
            Applicability::MaybeIncorrect,
        )
    } else {
        meter.staged_diagnostic_with_fixit(
            staged,
            "resource-without-close",
            info.span,
            format_args!("no `close` in this module takes a `{}`", info.name),
            format_args!(
                "write `fn close(r: {})`: one parameter, by value; a name carries one `close` per resource",
                info.name
            ),
            Applicability::MaybeIncorrect,
        )
    }
}
