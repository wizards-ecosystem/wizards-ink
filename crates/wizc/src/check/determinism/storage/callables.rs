use std::cmp::Ordering;

use crate::ast::ExprId;
use crate::check::transaction::retire::Retirement;
use crate::check::types::ModuleId;
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::compiler_control::{CompilerError, materialize};

use super::{
    BindingBatch, CallableRecord, CallableTarget, CallableValueId, CanonicalCandidates,
    PreparedCallable, Segment, Workspace,
};

impl Workspace<'_> {
    pub(in crate::check::determinism) fn callable_unknown(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<CallableValueId, CompilerError> {
        if self.unknown_callable.is_some() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(self.unknown_callable);
        }
        let callable = self
            .callables
            .push_shallow(budget, || CallableRecord {
                targets: Segment::EMPTY,
                unknown: true,
            })
            .map(Some)?;
        self.unknown_callable = callable;
        Ok(callable)
    }

    pub(in crate::check::determinism) fn callable_single(
        &mut self,
        budget: &dyn Budget,
        target: CallableTarget,
    ) -> Result<CallableValueId, CompilerError> {
        let prepared = self.prepare_single_callable(budget)?;
        Ok(self.publish_single_callable(prepared, target))
    }

    pub(in crate::check::determinism) fn callable_closure(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        expr: ExprId,
        captures: BindingBatch,
    ) -> Result<CallableValueId, CompilerError> {
        let prepared = match self.prepare_single_callable(budget) {
            Ok(prepared) => prepared,
            Err(error) => return captures.finish(budget, Err(error)),
        };
        let captures = self.finish_capture_build(budget, captures)?;
        Ok(self.publish_single_callable(
            prepared,
            CallableTarget::Closure {
                module,
                expr,
                captures,
            },
        ))
    }

    pub(in crate::check::determinism) fn callable_merge(
        &mut self,
        budget: &dyn Budget,
        left: CallableValueId,
        right: CallableValueId,
    ) -> Result<CallableValueId, CompilerError> {
        if left == right {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left);
        }
        if left.is_none() || right.is_none() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left.or(right));
        }
        let left_record = self.callables.values[left.expect("left callable record")];
        let right_record = self.callables.values[right.expect("right callable record")];
        let unknown = left_record.unknown || right_record.unknown;
        let mut candidates = CanonicalCandidates::new(budget)?;
        let built = (|| {
            for value in [left, right] {
                let record = self.callables.values[value.expect("callable record")];
                for index in 0..record.targets.len {
                    budget.work(1)?;
                    let target = self.callable_targets.values[record.targets.start + index];
                    candidates.push(budget, target)?;
                }
            }
            candidates.sort_by(budget, |left, right| {
                self.callable_target_cmp(budget, left, right)
            })?;
            candidates.dedup_by(budget, |left, right| {
                Ok(self.callable_target_cmp(budget, left, right)? == Ordering::Equal)
            })
        })();
        if let Err(error) = built {
            return candidates.finish(budget, Err(error));
        }

        let matches_left =
            self.callable_candidates_match(budget, &candidates, unknown, left_record);
        match matches_left {
            Ok(true) => return candidates.finish(budget, Ok(left)),
            Ok(false) => {}
            Err(error) => return candidates.finish(budget, Err(error)),
        }
        let matches_right =
            self.callable_candidates_match(budget, &candidates, unknown, right_record);
        match matches_right {
            Ok(true) => return candidates.finish(budget, Ok(right)),
            Ok(false) => {}
            Err(error) => return candidates.finish(budget, Err(error)),
        }

        let result = self.publish_callable_candidates(budget, &candidates, unknown);
        match result {
            Ok(value) => {
                drop(candidates);
                Ok(value)
            }
            Err(error) => candidates.finish(budget, Err(error)),
        }
    }

    pub(in crate::check::determinism) fn callable_info(
        &self,
        value: CallableValueId,
    ) -> (Segment, bool) {
        value.map_or((Segment::EMPTY, false), |id| {
            let record = self.callables.values[id];
            (record.targets, record.unknown)
        })
    }

    pub(in crate::check::determinism) fn callable_target(
        &self,
        segment: Segment,
        index: usize,
    ) -> CallableTarget {
        self.callable_targets.values[segment.start + index]
    }

    pub(super) fn callable_covers(
        &self,
        budget: &dyn Budget,
        wide: CallableValueId,
        narrow: CallableValueId,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let Some(narrow) = narrow.map(|id| self.callables.values[id]) else {
            return Ok(true);
        };
        let Some(wide) = wide.map(|id| self.callables.values[id]) else {
            return Ok(false);
        };
        if wide.unknown {
            return Ok(true);
        }
        if narrow.unknown {
            return Ok(false);
        }
        for index in 0..narrow.targets.len {
            let target = self.callable_targets.values[narrow.targets.start + index];
            let mut found = false;
            for held in 0..wide.targets.len {
                let held = self.callable_targets.values[wide.targets.start + held];
                if self.callable_target_cmp(budget, held, target)? == Ordering::Equal {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn prepare_single_callable(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<PreparedCallable, CompilerError> {
        budget.work(2)?;
        let target_index = self.callable_targets.values.len();
        let target_required = target_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut target_capacity = self.callable_targets.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.callable_targets.values,
            &mut target_capacity,
            target_required,
        )?;

        let callable_index = self.callables.values.len();
        let callable_required = callable_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut callable_capacity = self.callables.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.callables.values,
            &mut callable_capacity,
            callable_required,
        )?;
        budget.nodes(2)?;
        let permit = RetirementPermit::new(budget, 2)?;
        Ok(PreparedCallable {
            target_index,
            callable_index,
            target_capacity,
            callable_capacity,
            permit,
        })
    }

    fn publish_single_callable(
        &mut self,
        prepared: PreparedCallable,
        target: CallableTarget,
    ) -> CallableValueId {
        let record = CallableRecord {
            targets: Segment {
                start: prepared.target_index,
                len: 1,
            },
            unknown: false,
        };
        let (target, record) = prepared.permit.create(|| (target, record)).into_inner();
        debug_assert_eq!(self.callable_targets.values.len(), prepared.target_index);
        debug_assert_eq!(self.callables.values.len(), prepared.callable_index);
        self.callable_targets.capacity = prepared.target_capacity;
        self.callables.capacity = prepared.callable_capacity;
        self.callable_targets.values.push(target);
        self.callables.values.push(record);
        Some(prepared.callable_index)
    }

    fn callable_target_cmp(
        &self,
        budget: &dyn Budget,
        left: CallableTarget,
        right: CallableTarget,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        match (left, right) {
            (CallableTarget::Named(left), CallableTarget::Named(right)) => {
                budget.work(1)?;
                Ok(left.0.cmp(&right.0))
            }
            (CallableTarget::Named(_), _) => Ok(Ordering::Less),
            (_, CallableTarget::Named(_)) => Ok(Ordering::Greater),
            (CallableTarget::Builtin(left), CallableTarget::Builtin(right)) => {
                budget.work(1)?;
                Ok(left.0.cmp(&right.0))
            }
            (CallableTarget::Builtin(_), CallableTarget::Closure { .. }) => Ok(Ordering::Less),
            (CallableTarget::Closure { .. }, CallableTarget::Builtin(_)) => Ok(Ordering::Greater),
            (
                CallableTarget::Closure {
                    module: left_module,
                    expr: left_expr,
                    captures: left_captures,
                },
                CallableTarget::Closure {
                    module: right_module,
                    expr: right_expr,
                    captures: right_captures,
                },
            ) => {
                budget.work(4)?;
                Ok(left_module
                    .0
                    .cmp(&right_module.0)
                    .then(left_expr.0.cmp(&right_expr.0))
                    .then(left_captures.len.cmp(&right_captures.len))
                    .then(left_captures.root.identity_cmp(right_captures.root)))
            }
        }
    }

    fn callable_candidates_match(
        &self,
        budget: &dyn Budget,
        candidates: &CanonicalCandidates<CallableTarget>,
        unknown: bool,
        record: CallableRecord,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if record.unknown != unknown || record.targets.len != candidates.len() {
            return Ok(false);
        }
        for index in 0..record.targets.len {
            budget.work(1)?;
            let candidate = candidates
                .get(index)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let existing = self.callable_targets.values[record.targets.start + index];
            if self.callable_target_cmp(budget, candidate, existing)? != Ordering::Equal {
                return Ok(false);
            }
        }
        budget.poll()?;
        Ok(true)
    }

    fn publish_callable_candidates(
        &mut self,
        budget: &dyn Budget,
        candidates: &CanonicalCandidates<CallableTarget>,
        unknown: bool,
    ) -> Result<CallableValueId, CompilerError> {
        let retirement = candidates.retirement_work_in(budget)?;
        if candidates.len() == 0 && !unknown {
            budget.work(retirement)?;
            budget.poll()?;
            return Ok(None);
        }

        let target_start = self.callable_targets.values.len();
        let target_required = target_start
            .checked_add(candidates.len())
            .ok_or_else(|| budget.overflow_error())?;
        let mut target_capacity = self.callable_targets.capacity;
        if candidates.len() != 0 {
            materialize::reserve_vec(
                budget,
                &mut self.callable_targets.values,
                &mut target_capacity,
                target_required,
            )?;
        }

        let callable_index = self.callables.values.len();
        let callable_required = callable_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut callable_capacity = self.callables.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.callables.values,
            &mut callable_capacity,
            callable_required,
        )?;

        let nodes = candidates
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let nodes = u64::try_from(nodes).map_err(|_| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.work(retirement)?;
        budget.poll()?;

        let record = CallableRecord {
            targets: Segment {
                start: target_start,
                len: candidates.len(),
            },
            unknown,
        };
        permit
            .create(|| {
                for index in 0..candidates.len() {
                    self.callable_targets.values.push(
                        candidates
                            .get(index)
                            .expect("a prepared callable target candidate"),
                    );
                }
                self.callable_targets.capacity = target_capacity;
                self.callables.capacity = callable_capacity;
                self.callables.values.push(record);
            })
            .into_inner();
        Ok(Some(callable_index))
    }
}

#[cfg(test)]
mod tests;
