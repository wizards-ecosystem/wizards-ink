use crate::check::ModuleTables;
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::prepare_diagnostic;
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::world::{self, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::diagnostics;
use crate::compiler_control::materialize::{format_text, reserve_next};
use crate::diagnostics::{Applicability, Severity};

use super::report::{join_names, retire_names, retire_text};
use super::verify::{add_fixit, discard_set, has_hole, outside_ceiling};
use super::{EffectAnalysis, EffectId, tables_of};

pub(super) fn marker(budget: &dyn Budget, world: &World) -> Result<EffectId, CompilerError> {
    Ok(world
        .effects
        .lookup_in(budget, "ambient")?
        .expect("the standard `ambient` effect"))
}

/// A `pub` function of a dependency that reaches ambient authority without declaring `ambient`, once its ceiling otherwise holds.
pub(super) fn crossings(
    budget: &dyn Budget,
    world: &World,
    analysis: &EffectAnalysis,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    let marker = marker(budget, world)?;
    for index in 0..world.fns.len() {
        budget.work(1)?;
        let info = &world.fns[index];
        let found = &analysis.fns[index];
        if !info.public
            || found.ambient.is_empty()
            || crate::package::owner_of(&world.module(info.module).name).is_empty()
            || info.declared_effects.contains_in(budget, marker)?
            || has_hole(budget, tables_of(tables, info.module), info)?
            || !ceiling_holds(budget, world, info, &found.ground)?
        {
            continue;
        }
        let reached = world.effects.canonical_in(budget, &found.ambient)?;
        let mut widened = info.declared_effects.copy_in(budget)?;
        widened.insert_in(budget, marker)?;
        let wanted = world.effects.canonical_in(budget, &widened)?;
        discard_set(budget, widened)?;
        let table = info.module.0 as usize - world::STD_MODULES;
        let prepared = storage[table].prepare_diagnostic(budget, &mut tables[table].diagnostics)?;
        let mut types = Vec::new();
        let mut capacity = 0;
        for effect in reached.iter() {
            budget.work(1)?;
            if let Some(held) = capability_type(world.effects.path(effect))
                && !types.contains(&held)
            {
                reserve_next(budget, &mut types, &mut capacity)?;
                Controlled(budget).prepay_retirement(1)?;
                types.push(held);
            }
        }
        let diagnostic = prepare_diagnostic(
            budget,
            Severity::Error,
            "ambient-across-boundary",
            info.name_span,
        )?
        .try_create(|| {
            let names = world.effects.render_in(budget, &reached)?;
            let message = format_text(
                budget,
                format_args!(
                    "`{}` reaches ambient authority ({names}) across a package boundary: its importers cannot see that from its signature",
                    info.name
                ),
            )?;
            retire_text(budget, names)?;
            Ok(message)
        })?;
        let diagnostic = diagnostic.try_continue(budget, |diagnostic| {
            let edits = diagnostics::new_edits(budget)?;
            if types.is_empty() {
                diagnostics::push_fixit(
                    budget,
                    diagnostic,
                    &mut 0,
                    format_args!("take a capability that grants it as a parameter, and have the caller pass one"),
                    edits,
                    Applicability::MaybeIncorrect,
                )?;
            } else {
                let held = join_names(budget, &types, " or ")?;
                diagnostics::push_fixit(
                    budget,
                    diagnostic,
                    &mut 0,
                    format_args!("take the capability: add a `{held}` parameter and use it in place of the ambient call"),
                    edits,
                    Applicability::MaybeIncorrect,
                )?;
                retire_text(budget, held)?;
            }
            let clause = world.effects.clause_in(budget, &wanted)?;
            add_fixit(
                budget,
                diagnostic,
                info,
                &clause,
                format_args!("or declare it, so the manifest and every importer see `ambient`: `{clause}`"),
                Applicability::MachineApplicable,
            )?;
            retire_text(budget, clause)?;
            discard_set(budget, reached)?;
            discard_set(budget, wanted)?;
            retire_names(budget, types)
        })?;
        prepared.publish(diagnostic)?;
    }
    budget.poll()
}

fn ceiling_holds(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    ground: &super::EffectSet,
) -> Result<bool, CompilerError> {
    let canonical = world.effects.canonical_in(budget, &info.declared_effects)?;
    let spelled = info.declared_effects.equal_in(budget, &canonical)?;
    discard_set(budget, canonical)?;
    if !spelled {
        return Ok(false);
    }
    let missing = outside_ceiling(budget, world, &info.declared_effects, ground)?;
    let holds = missing.is_empty();
    discard_set(budget, missing)?;
    Ok(holds)
}

fn capability_type(effect: &str) -> Option<&'static str> {
    match effect.split('.').next()? {
        "fs" => Some("fs.Dir"),
        "env" => Some("env.Vars"),
        "time" => Some("time.Clock"),
        "random" => Some("random.Source"),
        "io" => Some("io.Console"),
        _ => None,
    }
}
