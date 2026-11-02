use crate::ast::{PatId, PatKind};
use crate::check::PatRes;
use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::numeric::Exact;

use super::{Constructor, Context, Pattern, PatternId, Segment, Workspace};

#[derive(Clone, Copy)]
pub(super) enum Normalize<'ctor> {
    Enter(PatId),
    Ctor {
        ctor: Constructor<'ctor>,
        arity: usize,
        fields: Segment,
        values_start: usize,
    },
    Or {
        values_start: usize,
    },
}

impl<'world> Context<'world> {
    pub(super) fn marked(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        pat: PatId,
    ) -> Result<bool, CompilerError> {
        debug_assert!(workspace.mark_pending.values.is_empty());
        workspace.mark_pending.push_shallow(budget, || pat)?;
        while let Some(pat) = workspace.mark_pending.pop_transferred(budget)? {
            budget.work(1)?;
            budget.poll()?;
            let mut found = false;
            match &self.ast.pat(*pat.as_ref()).kind {
                PatKind::Missing(_) => found = true,
                // A tuple pattern holds a resolution only where the checker rejected it.
                PatKind::Tuple(_) if self.pat_resolutions.contains_key(pat.as_ref()) => {
                    found = true;
                }
                PatKind::Tuple(elements) | PatKind::Or(elements) => {
                    for &child in elements.iter().rev() {
                        workspace.mark_pending.push_shallow(budget, || child)?;
                    }
                }
                // A path the checker could not resolve was reported where it is written.
                PatKind::Path { .. } if !self.pat_resolutions.contains_key(pat.as_ref()) => {
                    found = true;
                }
                PatKind::Path {
                    args: Some(args), ..
                } => {
                    for argument in args.args.iter().rev() {
                        let child = argument.pat;
                        workspace.mark_pending.push_shallow(budget, || child)?;
                    }
                }
                _ => {}
            }
            pat.finish_in(budget, Ok(()))?;
            if found {
                workspace.mark_pending.clear_shallow(budget)?;
                return Ok(true);
            }
        }
        budget.poll()?;
        Ok(false)
    }

