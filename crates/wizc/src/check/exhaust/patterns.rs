use crate::ast::{PatId, PatKind};
use crate::check::PatRes;
use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::numeric::Exact;

use super::{Context, DCtor, DPat, PatternId, Segment, Workspace};

#[derive(Clone, Copy)]
pub(super) enum Normalize<'ctor> {
    Enter(PatId),
    Ctor {
        ctor: DCtor<'ctor>,
        arity: usize,
        fields: Segment,
        values_start: usize,
    },
    Or {
        values_start: usize,
    },
}

impl retire::Retirement for Normalize<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl<'world> Context<'world> {
    pub(super) fn marked(
        &self,
        workspace: &mut Workspace<'world>,
        pat: PatId,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        debug_assert!(workspace.mark_pending.values.is_empty());
        workspace.mark_pending.push_shallow(budget, || pat)?;
        while let Some(pat) = workspace.mark_pending.pop_transferred(budget)? {
            budget.work(1)?;
            budget.poll()?;
            let mut found = false;
            let result = match &self.ast.pat(*pat.as_ref()).kind {
                PatKind::Missing(_) => {
                    found = true;
                    Ok(())
                }
                PatKind::Tuple(elements) | PatKind::Or(elements) => {
                    for &child in elements.iter().rev() {
                        workspace.mark_pending.push_shallow(budget, || child)?;
                    }
                    Ok(())
                }
                // A path the checker could not resolve was reported where it is written.
                PatKind::Path { .. } if !self.pat_resolutions.contains_key(pat.as_ref()) => {
                    found = true;
                    Ok(())
                }
                PatKind::Path { args, .. } => {
                    if let Some(args) = args {
                        for argument in args.args.iter().rev() {
                            let child = argument.pat;
                            workspace.mark_pending.push_shallow(budget, || child)?;
                        }
                    }
                    Ok(())
                }
                _ => Ok(()),
            };
            pat.finish_in(budget, result)?;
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
        workspace: &mut Workspace<'world>,
        pat: PatId,
        budget: &dyn Budget,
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
            let result = self.normalize_step(workspace, step.as_ref(), budget);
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
        workspace: &mut Workspace<'world>,
        step: &Normalize<'world>,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        match step {
            Normalize::Enter(pat) => self.normalize_enter(workspace, *pat, budget),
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
                    .push_shallow(budget, || DPat::Ctor(*ctor, args))?;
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
                    .push_shallow(budget, || DPat::Or(alternatives))?;
                workspace
                    .normalize_values
                    .push_shallow(budget, || pattern)?;
                Ok(())
            }
        }
    }

    fn normalize_enter(
        &self,
        workspace: &mut Workspace<'world>,
        pat: PatId,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        match &self.ast.pat(pat).kind {
            PatKind::Missing(_) | PatKind::Wildcard(_) => {
                let pattern = workspace.wild(budget)?;
                workspace
                    .normalize_values
                    .push_shallow(budget, || pattern)?;
                Ok(())
            }
            PatKind::LitInt(value) => {
                self.push_leaf(workspace, DCtor::Range(*value, *value), budget)
            }
            PatKind::LitBool(value) => self.push_leaf(workspace, DCtor::Bool(*value), budget),
            PatKind::LitStr(value) => self.push_leaf(workspace, DCtor::Str(value.as_str()), budget),
            PatKind::Range { lo, hi, inclusive } => {
                let range = match (*inclusive, hi.pred()) {
                    (true, _) => (*lo, *hi),
                    (false, Some(last)) => (*lo, last),
                    (false, None) => (Exact::new(false, 1), Exact::new(false, 0)),
                };
                self.push_leaf(workspace, DCtor::Range(range.0, range.1), budget)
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
                self.schedule_ctor(workspace, DCtor::Product, elements.len(), fields, budget)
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
            PatKind::Path { .. } => {
                budget.lookup(4)?;
                budget.poll()?;
                match self.pat_resolutions.get(&pat) {
                    Some(PatRes::Binding(_)) | None => {
                        let pattern = workspace.wild(budget)?;
                        workspace
                            .normalize_values
                            .push_shallow(budget, || pattern)?;
                        Ok(())
                    }
                    Some(PatRes::Variant {
                        enumeration,
                        variant,
                        fields,
                    }) => {
                        let arity = self.world.enum_info(*enumeration).variants[*variant as usize]
                            .1
                            .len();
                        let start = workspace.normalize_fields.values.len();
                        for &(index, child) in fields {
                            workspace
                                .normalize_fields
                                .push_shallow(budget, || (index, child))?;
                        }
                        let fields = workspace.normalize_fields.segment_from(budget, start)?;
                        self.schedule_ctor(
                            workspace,
                            DCtor::Variant(*variant),
                            arity,
                            fields,
                            budget,
                        )
                    }
                    Some(PatRes::Struct { id, fields }) => {
                        let start = workspace.normalize_fields.values.len();
                        for &(index, child) in fields {
                            workspace
                                .normalize_fields
                                .push_shallow(budget, || (index, child))?;
                        }
                        let fields = workspace.normalize_fields.segment_from(budget, start)?;
                        self.schedule_ctor(
                            workspace,
                            DCtor::Product,
                            self.world.struct_info(*id).fields.len(),
                            fields,
                            budget,
                        )
                    }
                }
            }
        }
    }

    fn push_leaf(
        &self,
        workspace: &mut Workspace<'world>,
        ctor: DCtor<'world>,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        let fields = Segment {
            start: workspace.pattern_edges.values.len(),
            len: 0,
        };
        let pattern = workspace
            .patterns
            .push_shallow(budget, || DPat::Ctor(ctor, fields))?;
        workspace
            .normalize_values
            .push_shallow(budget, || pattern)?;
        Ok(())
    }

    fn schedule_ctor(
        &self,
        workspace: &mut Workspace<'world>,
        ctor: DCtor<'world>,
        arity: usize,
        fields: Segment,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        let values_start = workspace.normalize_values.values.len();
        workspace
            .normalize_pending
            .push_shallow(budget, || Normalize::Ctor {
                ctor,
                arity,
                fields,
                values_start,
            })?;
        for offset in (0..fields.len).rev() {
            let child = workspace.normalize_fields.values[fields.start + offset].1;
            workspace
                .normalize_pending
                .push_shallow(budget, || Normalize::Enter(child))?;
        }
        budget.poll()
    }
}

#[cfg(test)]
mod tests;
