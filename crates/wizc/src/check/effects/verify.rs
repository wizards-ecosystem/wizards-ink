use crate::ast;
use crate::check::components::sequence;
use crate::check::effects::{EffectId, EffectSet};
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::{
    self, Transferred, admit, prepare_diagnostic, prepare_optional_diagnostic,
};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::world::{self, World};
use crate::check::{CallTarget, ModuleTables, NameRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::diagnostics;
use crate::compiler_control::materialize::{format_text, reserve_next, text_eq};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use wizir::ids::{Close, ModuleId};
use wizir::span::Span;

use super::report::{join_names, retire_names, retire_text};
use super::{EffectAnalysis, tables_of};

#[derive(Clone, Copy)]
struct Clause<'clause> {
    budget: &'clause dyn Budget,
    world: &'clause World,
    info: &'clause world::FnInfo,
    function: usize,
    analysis: &'clause EffectAnalysis,
    tables: &'clause ModuleTables,
    actual: &'clause EffectSet,
    canonical_declared: &'clause EffectSet,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mismatch {
    Canonical,
    Missing,
    Dead,
    Unperformable,
    Wrong,
}

/// Private clauses describe the body exactly; public clauses are canonical ceilings and may reserve headroom.
pub(super) fn clauses(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    analysis: &EffectAnalysis,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    effects_erased: bool,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    let carriable = wizir::language::carriable_effects();
    for index in 0..world.fns.len() {
        budget.work(1)?;
        let info = &world.fns[index];
        if has_hole(budget, tables_of(tables, info.module), info)? {
            continue;
        }
        let wrapper = modules
            .get((info.module.0 as usize).wrapping_sub(wizir::language::std_modules()))
            .is_some_and(|(_, ast)| ast.is_wrapper_expr(info.body));
        if wrapper {
            continue;
        }
        let ground = &analysis.fns[index].ground;
        let actual = world.effects.canonical_in(budget, ground)?;
        let declared_set = world.effects.canonical_in(budget, &info.declared_effects)?;
        let diagnostic = verify_function(
            Clause {
                budget,
                world,
                info,
                function: index,
                analysis,
                tables: tables_of(tables, info.module),
                actual: &actual,
                canonical_declared: &declared_set,
            },
            ground,
            carriable,
            effects_erased || analysis.fns[index].unknown,
        )?;
        let diagnostic = diagnostic.try_continue(budget, |_| {
            discard_set(budget, actual)?;
            discard_set(budget, declared_set)
        })?;
        let table = info.module.0 as usize - wizir::language::std_modules();
        storage[table].publish_optional_diagnostic(
            budget,
            &mut tables[table].diagnostics,
            diagnostic,
        )?;
    }
    budget.poll()
}

/// Each implementation's inferred authority held under its requirement's ceiling, where the conformance is declared.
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
                discard_set(budget, missing)?;
                continue;
            }
            let canonical = world.effects.canonical_in(budget, &missing)?;
            discard_set(budget, missing)?;
            let table = info.module.0 as usize - wizir::language::std_modules();
            let prepared =
                storage[table].prepare_diagnostic(budget, &mut tables[table].diagnostics)?;
            let diagnostic =
                ceiling_diagnostic(budget, world, info, interface, requirement, canonical)?;
            prepared.publish(diagnostic)?;
        }
    }
    budget.poll()
}

/// The boundary primitives are what the wrappers of a `binding` or `component` call, and nothing written by hand may name them.
pub(super) fn reserved_primitives(
    budget: &dyn Budget,
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    let mut refusals: Vec<(ModuleId, Diagnostic)> = Vec::new();
    for (index, (_, ast)) in modules.iter().enumerate() {
        budget.work(1)?;
        let id = ModuleId((index + wizir::language::std_modules()) as u32);
        let names = tables[index]
            .name_resolutions
            .iter()
            .filter_map(|(expr, resolution)| match resolution {
                NameRes::Builtin(builtin) => Some((*expr, *builtin)),
                _ => None,
            });
        let calls = tables[index]
            .call_resolutions
            .iter()
            .filter_map(|(expr, call)| match call.target {
                CallTarget::Builtin(builtin) => Some((*expr, builtin)),
                _ => None,
            });
        for (expr, builtin) in names.chain(calls) {
            budget.work(1)?;
            let sig = world.builtin(builtin);
            if sig.written.wrapper_only && !ast.is_wrapper_expr(expr) {
                refusals.push((
                    id,
                    reserved(sig.written.kind, &sig.written.name, ast.expr(expr).span),
                ));
            }
        }
    }
    let count = refusals.len() as u64;
    budget.sort(count, count.saturating_mul(16))?;
    refusals
        .sort_by_key(|(module, diagnostic)| (module.0, diagnostic.span.start, diagnostic.span.end));
    refusals.dedup_by_key(|(module, diagnostic)| (*module, diagnostic.span));
    for (at, diagnostic) in refusals {
        let table = at.0 as usize - wizir::language::std_modules();
        let prepared = storage[table].prepare_diagnostic(budget, &mut tables[table].diagnostics)?;
        let message = format_text(budget, format_args!("{}", diagnostic.message))?;
        let diagnostic =
            prepare_diagnostic(budget, Severity::Error, diagnostic.code, diagnostic.span)?
                .try_create(|| Ok(message))?;
        prepared.publish(diagnostic)?;
    }
    budget.poll()
}