    pub(super) fn normalize(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        pat: PatId,
    ) -> Result<PatternId, CompilerError> {
        debug_assert!(workspace.normalize_pending.values.is_empty());
        debug_assert!(workspace.normalize_values.values.is_empty());
        debug_assert!(workspace.normalize_fields.values.is_empty());
        workspace
            .normalize_pending
            .push_shallow(budget, || Normalize::Enter(pat))?;
        while let Some(step) = workspace.normalize_pending.pop_transferred(budget)? {
            budget.work(1)?;
            budget.poll()?;
            let result = self.normalize_step(budget, workspace, step.as_ref());
            step.finish_in(budget, result)?;
        }
        if workspace.normalize_values.values.len() != 1 {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let normalized = workspace.normalize_values.values[0];
        workspace.normalize_values.clear_shallow(budget)?;
        debug_assert!(workspace.normalize_fields.values.is_empty());
        budget.poll()?;
        Ok(normalized)
    }

    fn normalize_step(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        step: &Normalize<'world>,
    ) -> Result<(), CompilerError> {
        match step {
            Normalize::Enter(pat) => self.normalize_enter(budget, workspace, *pat),
            Normalize::Ctor {
                ctor,
                arity,
                fields,
                values_start,
            } => {
                let edges_start = workspace.pattern_edges.values.len();
                let wild = workspace.wild(budget)?;
                for _ in 0..*arity {
                    workspace.pattern_edges.push_shallow(budget, || wild)?;
                }
                for offset in 0..fields.len {
                    budget.work(1)?;
                    let (index, _) = workspace.normalize_fields.values[fields.start + offset];
                    let value = workspace.normalize_values.values[values_start + offset];
                    let target = edges_start
                        .checked_add(index as usize)
                        .ok_or_else(|| budget.overflow_error())?;
                    if target >= workspace.pattern_edges.values.len() {
                        return Err(budget.stop_error(CompilerError::Invalidated));
                    }
                    budget.work(1)?;
                    budget.poll()?;
                    workspace.pattern_edges.values[target] = value;
                }
                let args = Segment {
                    start: edges_start,
                    len: *arity,
                };
                workspace
                    .normalize_values
                    .truncate_shallow(budget, *values_start)?;
                workspace
                    .normalize_fields
                    .truncate_shallow(budget, fields.start)?;
                let pattern = workspace
                    .patterns
                    .push_shallow(budget, || Pattern::Ctor(*ctor, args))?;
                workspace
                    .normalize_values
                    .push_shallow(budget, || pattern)?;
                Ok(())
            }
            Normalize::Or { values_start } => {
                let edges_start = workspace.pattern_edges.values.len();
                let count = workspace
                    .normalize_values
                    .values
                    .len()
                    .checked_sub(*values_start)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                for offset in 0..count {
                    budget.work(1)?;
                    let value = workspace.normalize_values.values[values_start + offset];
                    workspace.pattern_edges.push_shallow(budget, || value)?;
                }
                workspace
                    .normalize_values
                    .truncate_shallow(budget, *values_start)?;
                let alternatives = Segment {
                    start: edges_start,
                    len: count,
                };
                let pattern = workspace
                    .patterns
                    .push_shallow(budget, || Pattern::Or(alternatives))?;
                workspace
                    .normalize_values
                    .push_shallow(budget, || pattern)?;
                Ok(())
            }
        }
    }

    fn normalize_enter(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        pat: PatId,
    ) -> Result<(), CompilerError> {
        match &self.ast.pat(pat).kind {
            PatKind::Missing(_) | PatKind::Wildcard(_) => workspace.push_wild(budget),
            PatKind::LitInt(value) => {
                workspace.push_leaf(budget, Constructor::Range(*value, *value))
            }
            PatKind::LitBool(value) => workspace.push_leaf(budget, Constructor::Bool(*value)),
            PatKind::LitStr(value) => workspace.push_leaf(budget, Constructor::Str(value.as_str())),
            PatKind::Range { lo, hi, inclusive } => {
                let range = match (*inclusive, hi.pred()) {
                    (true, _) => (*lo, *hi),
                    (false, Some(last)) => (*lo, last),
                    (false, None) => (Exact::new(false, 1), Exact::new(false, 0)),
                };
                workspace.undecided |= range.0 > range.1;
                workspace.push_leaf(budget, Constructor::Range(range.0, range.1))
            }
            PatKind::Tuple(elements) => {
                let start = workspace.normalize_fields.values.len();
                for (index, &child) in elements.iter().enumerate() {
                    let index = u32::try_from(index).map_err(|_| budget.overflow_error())?;
                    workspace
                        .normalize_fields
                        .push_shallow(budget, || (index, child))?;
                }
                let fields = workspace.normalize_fields.segment_from(budget, start)?;
                workspace.schedule_ctor(budget, Constructor::Product, elements.len(), fields)
            }
            PatKind::Or(alternatives) => {
                let values_start = workspace.normalize_values.values.len();
                workspace
                    .normalize_pending
                    .push_shallow(budget, || Normalize::Or { values_start })?;
                for &alternative in alternatives.iter().rev() {
                    workspace
                        .normalize_pending
                        .push_shallow(budget, || Normalize::Enter(alternative))?;
                }
                Ok(())
            }
            PatKind::Path { .. } => self.normalize_path(budget, workspace, pat),
        }
    }

    fn normalize_path(
        &self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'world>,
        pat: PatId,
    ) -> Result<(), CompilerError> {
        budget.lookup(4)?;
        budget.poll()?;
        match self.pat_resolutions.get(&pat) {
            Some(PatRes::Binding(_)) | None => workspace.push_wild(budget),
            Some(PatRes::Variant {
                enumeration,
                variant,
                fields,
            }) => {
                let arity = self.world.enum_info(*enumeration).variants[*variant as usize]
                    .1
                    .len();
                let fields = workspace.push_resolved_fields(budget, fields)?;
                workspace.schedule_ctor(budget, Constructor::Variant(*variant), arity, fields)
            }
            Some(PatRes::Struct { id, fields }) => {
                let fields = workspace.push_resolved_fields(budget, fields)?;
                workspace.schedule_ctor(
                    budget,
                    Constructor::Product,
                    self.world.struct_info(*id).fields.len(),
                    fields,
                )
            }
        }
    }
}

impl<'world> Workspace<'world> {
    fn push_wild(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let pattern = self.wild(budget)?;
        self.normalize_values.push_shallow(budget, || pattern)?;
        Ok(())
    }

    fn push_leaf(
        &mut self,
        budget: &dyn Budget,
        ctor: Constructor<'world>,
    ) -> Result<(), CompilerError> {
        let fields = Segment {
            start: self.pattern_edges.values.len(),
            len: 0,
        };
        let pattern = self
            .patterns
            .push_shallow(budget, || Pattern::Ctor(ctor, fields))?;
        self.normalize_values.push_shallow(budget, || pattern)?;
        Ok(())
    }

    fn schedule_ctor(
        &mut self,
        budget: &dyn Budget,
        ctor: Constructor<'world>,
        arity: usize,
        fields: Segment,
    ) -> Result<(), CompilerError> {
        let values_start = self.normalize_values.values.len();
        self.normalize_pending
            .push_shallow(budget, || Normalize::Ctor {
                ctor,
                arity,
                fields,
                values_start,
            })?;
        for offset in (0..fields.len).rev() {
            let child = self.normalize_fields.values[fields.start + offset].1;
            self.normalize_pending
                .push_shallow(budget, || Normalize::Enter(child))?;
        }
        budget.poll()
    }

    fn push_resolved_fields(
        &mut self,
        budget: &dyn Budget,
        fields: &[(u32, PatId)],
    ) -> Result<Segment, CompilerError> {
        let start = self.normalize_fields.values.len();
        for &(index, child) in fields {
            self.normalize_fields
                .push_shallow(budget, || (index, child))?;
        }
        self.normalize_fields.segment_from(budget, start)
    }
}

retire::scalars!(Normalize<'_>);

#[cfg(test)]
mod tests;
