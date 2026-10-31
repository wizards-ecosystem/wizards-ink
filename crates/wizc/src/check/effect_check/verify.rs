use crate::check::ModuleTables;
use crate::check::effects::EffectSet;
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::{
    Transferred, prepare_diagnostic, prepare_optional_diagnostic,
};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::world::{self, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics;
use crate::compiler_control::materialize::{Budget, format_text, reserve_vec, text_eq};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

use super::report::{join_names, retire_names, retire_text};
use super::{EffectAnalysis, tables_of};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mismatch {
    Canonical,
    Missing,
    Dead,
    Unperformable,
    Wrong,
}

/// Private clauses describe the current body exactly. Public clauses are
/// canonical authority ceilings and may reserve unused headroom.
///
/// The comparison is against the clause *as written*, not against its
/// canonical form, so `uses fs.read, fs.write` is corrected to `uses fs` rather
/// than quietly accepted. One effect set, one spelling, which is what lets
/// `wzi fmt` and `wzi fix` agree without `wzi fmt` knowing the effect forest.
/// `effects_erased` says whether any walk erased a function value's effects to
/// make its type fit. What the analysis knows is then an under-estimate, and an
/// under-estimate can only ever make a clause look too generous, which is
/// exactly what happened: `main` calling a closure that prints was told it
/// claims `io` and never uses it, and offered a fix that deletes a correct
/// clause. `missing-effect` stays, because an effect the analysis *did* find is
/// real; `dead-effect` cannot be trusted at all.
///
/// It arrives as an argument because it is a fact the walks produced. It used
/// to be recovered by searching the finished diagnostics for the code the walk
/// pushes: one pass reading another's prose to learn what it had computed.
pub(super) fn clauses(
    budget: &dyn Budget,
    world: &World,
    analysis: &EffectAnalysis,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    effects_erased: bool,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    let carriable = world.carriable_effects_in(budget)?;
    for index in 0..world.fns.len() {
        budget.work(1)?;
        let info = &world.fns[index];
        if has_hole(budget, tables_of(tables, info.module), info)? {
            continue;
        }
        let ground = &analysis.fns[index].ground;
        let actual = world.effects.canonical_in(budget, ground)?;
        let declared_set = world.effects.canonical_in(budget, &info.declared_effects)?;
        let diagnostic = verify_function(
            budget,
            world,
            info,
            ground,
            &actual,
            &declared_set,
            &carriable,
            effects_erased,
        )?;
        let diagnostic = diagnostic.try_continue(budget, |_| {
            actual.prepare_drop(&Controlled(budget))?;
            budget.poll()?;
            drop(actual);
            declared_set.prepare_drop(&Controlled(budget))?;
            budget.poll()?;
            drop(declared_set);
            Ok(())
        })?;
        let table = info.module.0 as usize - world::STD_MODULES;
        storage[table].publish_optional_diagnostic(
            budget,
            &mut tables[table].diagnostics,
            diagnostic,
        )?;
    }
    retire_names(budget, carriable)?;
    budget.poll()
}

/// Whether a function's body still has a hole in it.
pub(super) fn has_hole(
    budget: &dyn Budget,
    tables: &ModuleTables,
    info: &world::FnInfo,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    for hole in &tables.holes {
        budget.work(2)?;
        if info.span.start <= hole.span.start {
            budget.work(1)?;
            if hole.span.end <= info.span.end {
                return Ok(true);
            }
        }
    }
    budget.poll()?;
    Ok(false)
}

/// Holds each implementation's inferred authority under its requirement's
/// ceiling, where the conformance is declared: a call through the interface
/// is checked against the ceiling alone.
pub(super) fn ceilings(
    budget: &dyn Budget,
    world: &World,
    analysis: &EffectAnalysis,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    for conformance in &world.conformances {
        budget.work(1)?;
        let Some(interface) = conformance.interface else {
            continue;
        };
        let interface = world.interface_info(interface);
        for (requirement, implementation) in interface
            .requirements
            .iter()
            .zip(&conformance.implementations)
        {
            budget.work(1)?;
            let Some(implementation) = *implementation else {
                continue;
            };
            let info = world.fn_info(implementation);
            if has_hole(budget, tables_of(tables, info.module), info)? {
                continue;
            }
            let ground = &analysis.fns[implementation.0 as usize].ground;
            let missing = outside_ceiling(budget, world, &requirement.declared_effects, ground)?;
            budget.work(1)?;
            if missing.is_empty() {
                missing.prepare_drop(&Controlled(budget))?;
                budget.poll()?;
                drop(missing);
                continue;
            }
            let canonical = world.effects.canonical_in(budget, &missing)?;
            missing.prepare_drop(&Controlled(budget))?;
            budget.poll()?;
            drop(missing);
            let table = info.module.0 as usize - world::STD_MODULES;
            let prepared =
                storage[table].prepare_diagnostic(budget, &mut tables[table].diagnostics)?;
            let diagnostic = prepare_diagnostic(
                budget,
                Severity::Error,
                "ceiling-exceeded",
                info.name_span,
            )?
            .try_create(|| {
                let names = world.effects.render_in(budget, &canonical)?;
                let message = if requirement.declared_effects.is_empty() {
                    format_text(
                        budget,
                        format_args!(
                            "`{}` uses {names}, and `{}.{}` has no `uses` clause, so it admits none: every implementation stays under its requirement's ceiling",
                            info.name, interface.name, requirement.name
                        ),
                    )?
                } else {
                    format_text(
                        budget,
                        format_args!(
                            "`{}` uses {names}, outside the ceiling `{}.{}` declares: every implementation stays under its requirement's ceiling",
                            info.name, interface.name, requirement.name
                        ),
                    )?
                };
                retire_text(budget, names)?;
                Ok(message)
            })?;
            let diagnostic = diagnostic.try_continue(budget, |_| {
                canonical.prepare_drop(&Controlled(budget))?;
                budget.poll()?;
                drop(canonical);
                Ok(())
            })?;
            prepared.publish(diagnostic)?;
        }
    }
    budget.poll()
}

/// The authority in `ground` that no effect of `ceiling` covers.
pub(in crate::check) fn outside_ceiling(
    budget: &dyn Budget,
    world: &World,
    ceiling: &EffectSet,
    ground: &EffectSet,
) -> Result<EffectSet, CompilerError> {
    let mut missing = EffectSet::new_in(budget)?;
    let mut actuals = ground.iter();
    loop {
        budget.work(1)?;
        let Some(actual) = actuals.next() else { break };
        let mut covered = false;
        let mut ceilings = ceiling.iter();
        loop {
            budget.work(1)?;
            let Some(ceiling) = ceilings.next() else {
                break;
            };
            if world.effects.covers_with_budget(budget, ceiling, actual)? {
                covered = true;
                break;
            }
        }
        if !covered {
            missing.insert_in(budget, actual)?;
        }
    }
    Ok(missing)
}

#[expect(
    clippy::too_many_arguments,
    reason = "keeps each borrowed effect fact explicit at the diagnostic boundary"
)]
fn verify_function(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    ground: &EffectSet,
    actual: &EffectSet,
    declared_set: &EffectSet,
    carriable: &[&str],
    effects_erased: bool,
) -> Result<Transferred<Option<Diagnostic>>, CompilerError> {
    let producer = prepare_optional_diagnostic(budget)?;
    let declared = &info.declared_effects;
    producer.try_create(|| {
        let diagnostic = if info.is_pub {
            if !declared.equal_in(budget, declared_set)? {
                Some(public_canonical(budget, world, info, declared_set)?)
            } else {
                public_missing(budget, world, info, ground)?
            }
        } else if actual.equal_in(budget, declared)? {
            None
        } else {
            private_clause(
                budget,
                world,
                info,
                actual,
                declared_set,
                carriable,
                effects_erased,
            )?
        };
        Ok(diagnostic)
    })
}