fn reserved(kind: wizir::builtin::Builtin, name: &str, span: wizir::span::Span) -> Diagnostic {
    let (code, declaration) = if matches!(
        kind,
        wizir::builtin::Builtin::NativeCall | wizir::builtin::Builtin::NativeTwin
    ) {
        ("native-primitive", "binding")
    } else {
        ("component-primitive", "component")
    };
    Diagnostic::error(
        code,
        span,
        format!(
            "`{name}` is what the wrappers of a `{declaration}` declaration call, and nothing written by hand may"
        ),
    )
}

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

fn verify_function(
    clause: Clause<'_>,
    ground: &EffectSet,
    carriable: &[&str],
    effects_erased: bool,
) -> Result<Transferred<Option<Diagnostic>>, CompilerError> {
    let Clause {
        budget,
        world,
        info,
        actual,
        canonical_declared: declared_set,
        ..
    } = clause;
    let producer = prepare_optional_diagnostic(budget)?;
    let declared = &info.declared_effects;
    producer.try_create(|| {
        let diagnostic = if info.public {
            if declared.equal_in(budget, declared_set)? {
                public_missing(clause, ground)?
            } else {
                Some(public_canonical(budget, world, info, declared_set)?)
            }
        // Against the clause as written, so a long spelling is corrected rather than accepted.
        } else if actual.equal_in(budget, declared)? {
            None
        } else {
            private_clause(clause, carriable, effects_erased)?
        };
        Ok(diagnostic)
    })
}

pub(super) fn discard_set(budget: &dyn Budget, set: EffectSet) -> Result<(), CompilerError> {
    set.prepare_drop(&Controlled(budget))?;
    budget.poll()?;
    drop(set);
    Ok(())
}

/// The authority in `ground` that no effect of `ceiling` covers.
pub(super) fn outside_ceiling(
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
        if !covered_by(budget, world, ceiling, actual)? {
            missing.insert_in(budget, actual)?;
        }
    }
    Ok(missing)
}

fn covered_by(
    budget: &dyn Budget,
    world: &World,
    ceiling: &EffectSet,
    actual: EffectId,
) -> Result<bool, CompilerError> {
    for allowed in ceiling.iter() {
        budget.work(1)?;
        if world.effects.covers_in(budget, allowed, actual)? {
            return Ok(true);
        }
    }
    budget.work(1)?;
    Ok(false)
}

fn ceiling_diagnostic(
    budget: &dyn Budget,
    world: &World,
    info: &world::FnInfo,
    interface: &world::InterfaceInfo,
    requirement: &world::RequirementInfo,
    canonical: EffectSet,
) -> Result<Transferred<Diagnostic>, CompilerError> {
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
    diagnostic.try_continue(budget, |_| discard_set(budget, canonical))
}

