use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;
use crate::compiler_control::{CompilerError, materialize};

use super::{ChannelFormula, CleanupLeaf, Segment, Workspace};

impl<'paths> Workspace<'paths> {
    pub(in crate::check::determinism) fn shapes_published(&self) -> bool {
        !self.struct_shapes.values.is_empty() || !self.enum_shapes.values.is_empty()
    }

    pub(in crate::check::determinism) fn struct_shape(&self, index: usize) -> Option<usize> {
        self.struct_shapes.values.get(index).copied()
    }

    pub(in crate::check::determinism) fn enum_shape(&self, index: usize) -> Option<usize> {
        self.enum_shapes.values.get(index).copied()
    }

    pub(in crate::check::determinism) fn formula(&self, id: usize) -> ChannelFormula {
        self.formulas.values[id]
    }

    pub(in crate::check::determinism) fn formula_params(&self, formula: ChannelFormula) -> &[u32] {
        &self.formula_params.values[formula.params.start..formula.params.start + formula.params.len]
    }

    #[cfg(test)]
    pub(in crate::check::determinism) fn emit_canonical_formula(
        &mut self,
        budget: &dyn Budget,
        always: bool,
        params: &[u32],
    ) -> Result<usize, CompilerError> {
        for pair in params.windows(2) {
            budget.work(1)?;
            if pair[0] >= pair[1] {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        }
        budget.poll()?;
        let start = self.formula_params.values.len();
        for param in params.iter().copied() {
            budget.work(1)?;
            self.formula_params.push_shallow(budget, || param)?;
        }
        let stored = self.formula_params.segment_from(budget, start)?;
        self.formulas.push_shallow(budget, || ChannelFormula {
            always,
            params: stored,
        })
    }

    pub(in crate::check::determinism) fn publish_channel_shapes(
        &mut self,
        budget: &dyn Budget,
        params: &[u32],
        formulas: &[ChannelFormula],
        struct_count: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !self.formula_params.values.is_empty()
            || !self.formulas.values.is_empty()
            || self.shapes_published()
            || struct_count > formulas.len()
        {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }

        let mut cursor = 0usize;
        for formula in formulas {
            budget.work(1)?;
            if formula.params.start != cursor {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            let end = formula.params.end(budget)?;
            if end > params.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            for pair in params[formula.params.start..end].windows(2) {
                budget.work(1)?;
                if pair[0] >= pair[1] {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
            cursor = end;
        }
        if cursor != params.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()?;

        let mut param_capacity = self.formula_params.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.formula_params.values,
            &mut param_capacity,
            params.len(),
        )?;
        let mut formula_capacity = self.formulas.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.formulas.values,
            &mut formula_capacity,
            formulas.len(),
        )?;
        let mut struct_capacity = self.struct_shapes.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.struct_shapes.values,
            &mut struct_capacity,
            struct_count,
        )?;
        let enum_count = formulas
            .len()
            .checked_sub(struct_count)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut enum_capacity = self.enum_shapes.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.enum_shapes.values,
            &mut enum_capacity,
            enum_count,
        )?;

        let param_count = u64::try_from(params.len()).map_err(|_| budget.overflow_error())?;
        let formula_count = u64::try_from(formulas.len()).map_err(|_| budget.overflow_error())?;
        let nodes = formula_count
            .checked_mul(2)
            .and_then(|count| count.checked_add(param_count))
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.poll()?;

        permit
            .create(|| {
                self.formula_params.values.extend_from_slice(params);
                self.formulas.values.extend_from_slice(formulas);
                self.struct_shapes.values.extend(0..struct_count);
                self.enum_shapes.values.extend(struct_count..formulas.len());
                self.formula_params.capacity = param_capacity;
                self.formulas.capacity = formula_capacity;
                self.struct_shapes.capacity = struct_capacity;
                self.enum_shapes.capacity = enum_capacity;
            })
            .into_inner();
        Ok(())
    }

    pub(in crate::check::determinism) fn cleanup_start(&self) -> usize {
        self.cleanup_leaves.values.len()
    }

    pub(in crate::check::determinism) fn push_cleanup_leaf(
        &mut self,
        budget: &dyn Budget,
        leaf: CleanupLeaf<'paths>,
    ) -> Result<(), CompilerError> {
        self.cleanup_leaves.push_shallow(budget, || leaf)?;
        Ok(())
    }

    pub(in crate::check::determinism) fn cleanup_segment(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        self.cleanup_leaves.segment_from(budget, start)
    }

    pub(in crate::check::determinism) fn cleanup_leaf(
        &self,
        segment: Segment,
        index: usize,
    ) -> CleanupLeaf<'paths> {
        self.cleanup_leaves.values[segment.start + index]
    }
}
