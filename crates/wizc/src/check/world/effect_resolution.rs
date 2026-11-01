use crate::ast;
use crate::check::effects::{self, EffectSet};
use crate::check::transaction::TransferredVec;
use crate::check::types::ModuleId;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::Diagnostic;

use super::materialize;
use super::resources::cleanup::PrepaidSequence;
use super::type_lowering::report_error;
use super::{DeterminismRequirement, World, builtin_determinism, builtin_effects};
use super::{STD_MODULES, dotted_text, joined_text};

impl World {
    pub fn carriable_effects(&self) -> Vec<&'static str> {
        ordinary(self.carriable_effects_with(&Ordinary))
    }

    pub(in crate::check) fn carriable_effects_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<&'static str>, CompilerError> {
        self.carriable_effects_with(&Controlled(budget))
    }

    /// Whether an effect belongs to a builtin deterministic scopes forbid.
    pub fn deterministically_forbidden(&self, path: &str) -> bool {
        ordinary(self.deterministically_forbidden_with(&Ordinary, path))
    }

    pub(in crate::check) fn deterministically_forbidden_in(
        &self,
        budget: &dyn Budget,
        path: &str,
    ) -> Result<bool, CompilerError> {
        self.deterministically_forbidden_with(&Controlled(budget), path)
    }

    /// A written `uses` clause, resolved against the declared effect forest.
    pub(super) fn resolve_uses_with(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        clause: Option<&ast::UsesClause>,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<EffectSet, CompilerError> {
        let mut set = EffectSet::new_with(meter)?;
        let Some(clause) = clause else { return Ok(set) };
        for path in &clause.effects {
            meter.work(1)?;
            let mut segments = materialize::vector(meter)?;
            let mut capacity = 0;
            meter.grow(&mut segments, &mut capacity, path.segments.len())?;
            for segment in &path.segments {
                segments.push(materialize::text_record(meter, &segment.text)?);
            }
            let text = dotted_text(meter, &segments)?;
            match self.resolve_effect_with(meter, module_id, &segments)? {
                Some(id) if !self.effects.visible_with(meter, id, module_id)? => {
                    let owner = self
                        .effects
                        .owner(id)
                        .map(|module| self.module(module).name.as_str())
                        .unwrap_or_default();
                    let declared_path = self.effects.path(id);
                    report_error(
                        meter,
                        diagnostics,
                        "private-effect",
                        path.span,
                        format_args!(
                            "effect `{text}` is private to module `{owner}`: mark it \
                             `pub effect {declared_path}` there to use it here"
                        ),
                    )?;
                }
                Some(id) => {
                    set.insert_with(meter, id)?;
                }
                None => report_error(
                    meter,
                    diagnostics,
                    "unknown-effect",
                    path.span,
                    format_args!(
                        "no effect `{text}` is declared: an effect is declared by the module \
                         that owns its primitives, with `effect {text}`"
                    ),
                )?,
            }
        }
        meter.poll()?;
        Ok(set)
    }

    pub fn resolve_effect(
        &self,
        module: ModuleId,
        segments: &[String],
    ) -> Option<effects::EffectId> {
        ordinary(self.resolve_effect_with(&Ordinary, module, segments))
    }

    fn carriable_effects_with<M: Producer>(
        &self,
        meter: &M,
    ) -> Result<Vec<&'static str>, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        let mut paths = PrepaidSequence::new_with(meter)?;
        let mut key_bytes = 0;
        for index in 0..self.builtins.len() {
            meter.work(1)?;
            let effects = builtin_effects(self.builtins[index].kind);
            for &path in effects {
                meter.work(1)?;
                meter.grow(&mut paths.values, &mut paths.capacity, 1)?;
                meter.prepay_retirement(1)?;
                key_bytes = meter.add(key_bytes, path.len())?;
                meter.poll()?;
                paths.values.push(path);
            }
        }
        meter.sort(paths.len(), key_bytes)?;
        meter.poll()?;
        paths.values.sort_unstable();
        meter.work(1)?;
        if !paths.is_empty() {
            let mut retained = 1;
            for index in 1..paths.len() {
                meter.work(2)?;
                if !meter.text_eq(paths.values[retained - 1], paths.values[index])? {
                    meter.work(3)?;
                    meter.poll()?;
                    paths.values.swap(retained, index);
                    retained += 1;
                }
            }
            meter.work(paths.len() - retained)?;
            meter.poll()?;
            paths.values.truncate(retained);
        }
        meter.poll()?;
        Ok(paths.into_inner())
    }

    fn deterministically_forbidden_with<M: Materializer>(
        &self,
        meter: &M,
        path: &str,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        for index in 0..self.builtins.len() {
            meter.work(2)?;
            let kind = self.builtins[index].kind;
            if builtin_determinism(kind) != DeterminismRequirement::Forbidden {
                continue;
            }
            let effects = builtin_effects(kind);
            for &owned in effects {
                meter.work(1)?;
                if meter.text_eq(path, owned)? || descendant(meter, path, owned)? {
                    meter.poll()?;
                    return Ok(true);
                }
            }
        }
        meter.poll()?;
        Ok(false)
    }

    fn resolve_effect_with<M: Producer>(
        &self,
        meter: &M,
        module: ModuleId,
        segments: &[String],
    ) -> Result<Option<effects::EffectId>, M::Error> {
        let text = dotted_text(meter, segments)?;
        if let Some(local) = self.effects.lookup_with(meter, Some(module), &text)? {
            return Ok(Some(local));
        }
        if let Some((binding, rest)) = segments.split_first()
            && !rest.is_empty()
        {
            meter.work(meter.add(binding.len(), 1)?)?;
            if let Some(target) = self.module(module).imports.get(binding) {
                let rest = dotted_text(meter, rest)?;
                if target.0 < STD_MODULES as u32 {
                    let std_path = joined_text(meter, &[&self.module(*target).name, ".", &rest])?;
                    if let Some(effect) = self.effects.lookup_with(meter, None, &std_path)? {
                        return Ok(Some(effect));
                    }
                } else if let Some(effect) =
                    self.effects.lookup_with(meter, Some(*target), &rest)?
                {
                    return Ok(Some(effect));
                }
            }
        }
        self.effects.lookup_with(meter, None, &text)
    }
}

fn descendant<M: Materializer>(meter: &M, path: &str, owned: &str) -> Result<bool, M::Error> {
    meter.work(1)?;
    let Some(prefix) = path.get(..owned.len()) else {
        return Ok(false);
    };
    if !meter.text_eq(prefix, owned)? {
        return Ok(false);
    }
    meter.work(2)?;
    Ok(path.as_bytes().get(owned.len()) == Some(&b'.'))
}

#[cfg(test)]
mod tests;