fn public_missing(
    clause: Clause<'_>,
    ground: &EffectSet,
) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
    let Clause {
        budget,
        world,
        info,
        ..
    } = clause;
    let missing = outside_ceiling(budget, world, &info.declared_effects, ground)?;
    budget.work(1)?;
    if missing.is_empty() {
        discard_set(budget, missing)?;
        return Ok(None);
    }
    let canonical_missing = world.effects.canonical_in(budget, &missing)?;
    discard_set(budget, missing)?;
    let mut widened = info.declared_effects.copy_in(budget)?;
    widened.extend_in(budget, ground)?;
    let canonical_widened = world.effects.canonical_in(budget, &widened)?;
    discard_set(budget, widened)?;
    let diagnostic = prepare_diagnostic(
        budget,
        Severity::Error,
        "missing-effect",
        info.uses_span.unwrap_or(info.span),
    )?
    .try_create(|| {
        let names = world.effects.render_in(budget, &canonical_missing)?;
        let message = missing_message(clause, &names)?;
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

fn private_clause(
    clause: Clause<'_>,
    carriable: &[&str],
    erased: bool,
) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
    let Clause {
        budget,
        world,
        actual,
        canonical_declared: declared,
        ..
    } = clause;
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
    // Erasure under-estimates the body: `dead-effect` cannot be trusted, while a found effect is real.
    if kind == Mismatch::Dead && erased {
        budget.poll()?;
        retire_names(budget, missing)?;
        retire_names(budget, dead)?;
        budget.poll()?;
        return Ok(None);
    }
    let diagnostic = private_diagnostic(clause, &missing, &dead, kind)?;
    diagnostic
        .try_continue(budget, |_| {
            budget.poll()?;
            retire_names(budget, missing)?;
            retire_names(budget, dead)?;
            budget.poll()
        })
        .map(Some)
}

pub(super) fn add_fixit(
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
            reserve_next(budget, &mut names, &mut capacity)?;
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
            reserve_next(budget, &mut unreachable, &mut capacity)?;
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
    clause: Clause<'_>,
    missing: &[&str],
    dead: &[&str],
    kind: Mismatch,
) -> Result<Transferred<Diagnostic>, CompilerError> {
    let Clause { budget, info, .. } = clause;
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
    .try_create(|| private_message(clause, missing, dead, kind))?;
    diagnostic.try_continue(budget, |diagnostic| private_fixit(clause, diagnostic, kind))
}

fn edit_span(info: &world::FnInfo) -> Span {
    Span::new(
        info.signature_end,
        info.uses_span.map_or(info.signature_end, |span| span.end),
    )
}

fn missing_message(clause: Clause<'_>, names: &str) -> Result<String, CompilerError> {
    let Clause {
        budget,
        info,
        world,
        ..
    } = clause;
    let function = &info.name;
    let reason = if info.public {
        "outside its declared public authority ceiling"
    } else {
        "but its signature does not say so"
    };
    let mut closed = None;
    let cause = (|| {
        for (slot, param) in info.params.iter().enumerate() {
            budget.work(1)?;
            let Some(resource) = world.resource_of(&param.ty) else {
                continue;
            };
            let resource = world.struct_info(resource);
            if param.read {
                continue;
            }
            let Some(effect) = missing_close_effect(clause, resource)? else {
                continue;
            };
            let slots = match &mut closed {
                Some(slots) => slots,
                empty => empty.insert(closed_parameters(clause)?),
            };
            if slots[slot] {
                return Ok(Some((slot, &resource.name, effect)));
            }
        }
        Ok(None)
    })();
    let Some((slot, ty, effect)) = retire::finish(budget, closed, cause)? else {
        return format_text(budget, format_args!("`{function}` uses {names} {reason}"));
    };
    let path = world.effects.path(effect);
    let when = if info.params[slot].inout {
        " on failure"
    } else {
        ""
    };
    format_text(
        budget,
        format_args!(
            "`{function}` uses {names} {reason}. Closing parameter {} (`{ty}`){when} uses `{path}`",
            slot + 1
        ),
    )
}

fn missing_close_effect(
    clause: Clause<'_>,
    resource: &world::StructInfo,
) -> Result<Option<EffectId>, CompilerError> {
    let Clause {
        budget,
        world,
        info,
        analysis,
        ..
    } = clause;
    let covered = |id| covered_by(budget, world, &info.declared_effects, id);
    match resource.close {
        Some(Close::Fn(close)) if close.0 as usize != clause.function => {
            for effect in analysis.fns[close.0 as usize].ground.iter() {
                budget.work(1)?;
                if !covered(effect)? {
                    return Ok(Some(effect));
                }
            }
        }
        Some(Close::Builtin(close)) => {
            let mut first = None;
            for path in &world.builtin(close).written.effects {
                budget.work(1)?;
                if let Some(id) = world.effects.lookup_in(budget, path)?
                    && !covered(id)?
                {
                    first = Some(first.map_or(id, |other: EffectId| other.min(id)));
                }
            }
            return Ok(first);
        }
        _ => {}
    }
    Ok(None)
}

fn closed_parameters(clause: Clause<'_>) -> Result<Vec<bool>, CompilerError> {
    let Clause {
        budget,
        info,
        tables,
        ..
    } = clause;
    let mut closed = sequence(budget, info.params.len())?;
    for _ in &info.params {
        budget.nodes(1)?;
        closed.push(admit(budget, 1, || false)?);
    }
    for ((owner, _), drops) in tables.drops.iter().chain(&tables.unwind_drops) {
        budget.work(1)?;
        if *owner == info.body {
            for drop in drops {
                budget.work(1)?;
                if let Some(found) = closed.get_mut(drop.slot as usize) {
                    *found = true;
                }
            }
        }
    }
    Ok(closed)
}

fn private_message(
    clause: Clause<'_>,
    missing: &[&str],
    dead: &[&str],
    kind: Mismatch,
) -> Result<String, CompilerError> {
    let Clause {
        budget,
        world,
        info,
        actual,
        ..
    } = clause;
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
            let message = missing_message(clause, &names)?;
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
}

fn private_fixit(
    clause: Clause<'_>,
    diagnostic: &mut Diagnostic,
    kind: Mismatch,
) -> Result<(), CompilerError> {
    let Clause {
        budget,
        world,
        info,
        actual,
        ..
    } = clause;
    let wanted = world.effects.clause_in(budget, actual)?;
    budget.work(1)?;
    if kind == Mismatch::Unperformable {
        add_fixit(
            budget,
            diagnostic,
            info,
            &wanted,
            format_args!(
                "an effect reaches a function through a primitive, and every primitive is a builtin today: nothing in Wizzy source performs a declared effect yet"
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
                format_args!("drop the clause: a bare signature is a proof of authority freedom"),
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
}