fn public_canonical(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    declared: &EffectSet,
) -> Result<Transferred<Diagnostic>, CompilerError> {
    budget.nodes(1)?;
    Controlled(budget).prepay_retirement(1)?;
    let mut wanted = None;
    let diagnostic = prepare_diagnostic(
        budget,
        Severity::Error,
        "uncanonical-effects",
        info.uses_span.unwrap_or(info.span),
    )?
    .try_create(|| {
        let clause = world.effects.clause_in(budget, declared)?;
        let message = format_text(
            budget,
            format_args!(
                "`{}` spells its public authority ceiling the long way: write `{clause}`",
                info.name
            ),
        )?;
        wanted = Some(clause);
        Ok(message)
    })?;
    let wanted = wanted.expect("a prepared clause");
    diagnostic.try_continue(budget, |diagnostic| {
        budget.work(1)?;
        budget.poll()?;
        add_fixit(
            budget,
            diagnostic,
            info,
            &wanted,
            format_args!("write the one canonical ceiling, `{wanted}`"),
            Applicability::MachineApplicable,
        )?;
        retire_text(budget, wanted)
    })
}

fn public_missing(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    ground: &EffectSet,
) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
    let missing = outside_ceiling(budget, world, &info.declared_effects, ground)?;
    budget.work(1)?;
    if missing.is_empty() {
        missing.prepare_drop(&Controlled(budget))?;
        budget.poll()?;
        drop(missing);
        return Ok(None);
    }
    let canonical_missing = world.effects.canonical_in(budget, &missing)?;
    missing.prepare_drop(&Controlled(budget))?;
    budget.poll()?;
    drop(missing);
    let mut widened = info.declared_effects.copy_in(budget)?;
    widened.extend_in(budget, ground)?;
    let canonical_widened = world.effects.canonical_in(budget, &widened)?;
    widened.prepare_drop(&Controlled(budget))?;
    budget.poll()?;
    drop(widened);
    let diagnostic = prepare_diagnostic(
        budget,
        Severity::Error,
        "missing-effect",
        info.uses_span.unwrap_or(info.span),
    )?
    .try_create(|| {
        let names = world.effects.render_in(budget, &canonical_missing)?;
        let message = format_text(
            budget,
            format_args!(
                "`{}` uses {names} outside its declared public authority ceiling",
                info.name
            ),
        )?;
        retire_text(budget, names)?;
        Ok(message)
    })?;
    let diagnostic = diagnostic.try_continue(budget, |diagnostic| {
        let wanted = world.effects.clause_in(budget, &canonical_widened)?;
        add_fixit(
            budget,
            diagnostic,
            info,
            &wanted,
            format_args!("widen the ceiling without discarding its reserved headroom: `{wanted}`"),
            Applicability::MachineApplicable,
        )?;
        retire_text(budget, wanted)?;
        canonical_missing.prepare_drop(&Controlled(budget))?;
        canonical_widened.prepare_drop(&Controlled(budget))?;
        budget.poll()?;
        drop(canonical_missing);
        drop(canonical_widened);
        Ok(())
    })?;
    Ok(Some(diagnostic))
}

