use crate::api::retirement::retire_text_collection;
use crate::api::{CallableFacts, CaptureOrigin, EvidenceFact, module_id};
use crate::ast;
use crate::check::effects::BehaviorFacet;
use crate::check::types::{FnId, Row, Ty};
use crate::check::world::ValueDef;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, format_prepaid_text, push_admitting_shell, text_eq,
    u64_len,
};

use super::texts::{add_len, copy_selected_texts, copy_sorted_texts};
use super::{Projection, push_node};

impl Projection<'_, '_> {
    pub(super) fn expression_callable(
        &self,
        index: usize,
        expression: ast::ExprId,
        offset: u32,
    ) -> Result<Option<CallableFacts>, CompilerError> {
        let meter = self.meter();
        let tables = &self.view.checked.module_tables[index];
        meter.lookup(4)?;
        if let Some(ty) = tables.expr_tys.get(&expression)
            && !matches!(ty, Ty::Error)
        {
            return self.type_callable(ty);
        }
        let module = &self.view.modules[index].lowered.module;
        if let ast::ExprKind::Name(name) = &module.expr(expression).kind {
            let world = &self.view.checked.world;
            meter.lookup(u64_len(meter, name.len())?)?;
            let local = world.module(module_id(index)).values.get(name);
            meter.lookup(u64_len(meter, name.len())?)?;
            let prelude = world.prelude_values.get(name);
            meter.lookup(u64_len(meter, name.len())?)?;
            if matches!(
                local.or(prelude),
                Some(ValueDef::Fns(_) | ValueDef::Builtins(_))
            ) || world.prelude_fns.contains_key(name)
            {
                return self.empty_callable(true, None).map(Some);
            }
        }
        for candidate in &module.exprs {
            meter.work(1)?;
            let span = match &candidate.kind {
                ast::ExprKind::Call { callee, .. } => module.expr(*callee).span,
                ast::ExprKind::MethodCall { name, .. } => name.span,
                _ => continue,
            };
            if span.start <= offset && offset <= span.end {
                return self.empty_callable(true, None).map(Some);
            }
        }
        Ok(None)
    }

    pub(super) fn empty_callable(
        &self,
        unknown: bool,
        declared: Option<Vec<String>>,
    ) -> Result<CallableFacts, CompilerError> {
        admit_aggregate_owner(self.meter())?;
        Ok(CallableFacts {
            inferred: Vec::new(),
            declared,
            behavior: Vec::new(),
            unknown,
            origins: Vec::new(),
            reserved: Vec::new(),
            forwards: Vec::new(),
            cleanup_forwards: Vec::new(),
            evidence: Vec::new(),
            row: None,
        })
    }

    /// A function value's row bounds a call; what it holds and captured is unknown.
    pub(super) fn type_callable(&self, ty: &Ty) -> Result<Option<CallableFacts>, CompilerError> {
        let meter = self.meter();
        meter.work(1)?;
        let Ty::Fn(_, _, row) = ty else {
            return Ok(None);
        };
        let world = &self.view.checked.world;
        let (declared, rule) = match row {
            Row::Forwarded => (
                None,
                copy_prepaid_text(
                    meter,
                    "a bare parameter: a call does whatever the function it is passed does",
                )?,
            ),
            Row::Var(_) => (
                None,
                copy_prepaid_text(
                    meter,
                    "inferred: a call does whatever the function values that reach it do",
                )?,
            ),
            Row::Uses(row) if row.is_free() => (
                Some(Vec::new()),
                copy_prepaid_text(
                    meter,
                    "authority-free: a bare function type outside a parameter has the empty row",
                )?,
            ),
            Row::Uses(row) => {
                let declared = copy_sorted_texts(
                    meter,
                    row.effects().iter().map(|&id| world.effects.path(id)),
                )?;
                let rule = copy_prepaid_text(
                    meter,
                    "written: a call exercises at most the row's authority",
                )?;
                (Some(declared), rule)
            }
        };
        let mut facts = self.empty_callable(true, declared)?;
        facts.row = Some(rule);
        Ok(Some(facts))
    }

