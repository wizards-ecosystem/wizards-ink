use crate::ast::ExprId;
use crate::check::determinism::LoopAt;
use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::ModuleId;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;

use super::{
    Binding, BindingBatch, CallableTarget, CallableValueId, CaptureSnapshot, CaptureWrite,
    ChannelId, EnvId, EnvMergeBuild, EnvRecord, LocalUpdates, PreparedEnv, Stack, TrieRoot,
    ValueId, Workspace,
};

impl Workspace<'_> {
    pub(super) fn finish_capture_build(
        &mut self,
        budget: &dyn Budget,
        captures: BindingBatch,
    ) -> Result<CaptureSnapshot, CompilerError> {
        let Ok(len) = u32::try_from(captures.values.len()) else {
            return captures.finish(budget, Err(budget.overflow_error()));
        };
        if len == 0 {
            return captures.finish(budget, Ok(CaptureSnapshot::default()));
        }
        let retirement = match captures.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return captures.finish(budget, Err(error)),
        };
        let inserted = self.bindings.insert_sorted_many_retiring(
            budget,
            [TrieRoot::EMPTY],
            [&captures.values],
            retirement,
        );
        match inserted {
            Ok([root]) => {
                drop(captures);
                Ok(CaptureSnapshot { root, len })
            }
            Err(error) => captures.finish(budget, Err(error)),
        }
    }

    pub(in crate::check::determinism) fn env_from_capture_build(
        &mut self,
        budget: &dyn Budget,
        captures: BindingBatch,
    ) -> Result<EnvId, CompilerError> {
        if captures.values.is_empty() {
            return captures.finish(budget, Ok(None));
        }
        let prepared = match self.prepare_env(budget) {
            Ok(prepared) => prepared,
            Err(error) => return captures.finish(budget, Err(error)),
        };
        let captures = self.finish_capture_build(budget, captures)?;
        Ok(Some(self.publish_env(
            prepared,
            EnvRecord {
                locals: TrieRoot::EMPTY,
                captures,
            },
        )))
    }

    pub(in crate::check::determinism) fn env_from_captures(
        &mut self,
        budget: &dyn Budget,
        captures: CaptureSnapshot,
    ) -> Result<EnvId, CompilerError> {
        if captures.len == 0 {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        let prepared = self.prepare_env(budget)?;
        Ok(Some(self.publish_env(
            prepared,
            EnvRecord {
                locals: TrieRoot::EMPTY,
                captures,
            },
        )))
    }

    pub(in crate::check::determinism) fn env_local(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<ValueId>, CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .map(|binding| binding.value))
    }

    pub(in crate::check::determinism) fn env_local_callable(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<CallableValueId>, CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .map(|binding| binding.callable))
    }

    pub(in crate::check::determinism) fn env_local_born(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<u64>, CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .and_then(|binding| binding.born))
    }

    pub(in crate::check::determinism) fn env_local_parts(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<(ValueId, CallableValueId), CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .map_or((None, None), |binding| (binding.value, binding.callable)))
    }

    pub(in crate::check::determinism) fn env_capture(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<ValueId>, CompilerError> {
        Ok(self
            .env_capture_binding(budget, env, index)?
            .map(|binding| binding.value))
    }

    pub(in crate::check::determinism) fn env_capture_callable(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<CallableValueId>, CompilerError> {
        Ok(self
            .env_capture_binding(budget, env, index)?
            .map(|binding| binding.callable))
    }

    pub(in crate::check::determinism) fn env_capture_parts(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<(ValueId, CallableValueId)>, CompilerError> {
        Ok(self
            .env_capture_binding(budget, env, index)?
            .map(|binding| (binding.value, binding.callable)))
    }

    pub(in crate::check::determinism) fn env_bind_local_updates(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        mut updates: LocalUpdates,
    ) -> Result<EnvId, CompilerError> {
        if let Err(error) = updates.canonicalize(budget) {
            return updates.finish(budget, Err(error));
        }
        if updates.values.is_empty() {
            return updates.finish(budget, Ok(env));
        }
        let record = self.env_record(env);
        let mut batch = match BindingBatch::new(budget) {
            Ok(batch) => batch,
            Err(error) => return updates.finish(budget, Err(error)),
        };
        let built = (|| {
            for update in &updates.values {
                let previous = self.bindings.get(budget, record.locals, update.slot)?;
                batch.push(
                    budget,
                    (
                        update.slot,
                        Binding {
                            value: update.value,
                            callable: previous.and_then(|binding| binding.callable),
                            born: Some(update.born),
                        },
                    ),
                )?;
            }
            Ok(())
        })();
        if let Err(error) = built {
            let error = retire::reject_owner(budget, batch, error);
            return updates.finish(budget, Err(error));
        }
        if let Err(error) = updates.finish(budget, Ok(())) {
            return batch.finish(budget, Err(error));
        }
        self.env_with_local_batch(budget, record, batch)
    }

    pub(in crate::check::determinism) fn env_bind_local(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        value: ValueId,
        born: u64,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value,
            callable: previous.and_then(|binding| binding.callable),
            born: Some(born),
        })
    }

    pub(in crate::check::determinism) fn env_set_local_value(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        value: ValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value,
            callable: previous.and_then(|binding| binding.callable),
            born: previous.and_then(|binding| binding.born),
        })
    }

    pub(in crate::check::determinism) fn env_set_local_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        callable: CallableValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value: previous.and_then(|binding| binding.value),
            callable,
            born: previous.and_then(|binding| binding.born),
        })
    }

    pub(in crate::check::determinism) fn env_set_local_value_and_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        value: ValueId,
        callable: Option<CallableValueId>,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value,
            callable: callable.unwrap_or_else(|| previous.and_then(|binding| binding.callable)),
            born: previous.and_then(|binding| binding.born),
        })
    }

    pub(in crate::check::determinism) fn env_set_capture_value(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        value: ValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_capture(budget, env, index, Some(value), None)
    }

    #[cfg(test)]
    pub(in crate::check::determinism) fn env_set_capture_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        callable: CallableValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_capture(budget, env, index, None, Some(callable))
    }

    pub(in crate::check::determinism) fn env_set_capture_value_and_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        value: ValueId,
        callable: Option<CallableValueId>,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_capture(budget, env, index, Some(value), callable)
    }

    /// Whether `wide` holds every binding of `narrow` it has; one it lacks is rebound each turn.
    pub(in crate::check::determinism) fn env_captures_changed(
        &self,
        env: EnvId,
        captures: CaptureSnapshot,
    ) -> bool {
        self.env_record(env).captures != captures
    }

    pub(in crate::check::determinism) fn capture_write_add(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        closure: ExprId,
        env: EnvId,
    ) -> Result<(), CompilerError> {
        for index in 0..self.capture_writes.values.len() {
            budget.work(1)?;
            let held = self.capture_writes.values[index];
            if held.module == module && held.closure == closure {
                let merged = self.env_merge(budget, held.env, env)?;
                self.capture_writes.values[index].env = merged;
                return Ok(());
            }
        }
        self.capture_writes
            .push_shallow(budget, || CaptureWrite {
                module,
                closure,
                env,
            })
            .map(|_| ())
    }

    pub(in crate::check::determinism) fn capture_write_take(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        closure: ExprId,
    ) -> Result<Option<EnvId>, CompilerError> {
        for index in 0..self.capture_writes.values.len() {
            budget.work(1)?;
            let held = self.capture_writes.values[index];
            if held.module == module && held.closure == closure {
                self.capture_writes.values.swap_remove(index);
                return Ok(Some(held.env));
            }
        }
        Ok(None)
    }

    pub(in crate::check::determinism) fn env_covers(
        &self,
        budget: &dyn Budget,
        wide: EnvId,
        narrow: EnvId,
    ) -> Result<bool, CompilerError> {
        if wide == narrow {
            budget.work(1)?;
            return Ok(true);
        }
        let (wide, narrow) = (self.env_record(wide), self.env_record(narrow));
        let mut covered = true;
        for (wide_root, narrow_root) in [
            (wide.locals, narrow.locals),
            (wide.captures.root, narrow.captures.root),
        ] {
            self.bindings
                .for_each(budget, narrow_root, |key, binding| {
                    if !covered {
                        return budget.work(1);
                    }
                    covered = self.binding_covered(budget, wide_root, key, binding)?;
                    Ok(())
                })?;
        }
        Ok(covered)
    }

    /// `head` with every binding `entry` does not cover made unknown, so a growing loop still ends.
    pub(in crate::check::determinism) fn env_widen(
        &mut self,
        budget: &dyn Budget,
        entry: EnvId,
        head: EnvId,
    ) -> Result<EnvId, CompilerError> {
        let (entry_record, head_record) = (self.env_record(entry), self.env_record(head));
        let mut grown = Stack::new(budget)?;
        let collected = (|| {
            for (capture, entry_root, head_root) in [
                (false, entry_record.locals, head_record.locals),
                (true, entry_record.captures.root, head_record.captures.root),
            ] {
                self.bindings.for_each(budget, head_root, |key, binding| {
                    let held = self.bindings.get(budget, entry_root, key)?;
                    let (value, callable) = match held {
                        Some(held) => (
                            !self.value_covers(budget, held.value, binding.value)?,
                            !self.callable_covers(budget, held.callable, binding.callable)?,
                        ),
                        None => (false, false),
                    };
                    if value || callable {
                        grown.push(budget, (capture, key, value, callable))?;
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })();
        if let Err(error) = collected {
            return grown.finish(budget, Err(error));
        }
        let mut env = head;
        let widened = (|| {
            let unknown = self.value_unknown(budget)?;
            let unknown_callable = self.callable_unknown(budget)?;
            while let Some((capture, key, value, callable)) = grown.pop(budget)? {
                let current = if capture {
                    self.env_capture_binding(budget, env, key)?
                } else {
                    self.env_local_binding(budget, env, key)?
                };
                let Some(current) = current else {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                };
                let value = if value {
                    self.value_merge(budget, current.value, unknown)?
                } else {
                    current.value
                };
                let callable = if callable {
                    Some(self.callable_merge(budget, current.callable, unknown_callable)?)
                } else {
                    None
                };
                env = if capture {
                    self.env_set_capture_value_and_callable(budget, env, key, value, callable)?
                } else {
                    self.env_set_local_value_and_callable(budget, env, key, value, callable)?
                };
            }
            Ok(env)
        })();
        grown.finish(budget, widened)
    }

    pub(in crate::check::determinism) fn env_merge(
        &mut self,
        budget: &dyn Budget,
        left: EnvId,
        right: EnvId,
    ) -> Result<EnvId, CompilerError> {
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
        let left_record = self.env_record(left);
        let right_record = self.env_record(right);
        let mut build = EnvMergeBuild::new(budget)?;
        let built = (|| {
            self.collect_env_merge(budget, &mut build, left_record, right_record)?;
            self.merge_env_lane(
                budget,
                &mut build,
                EnvMergeBuild::LEFT_LOCALS,
                EnvMergeBuild::RIGHT_LOCALS,
                EnvMergeBuild::LOCALS,
            )?;
            self.merge_env_lane(
                budget,
                &mut build,
                EnvMergeBuild::LEFT_CAPTURES,
                EnvMergeBuild::RIGHT_CAPTURES,
                EnvMergeBuild::CAPTURES,
            )?;
            Ok(())
        })();
        if let Err(error) = built {
            return build.finish(budget, Err(error));
        }
        let capture_len = left_record.captures.len.max(right_record.captures.len);
        if build.values[EnvMergeBuild::LOCALS].is_empty()
            && build.values[EnvMergeBuild::CAPTURES].is_empty()
            && capture_len == left_record.captures.len
        {
            return build.finish(budget, Ok(left));
        }
        let retirement = match build.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return build.finish(budget, Err(error)),
        };
        let prepared = match self.prepare_env(budget) {
            Ok(prepared) => prepared,
            Err(error) => return build.finish(budget, Err(error)),
        };
        let inserted = self.bindings.insert_sorted_many_retiring(
            budget,
            [left_record.locals, left_record.captures.root],
            [
                build.lane(EnvMergeBuild::LOCALS),
                build.lane(EnvMergeBuild::CAPTURES),
            ],
            retirement,
        );
        match inserted {
            Ok([locals, captures]) => {
                drop(build);
                Ok(Some(self.publish_env(
                    prepared,
                    EnvRecord {
                        locals,
                        captures: CaptureSnapshot {
                            root: captures,
                            len: capture_len,
                        },
                    },
                )))
            }
            Err(error) => build.finish(budget, Err(error)),
        }
    }

    /// The channels allocated in the loop `of` that a binding present at `entry` holds at `head`,
    /// directly or in a closure's captures.
    pub(super) fn collect_carried(
        &self,
        budget: &dyn Budget,
        entry: EnvId,
        head: EnvId,
        first_bound: Option<u32>,
        of: LoopAt,
        held: &mut Stack<ChannelId>,
    ) -> Result<(), CompilerError> {
        let (entry, head) = (self.env_record(entry), self.env_record(head));
        let mut callables = Stack::new(budget)?;
        let collected = (|| {
            for (entry_root, head_root, limit) in [
                (entry.locals, head.locals, first_bound),
                (entry.captures.root, head.captures.root, None),
            ] {
                self.bindings.for_each(budget, entry_root, |key, _| {
                    if limit.is_some_and(|limit| key >= limit) {
                        return budget.work(1);
                    }
                    let Some(binding) = self.bindings.get(budget, head_root, key)? else {
                        return Ok(());
                    };
                    callables.push(budget, binding.callable)?;
                    self.push_loop_channels(budget, binding.value, of, held)
                })?;
            }
            while let Some(callable) = callables.pop(budget)? {
                let (targets, _) = self.callable_info(callable);
                for index in 0..targets.len {
                    budget.work(1)?;
                    let CallableTarget::Closure { captures, .. } =
                        self.callable_target(targets, index)
                    else {
                        continue;
                    };
                    self.bindings
                        .for_each(budget, captures.root, |_, binding| {
                            callables.push(budget, binding.callable)?;
                            self.push_loop_channels(budget, binding.value, of, held)
                        })?;
                }
            }
            Ok(())
        })();
        callables.finish(budget, collected)
    }

    pub(super) fn captures_cover(
        &self,
        budget: &dyn Budget,
        wide: CaptureSnapshot,
        narrow: CaptureSnapshot,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if wide == narrow {
            return Ok(true);
        }
        let mut covered = true;
        self.bindings
            .for_each(budget, narrow.root, |key, binding| {
                if !covered {
                    return budget.work(1);
                }
                covered = self.binding_covered(budget, wide.root, key, binding)?;
                Ok(())
            })?;
        Ok(covered)
    }

    fn prepare_env(&mut self, budget: &dyn Budget) -> Result<PreparedEnv, CompilerError> {
        budget.work(1)?;
        let (index, capacity) = self.envs.reserve_tail(budget, 1)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        Ok(PreparedEnv {
            index,
            capacity,
            permit,
        })
    }

    fn publish_env(&mut self, prepared: PreparedEnv, record: EnvRecord) -> usize {
        let record = prepared.permit.create(|| record).into_inner();
        debug_assert_eq!(self.envs.values.len(), prepared.index);
        self.envs.capacity = prepared.capacity;
        self.envs.values.push(record);
        prepared.index
    }

    fn env_local_binding(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<Binding>, CompilerError> {
        self.bindings.get(budget, self.env_record(env).locals, slot)
    }

    fn env_capture_binding(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<Binding>, CompilerError> {
        let captures = self.env_record(env).captures;
        if index >= captures.len {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        match self.bindings.get(budget, captures.root, index)? {
            Some(binding) => Ok(Some(binding)),
            None => Err(budget.stop_error(CompilerError::Invalidated)),
        }
    }

    fn env_record(&self, env: EnvId) -> EnvRecord {
        env.map_or(
            EnvRecord {
                locals: TrieRoot::EMPTY,
                captures: CaptureSnapshot::default(),
            },
            |id| self.envs.values[id],
        )
    }

    fn env_with_local_batch(
        &mut self,
        budget: &dyn Budget,
        record: EnvRecord,
        batch: BindingBatch,
    ) -> Result<EnvId, CompilerError> {
        let retirement = match batch.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return batch.finish(budget, Err(error)),
        };
        let prepared = match self.prepare_env(budget) {
            Ok(prepared) => prepared,
            Err(error) => return batch.finish(budget, Err(error)),
        };
        let inserted = self.bindings.insert_sorted_many_retiring(
            budget,
            [record.locals],
            [&batch.values],
            retirement,
        );
        match inserted {
            Ok([locals]) => {
                drop(batch);
                Ok(Some(self.publish_env(
                    prepared,
                    EnvRecord {
                        locals,
                        captures: record.captures,
                    },
                )))
            }
            Err(error) => batch.finish(budget, Err(error)),
        }
    }

    fn rebuild_env_local(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        update: impl FnOnce(Option<Binding>) -> Binding,
    ) -> Result<EnvId, CompilerError> {
        let record = self.env_record(env);
        let previous = self.bindings.get(budget, record.locals, slot)?;
        let binding = update(previous);
        if previous == Some(binding) {
            budget.work(1)?;
            budget.poll()?;
            return Ok(env);
        }
        let prepared = self.prepare_env(budget)?;
        let locals = self.bindings.insert(budget, record.locals, slot, binding)?;
        Ok(Some(self.publish_env(
            prepared,
            EnvRecord {
                locals,
                captures: record.captures,
            },
        )))
    }

    fn rebuild_env_capture(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        value: Option<ValueId>,
        callable: Option<CallableValueId>,
    ) -> Result<EnvId, CompilerError> {
        let record = self.env_record(env);
        let Some(mut binding) = self.env_capture_binding(budget, env, index)? else {
            return Ok(env);
        };
        let previous = binding;
        if let Some(value) = value {
            binding.value = value;
        }
        if let Some(callable) = callable {
            binding.callable = callable;
        }
        if binding == previous {
            budget.work(1)?;
            budget.poll()?;
            return Ok(env);
        }
        let prepared = self.prepare_env(budget)?;
        let root = self
            .bindings
            .insert(budget, record.captures.root, index, binding)?;
        Ok(Some(self.publish_env(
            prepared,
            EnvRecord {
                locals: record.locals,
                captures: CaptureSnapshot {
                    root,
                    len: record.captures.len,
                },
            },
        )))
    }

    fn binding_covered(
        &self,
        budget: &dyn Budget,
        wide_root: TrieRoot<Binding>,
        key: u32,
        binding: Binding,
    ) -> Result<bool, CompilerError> {
        let Some(held) = self.bindings.get(budget, wide_root, key)? else {
            return Ok(true);
        };
        Ok(self.value_covers(budget, held.value, binding.value)?
            && self.callable_covers(budget, held.callable, binding.callable)?)
    }

    fn collect_env_merge(
        &self,
        budget: &dyn Budget,
        build: &mut EnvMergeBuild,
        left: EnvRecord,
        right: EnvRecord,
    ) -> Result<(), CompilerError> {
        for (root, lane) in [
            (left.locals, EnvMergeBuild::LEFT_LOCALS),
            (right.locals, EnvMergeBuild::RIGHT_LOCALS),
            (left.captures.root, EnvMergeBuild::LEFT_CAPTURES),
            (right.captures.root, EnvMergeBuild::RIGHT_CAPTURES),
        ] {
            self.bindings.for_each(budget, root, |key, binding| {
                build.push(budget, lane, key, binding)
            })?;
        }
        Ok(())
    }

    fn merge_env_lane(
        &mut self,
        budget: &dyn Budget,
        build: &mut EnvMergeBuild,
        left_lane: usize,
        right_lane: usize,
        output_lane: usize,
    ) -> Result<(), CompilerError> {
        let (mut left_index, mut right_index) = (0usize, 0usize);
        while left_index < build.values[left_lane].len()
            || right_index < build.values[right_lane].len()
        {
            budget.work(1)?;
            let left = build.values[left_lane].get(left_index).copied();
            let right = build.values[right_lane].get(right_index).copied();
            match (left, right) {
                (Some((left_key, _)), Some((right_key, _))) if left_key < right_key => {
                    left_index += 1;
                }
                (Some((left_key, left)), Some((right_key, right))) if left_key == right_key => {
                    left_index += 1;
                    right_index += 1;
                    let merged = Binding {
                        value: self.value_merge(budget, left.value, right.value)?,
                        callable: self.callable_merge(budget, left.callable, right.callable)?,
                        born: left.born.or(right.born),
                    };
                    if merged != left {
                        build.push(budget, output_lane, left_key, merged)?;
                    }
                }
                (_, Some((key, right))) => {
                    right_index += 1;
                    build.push(budget, output_lane, key, right)?;
                }
                (Some(_), None) => left_index += 1,
                (None, None) => break,
            }
        }
        Ok(())
    }
}