fn private_clause(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    actual: &EffectSet,
    declared: &EffectSet,
    carriable: &[&str],
    erased: bool,
) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
    let missing = difference(budget, world, actual, declared)?;
    let dead = difference(budget, world, declared, actual)?;
    budget.work(1)?;
    let kind = if missing.is_empty() {
        budget.work(1)?;
        if dead.is_empty() {
            Mismatch::Canonical
        } else {
            dead_kind(budget, &dead, carriable)?
        }
    } else {
        budget.work(1)?;
        if dead.is_empty() {
            Mismatch::Missing
        } else {
            Mismatch::Wrong
        }
    };
    budget.work(1)?;
    if kind == Mismatch::Dead && erased {
        budget.poll()?;
        retire_names(budget, missing)?;
        retire_names(budget, dead)?;
        budget.poll()?;
        return Ok(None);
    }
    let diagnostic = private_diagnostic(budget, world, info, actual, &missing, &dead, kind)?;
    diagnostic
        .try_continue(budget, |_| {
            budget.poll()?;
            retire_names(budget, missing)?;
            retire_names(budget, dead)?;
            budget.poll()
        })
        .map(Some)
}

fn add_fixit(
    budget: &dyn Budget,
    diagnostic: &mut Diagnostic,
    info: &world::FnInfo,
    wanted: &str,
    help: std::fmt::Arguments<'_>,
    applicability: Applicability,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    let mut edits = diagnostics::new_edits(budget)?;
    let mut edit_capacity = 0;
    budget.work(1)?;
    if wanted.is_empty() {
        diagnostics::push_edit(
            budget,
            &mut edits,
            &mut edit_capacity,
            edit_span(info),
            format_args!(""),
        )?;
    } else {
        diagnostics::push_edit(
            budget,
            &mut edits,
            &mut edit_capacity,
            edit_span(info),
            format_args!(" {wanted}"),
        )?;
    }
    diagnostics::push_fixit(budget, diagnostic, &mut 0, help, edits, applicability)
}

fn difference<'world>(
    budget: &dyn Budget,
    world: &'world World,
    left: &EffectSet,
    right: &EffectSet,
) -> Result<Vec<&'world str>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    Controlled(budget).prepay_retirement(1)?;
    let mut names = Vec::new();
    let mut capacity = 0;
    let mut ids = left.iter();
    loop {
        budget.work(1)?;
        let Some(id) = ids.next() else { break };
        if !right.contains_in(budget, id)? {
            budget.work(2)?;
            let required = names
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut names, &mut capacity, required)?;
            Controlled(budget).prepay_retirement(1)?;
            names.push(world.effects.path(id));
        }
    }
    budget.poll()?;
    Ok(names)
}