    pub(super) fn builtin_facts(
        &self,
        id: crate::check::types::BuiltinId,
    ) -> Result<CallableFacts, CompilerError> {
        use crate::check::world::{builtin_behavior, builtin_cleanup_params, builtin_effects};

        let meter = self.meter();
        let world = &self.view.checked.world;
        meter.work(1)?;
        let kind = world.builtin(id).kind;
        let mut facts = self.empty_callable(false, None)?;
        facts.inferred = copy_sorted_texts(meter, builtin_effects(kind).iter().copied())?;
        let behavior = builtin_behavior(kind);
        facts.behavior = copy_sorted_texts(
            meter,
            [
                (behavior.state, "state"),
                (behavior.suspend, "suspend"),
                (behavior.nondeterministic, "nondeterministic"),
                (behavior.terminate, "terminate"),
                (behavior.nonportable, "nonportable"),
            ]
            .into_iter()
            .filter_map(|(enabled, name)| enabled.then_some(name)),
        )?;
        let mut origins_capacity = 0;
        for path in &facts.inferred {
            meter.work(1)?;
            let effect = world
                .effects
                .lookup_in(meter, path)?
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let module = world
                .effects
                .owner(effect)
                .map_or("std", |owner| world.module(owner).name.as_str());
            admit_aggregate_owner(meter)?;
            let origin = CaptureOrigin {
                module: copy_prepaid_text(meter, module)?,
                effect: copy_prepaid_text(meter, world.effects.path(effect))?,
                provenance: copy_prepaid_text(meter, "ambient")?,
            };
            push_admitting_shell(meter, &mut facts.origins, &mut origins_capacity, origin)?;
        }
        let mut cleanup_capacity = 0;
        for parameter in builtin_cleanup_params(kind) {
            meter.work(1)?;
            let name = format_prepaid_text(meter, format_args!("T{parameter}"))?;
            push_node(
                meter,
                &mut facts.cleanup_forwards,
                &mut cleanup_capacity,
                name,
            )?;
        }
        meter.poll()?;
        Ok(facts)
    }

    pub(in crate::api) fn function_facts(&self, id: FnId) -> Result<CallableFacts, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let index = id.0 as usize;
        meter.work(1)?;
        let info = world
            .fns
            .get(index)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let found = self
            .view
            .checked
            .effects
            .fns
            .get(index)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        self.summary_facts(found, Some(info))
    }

    pub(super) fn summary_facts(
        &self,
        found: &crate::check::effects::FnEffects,
        info: Option<&crate::check::world::FnInfo>,
    ) -> Result<CallableFacts, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let canonical = world.effects.canonical_in(meter, &found.ground)?;
        let inferred = self.render_effects(&canonical)?;
        canonical.retire_in(meter)?;
        let declared = match info {
            Some(info) => self.render_effects(&info.declared_effects)?,
            None => Vec::new(),
        };
        let behavior = copy_sorted_texts(
            meter,
            found
                .facets
                .iter()
                .filter(|facet| **facet != BehaviorFacet::Allocate)
                .map(|facet| facet.name()),
        )?;
        let mut origins = Vec::new();
        let mut origins_capacity = 0;
        let mut origin_key_bytes = 0u64;
        for origin in &found.origins {
            meter.work(1)?;
            let module = world
                .effects
                .owner(origin.effect)
                .map_or("std", |owner| world.module(owner).name.as_str());
            let effect = world.effects.path(origin.effect);
            let provenance = origin.provenance.name();
            add_len(meter, &mut origin_key_bytes, module.len())?;
            add_len(meter, &mut origin_key_bytes, effect.len())?;
            add_len(meter, &mut origin_key_bytes, provenance.len())?;
            admit_aggregate_owner(meter)?;
            let row = CaptureOrigin {
                module: copy_prepaid_text(meter, module)?,
                effect: copy_prepaid_text(meter, effect)?,
                provenance: copy_prepaid_text(meter, provenance)?,
            };
            push_admitting_shell(meter, &mut origins, &mut origins_capacity, row)?;
        }
        meter.sort(u64_len(meter, origins.len())?, origin_key_bytes)?;
        origins.sort_by(|left, right| {
            (&left.module, &left.effect, &left.provenance).cmp(&(
                &right.module,
                &right.effect,
                &right.provenance,
            ))
        });
        let reserved = difference_texts(meter, &declared, &inferred)?;
        let mut forwards = Vec::new();
        let mut forwards_capacity = 0;
        for parameter in &found.params {
            meter.work(1)?;
            let Some(parameter) = info.and_then(|info| info.params.get(*parameter as usize)) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            meter.work(1)?;
            let Some(label) = parameter.label.as_deref() else {
                continue;
            };
            let label = copy_prepaid_text(meter, label)?;
            push_node(meter, &mut forwards, &mut forwards_capacity, label)?;
        }
        let mut cleanup_forwards = Vec::new();
        let mut cleanup_capacity = 0;
        for parameter in &found.cleanup_params {
            meter.work(1)?;
            let Some(name) = info.and_then(|info| info.generic_names.get(*parameter as usize))
            else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let name = copy_prepaid_text(meter, name)?;
            push_node(meter, &mut cleanup_forwards, &mut cleanup_capacity, name)?;
        }
        let declared = if info.is_some_and(|info| info.uses_span.is_some()) {
            Some(declared)
        } else {
            retire_text_collection(meter, &declared)?;
            None
        };
        let evidence = self.evidence_facts(found)?;
        admit_aggregate_owner(meter)?;
        Ok(CallableFacts {
            inferred,
            declared,
            behavior,
            unknown: found.unknown,
            origins,
            reserved,
            forwards,
            cleanup_forwards,
            evidence,
            row: None,
        })
    }

    fn evidence_facts(
        &self,
        found: &crate::check::effects::FnEffects,
    ) -> Result<Vec<EvidenceFact>, CompilerError> {
        let meter = self.meter();
        let mut facts = Vec::new();
        let mut capacity = 0;
        for entry in &found.evidence {
            meter.work(1)?;
            let via = entry.via;
            let item = self
                .view
                .modules
                .get(via.module as usize - crate::check::world::STD_MODULES)
                .and_then(|module| module.lowered.module.items.get(via.item as usize));
            let Some(ast::Item::Foreign(def)) = item else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let Some(member) = def.members.get(via.member as usize) else {
                let cleanup = (via.member as usize)
                    .checked_sub(def.members.len())
                    .and_then(|at| {
                        def.clauses
                            .iter()
                            .filter(|clause| clause.key.text == "resource")
                            .nth(at)
                    })
                    .and_then(|clause| clause.words.first());
                let Some(resource) = cleanup else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                admit_aggregate_owner(meter)?;
                let fact = EvidenceFact {
                    class: copy_prepaid_text(meter, entry.class.name())?,
                    via: format_prepaid_text(
                        meter,
                        format_args!("binding {}.{}.close", def.name.text, resource.text),
                    )?,
                };
                push_admitting_shell(meter, &mut facts, &mut capacity, fact)?;
                continue;
            };
            let method = match via.method {
                Some(index) => match member.methods.get(index as usize) {
                    Some(method) => Some(method),
                    None => return Err(meter.stop_error(CompilerError::Invalidated)),
                },
                None => None,
            };
            let kind = match def.kind {
                ast::ForeignKind::Binding => "binding",
                ast::ForeignKind::Component => "component",
            };
            admit_aggregate_owner(meter)?;
            let fact = EvidenceFact {
                class: copy_prepaid_text(meter, entry.class.name())?,
                via: match method {
                    Some(method) => format_prepaid_text(
                        meter,
                        format_args!(
                            "{kind} {}.{}.{}",
                            def.name.text, member.name.text, method.name.text
                        ),
                    )?,
                    None => format_prepaid_text(
                        meter,
                        format_args!("{kind} {}.{}", def.name.text, member.name.text),
                    )?,
                },
            };
            push_admitting_shell(meter, &mut facts, &mut capacity, fact)?;
        }
        Ok(facts)
    }
}

