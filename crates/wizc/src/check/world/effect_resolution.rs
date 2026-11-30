use crate::ast;
use crate::check::effects::{self, EffectSet};
use crate::check::transaction::TransferredVec;
use crate::check::types::ModuleId;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;

use super::materialize;
use super::resources::cleanup::PrepaidSequence;
use super::type_lowering::report_error;
use super::{STD_MODULES, dotted_text, joined_text};
use super::{World, builtin_effects};

impl World {
    pub(in crate::check) fn carriable_effects_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<&'static str>, CompilerError> {
        self.carriable_effects_with(&Controlled(budget))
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
            let segments = path_segments(meter, path)?;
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

    /// The `uses` rows of a foreign declaration's members: each names a declared, visible effect.
    pub(super) fn check_foreign_uses(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        members: &[ast::ForeignMember],
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        for member in members {
            meter.work(1)?;
            let uses =
                self.resolve_uses_with(meter, module_id, member.uses.as_ref(), diagnostics)?;
            uses.prepare_drop(meter)?;
            drop(uses);
            self.check_foreign_uses(meter, module_id, &member.methods, diagnostics)?;
        }
        meter.poll()
    }

    /// The effect a written `uses` path names in `module`, resolved as every signature's is.
    pub(in crate::check) fn resolve_effect_path_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        path: &ast::EffectPath,
    ) -> Result<Option<effects::EffectId>, CompilerError> {
        let meter = Controlled(budget);
        let segments = path_segments(&meter, path)?;
        self.resolve_effect_with(&meter, module, &segments)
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

fn path_segments<M: Producer>(meter: &M, path: &ast::EffectPath) -> Result<Vec<String>, M::Error> {
    let mut segments = materialize::vector(meter)?;
    let mut capacity = 0;
    meter.grow(&mut segments, &mut capacity, path.segments.len())?;
    for segment in &path.segments {
        segments.push(materialize::text_record(meter, &segment.text)?);
    }
    Ok(segments)
}