fn dead_kind(
    budget: &dyn Budget,
    dead: &[&str],
    carriable: &[&str],
) -> Result<Mismatch, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    Controlled(budget).prepay_retirement(1)?;
    let mut unreachable = Vec::new();
    let mut capacity = 0;
    for path in dead {
        budget.work(1)?;
        let mut reachable = false;
        for candidate in carriable {
            budget.work(1)?;
            if text_eq(budget, path, candidate)? {
                reachable = true;
                break;
            }
        }
        if !reachable {
            budget.work(1)?;
            let required = unreachable
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut unreachable, &mut capacity, required)?;
            Controlled(budget).prepay_retirement(1)?;
            unreachable.push(*path);
        }
    }
    budget.work(1)?;
    let result = if unreachable.len() == dead.len() {
        Mismatch::Unperformable
    } else {
        Mismatch::Dead
    };
    budget.poll()?;
    retire_names(budget, unreachable)?;
    Ok(result)
}

fn private_diagnostic(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    actual: &EffectSet,
    missing: &[&str],
    dead: &[&str],
    kind: Mismatch,
) -> Result<Transferred<Diagnostic>, CompilerError> {
    budget.work(1)?;
    let code = match kind {
        Mismatch::Canonical => "uncanonical-effects",
        Mismatch::Missing => "missing-effect",
        Mismatch::Dead => "dead-effect",
        Mismatch::Unperformable => "unperformable-effect",
        Mismatch::Wrong => "wrong-effects",
    };
    let diagnostic = prepare_diagnostic(
        budget,
        Severity::Error,
        code,
        info.uses_span.unwrap_or(info.span),
    )?
    .try_create(|| {
            budget.work(1)?;
            match kind {
                Mismatch::Canonical => {
                    let rendered = world.effects.render_in(budget, actual)?;
                    let message = format_text(
                        budget,
                        format_args!(
                            "`{}` spells its effects the long way: every effect under `{rendered}` applies",
                            info.name
                        ),
                    )?;
                    retire_text(budget, rendered)?;
                    Ok(message)
                }
                Mismatch::Missing => {
                    let names = join_names(budget, missing, ", ")?;
                    let message = format_text(
                        budget,
                        format_args!(
                            "`{}` uses {names} but its signature does not say so",
                            info.name
                        ),
                    )?;
                    retire_text(budget, names)?;
                    Ok(message)
                }
                Mismatch::Dead | Mismatch::Unperformable => {
                    let names = join_names(budget, dead, ", ")?;
                    budget.work(2)?;
                    let pronoun = if dead.len() == 1 { "it" } else { "them" };
                    let message = if kind == Mismatch::Unperformable {
                        format_text(
                            budget,
                            format_args!(
                                "nothing can perform {names} yet, so `{}` cannot use {pronoun}",
                                info.name
                            ),
                        )?
                    } else {
                        format_text(
                            budget,
                            format_args!("`{}` claims {names} but never uses {pronoun}", info.name),
                        )?
                    };
                    retire_text(budget, names)?;
                    Ok(message)
                }
                Mismatch::Wrong => {
                    let absent = join_names(budget, missing, ", ")?;
                    let unused = join_names(budget, dead, ", ")?;
                    let message = format_text(
                        budget,
                        format_args!("`{}` uses {absent} and does not use {unused}", info.name),
                    )?;
                    retire_text(budget, absent)?;
                    retire_text(budget, unused)?;
                    Ok(message)
                }
            }
        })?;
    diagnostic.try_continue(budget, |diagnostic| {
        let wanted = world.effects.clause_in(budget, actual)?;
        budget.work(1)?;
        if kind == Mismatch::Unperformable {
            add_fixit(
                budget,
                diagnostic,
                info,
                &wanted,
                format_args!(
                    "an effect reaches a function through a primitive, and every primitive is a builtin today: a declared effect waits on capability values (v0.3)"
                ),
                Applicability::MaybeIncorrect,
            )?;
        } else {
            budget.work(1)?;
            if wanted.is_empty() {
                add_fixit(
                    budget,
                    diagnostic,
                    info,
                    &wanted,
                    format_args!(
                        "drop the clause: a bare signature is a proof of authority freedom"
                    ),
                    Applicability::MachineApplicable,
                )?;
            } else {
                add_fixit(
                    budget,
                    diagnostic,
                    info,
                    &wanted,
                    format_args!("write `{wanted}`: `wzi fix` does this for you"),
                    Applicability::MachineApplicable,
                )?;
            }
        }
        retire_text(budget, wanted)
    })
}

fn edit_span(info: &world::FnInfo) -> Span {
    Span::new(
        info.sig_end,
        info.uses_span.map_or(info.sig_end, |span| span.end),
    )
}

#[cfg(test)]
mod tests;