pub(super) fn copy_callable_facts(
    budget: &dyn Budget,
    facts: &CallableFacts,
) -> Result<CallableFacts, CompilerError> {
    admit_aggregate_owner(budget)?;
    let inferred = copy_selected_texts(budget, facts.inferred.iter().map(String::as_str))?;
    let declared = facts
        .declared
        .as_ref()
        .map(|names| copy_selected_texts(budget, names.iter().map(String::as_str)))
        .transpose()?;
    let behavior = copy_selected_texts(budget, facts.behavior.iter().map(String::as_str))?;
    let mut origins = Vec::new();
    let mut capacity = 0;
    for origin in &facts.origins {
        budget.work(1)?;
        admit_aggregate_owner(budget)?;
        let copied = CaptureOrigin {
            module: copy_prepaid_text(budget, &origin.module)?,
            effect: copy_prepaid_text(budget, &origin.effect)?,
            provenance: copy_prepaid_text(budget, &origin.provenance)?,
        };
        push_admitting_shell(budget, &mut origins, &mut capacity, copied)?;
    }
    let mut evidence = Vec::new();
    let mut evidence_capacity = 0;
    for fact in &facts.evidence {
        budget.work(1)?;
        admit_aggregate_owner(budget)?;
        let copied = EvidenceFact {
            class: copy_prepaid_text(budget, &fact.class)?,
            via: copy_prepaid_text(budget, &fact.via)?,
        };
        push_admitting_shell(budget, &mut evidence, &mut evidence_capacity, copied)?;
    }
    Ok(CallableFacts {
        inferred,
        declared,
        behavior,
        unknown: facts.unknown,
        origins,
        evidence,
        reserved: copy_selected_texts(budget, facts.reserved.iter().map(String::as_str))?,
        forwards: copy_selected_texts(budget, facts.forwards.iter().map(String::as_str))?,
        cleanup_forwards: copy_selected_texts(
            budget,
            facts.cleanup_forwards.iter().map(String::as_str),
        )?,
        row: match &facts.row {
            Some(row) => Some(copy_prepaid_text(budget, row)?),
            None => None,
        },
    })
}

fn difference_texts(
    budget: &dyn Budget,
    left: &[String],
    right: &[String],
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for value in left {
        budget.work(1)?;
        let mut present = false;
        for candidate in right {
            budget.work(1)?;
            if text_eq(budget, value, candidate)? {
                present = true;
                break;
            }
        }
        if !present {
            let value = copy_prepaid_text(budget, value)?;
            push_node(budget, &mut output, &mut capacity, value)?;
        }
    }
    budget.poll()?;
    Ok(output)
}
