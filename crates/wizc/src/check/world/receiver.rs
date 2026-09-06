use super::*;
use crate::check::traits::TraitSet;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_map, reserve_vec};

type Result<T> = std::result::Result<T, CompilerError>;

#[cfg(test)]
mod tests;

fn push<T>(budget: &dyn Budget, values: &mut Vec<T>, capacity: &mut u64, value: T) -> Result<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn contains<T: PartialEq>(budget: &dyn Budget, values: &[T], value: &T) -> Result<bool> {
    for old in values {
        budget.work(1)?;
        if old == value {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Default)]
struct Candidates {
    value: UfcsCandidates,
    capacities: [u64; 4],
}

impl Candidates {
    fn function(&mut self, budget: &dyn Budget, id: FnId, rejected: bool) -> Result<()> {
        let (values, capacity) = if rejected {
            (&mut self.value.rejected_functions, &mut self.capacities[2])
        } else {
            (&mut self.value.functions, &mut self.capacities[0])
        };
        if !contains(budget, values, &id)? {
            push(budget, values, capacity, id)?;
        }
        Ok(())
    }

    fn builtin(&mut self, budget: &dyn Budget, id: BuiltinId, rejected: bool) -> Result<()> {
        let (values, capacity) = if rejected {
            (&mut self.value.rejected_builtins, &mut self.capacities[3])
        } else {
            (&mut self.value.builtins, &mut self.capacities[1])
        };
        push(budget, values, capacity, id)
    }

    fn append(&mut self, budget: &dyn Budget, other: UfcsCandidates) -> Result<()> {
        for id in other.functions {
            push(
                budget,
                &mut self.value.functions,
                &mut self.capacities[0],
                id,
            )?;
        }
        for id in other.rejected_functions {
            push(
                budget,
                &mut self.value.rejected_functions,
                &mut self.capacities[2],
                id,
            )?;
        }
        for id in other.builtins {
            push(
                budget,
                &mut self.value.builtins,
                &mut self.capacities[1],
                id,
            )?;
        }
        for id in other.rejected_builtins {
            push(
                budget,
                &mut self.value.rejected_builtins,
                &mut self.capacities[3],
                id,
            )?;
        }
        Ok(())
    }
}

impl World {
    pub(crate) fn ufcs_candidates_in(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        self.receiver_candidates(
            module,
            name,
            receiver,
            caller_bounds,
            ReceiverCandidateScope::Dot,
            budget,
        )
    }

    pub(crate) fn direct_receiver_candidates_in(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        self.receiver_candidates(
            module,
            name,
            receiver,
            caller_bounds,
            ReceiverCandidateScope::Direct,
            budget,
        )
    }

    fn receiver_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
        scope: ReceiverCandidateScope,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        for tier in
            self.receiver_candidate_tiers(module, name, receiver, caller_bounds, scope, budget)?
        {
            budget.work(1)?;
            if tier.has_receiver_match() {
                return Ok(tier);
            }
        }
        Ok(UfcsCandidates::default())
    }

    fn receiver_candidate_tiers(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
        scope: ReceiverCandidateScope,
        budget: &dyn Budget,
    ) -> Result<Vec<UfcsCandidates>> {
        budget.work(1)?;
        if matches!(receiver, Ty::Error) {
            return Ok(Vec::new());
        }
        budget.lookup(name.len() as u64)?;
        let local = match self.module(module).values.get(name) {
            Some(definition) => self.function_candidates_in(
                module,
                definition.fns(),
                receiver,
                caller_bounds,
                budget,
            )?,
            None => UfcsCandidates::default(),
        };
        let mut outer = Vec::new();
        let mut capacity = 0;
        if scope == ReceiverCandidateScope::Dot
            && let Some(home) = self.receiver_home_module(receiver)
            && home != module
        {
            budget.lookup(name.len() as u64)?;
            if let Some(definition) = self.module(home).values.get(name) {
                for id in definition.fns() {
                    budget.work(1)?;
                    if self.fn_info(*id).is_pub {
                        push(budget, &mut outer, &mut capacity, *id)?;
                    }
                }
            }
        }
        budget.lookup(name.len() as u64)?;
        if let Some(prelude) = self.prelude_fns.get(name) {
            for id in prelude {
                budget.work(1)?;
                if !contains(budget, &outer, id)? {
                    push(budget, &mut outer, &mut capacity, *id)?;
                }
            }
        }
        let outer = self.function_candidates_in(module, &outer, receiver, caller_bounds, budget)?;
        let mut builtins = Candidates::default();
        budget.lookup(name.len() as u64)?;
        if let Some(ValueDef::Builtins(set)) = self.prelude_values.get(name) {
            for id in set {
                budget.work(1)?;
                let sig = self.builtin(*id);
                let Some(first) = sig.params.first() else {
                    continue;
                };
                let bounds = self.builtin_param_bounds_in(*id, budget)?;
                match self.receiver_viability(
                    module,
                    receiver,
                    first,
                    &bounds,
                    caller_bounds,
                    budget,
                )? {
                    ReceiverViability::Mismatch => {}
                    ReceiverViability::MissingBound => builtins.builtin(budget, *id, true)?,
                    ReceiverViability::Viable => builtins.builtin(budget, *id, false)?,
                }
            }
        }
        let mut tiers = Vec::new();
        let mut capacity = 0;
        for tier in [local, outer, builtins.value] {
            push(budget, &mut tiers, &mut capacity, tier)?;
        }
        Ok(tiers)
    }

    pub(crate) fn shadowed_dot_candidates_in(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        self.shadowed_candidates(
            module,
            name,
            receiver,
            receiver_use,
            caller_bounds,
            ReceiverCandidateScope::Dot,
            budget,
        )
    }

    pub(crate) fn shadowed_direct_candidates_in(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        self.shadowed_candidates(
            module,
            name,
            receiver,
            ReceiverUse::Any,
            caller_bounds,
            ReceiverCandidateScope::Direct,
            budget,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn shadowed_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[TraitSet],
        scope: ReceiverCandidateScope,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let tiers =
            self.receiver_candidate_tiers(module, name, receiver, caller_bounds, scope, budget)?;
        let mut winner: Option<UfcsCandidates> = None;
        let mut shadowed = Candidates::default();
        for tier in tiers {
            budget.work(1)?;
            match (&winner, tier.has_receiver_match()) {
                (None, true) => winner = Some(tier),
                (Some(_), _) => shadowed.append(budget, tier)?,
                (None, false) => {}
            }
        }
        if winner.is_some_and(|tier| !tier.is_empty()) {
            self.restrict_to_use(shadowed.value, receiver_use, budget)
        } else {
            Ok(UfcsCandidates::default())
        }
    }

    pub(crate) fn ufcs_candidates_for_use_in(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let found = self.ufcs_candidates_in(module, name, receiver, caller_bounds, budget)?;
        self.restrict_to_use(found, receiver_use, budget)
    }

    fn restrict_to_use(
        &self,
        mut found: UfcsCandidates,
        receiver_use: ReceiverUse,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        for functions in [&mut found.functions, &mut found.rejected_functions] {
            budget.work(functions.len() as u64)?;
            functions.retain(|id| {
                receiver_use.accepts(self.fn_info(*id).params.first().is_some_and(|p| p.inout))
            });
        }
        for builtins in [&mut found.builtins, &mut found.rejected_builtins] {
            budget.work(builtins.len() as u64)?;
            builtins.retain(|id| receiver_use.accepts(self.builtin(*id).first_inout));
        }
        Ok(found)
    }

    pub(crate) fn ufcs_candidate_pool_in(
        &self,
        module: ModuleId,
        name: &str,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let mut found = Candidates::default();
        for info in &self.modules {
            budget.work(1)?;
            budget.lookup(name.len() as u64)?;
            let Some(definition) = info.values.get(name) else {
                continue;
            };
            for id in definition.fns() {
                budget.work(1)?;
                let function = self.fn_info(*id);
                if function.module == module || function.is_pub {
                    found.function(budget, *id, false)?;
                }
            }
        }
        budget.lookup(name.len() as u64)?;
        if let Some(prelude) = self.prelude_fns.get(name) {
            for id in prelude {
                budget.work(1)?;
                found.function(budget, *id, false)?;
            }
        }
        budget.lookup(name.len() as u64)?;
        if let Some(ValueDef::Builtins(builtins)) = self.prelude_values.get(name) {
            for id in builtins {
                found.builtin(budget, *id, false)?;
            }
        }
        Ok(found.value)
    }

    pub(crate) fn function_candidates_in(
        &self,
        module: ModuleId,
        set: &[FnId],
        receiver: &Ty,
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        budget.work(1)?;
        let mut out = Candidates::default();
        if matches!(receiver, Ty::Error) {
            return Ok(out.value);
        }
        for id in set {
            budget.work(1)?;
            let info = self.fn_info(*id);
            let Some(first) = info.params.first() else {
                continue;
            };
            match self.receiver_viability(
                module,
                receiver,
                &first.ty,
                &info.bounds,
                caller_bounds,
                budget,
            )? {
                ReceiverViability::Mismatch => {}
                ReceiverViability::MissingBound => out.function(budget, *id, true)?,
                ReceiverViability::Viable => out.function(budget, *id, false)?,
            }
        }
        Ok(out.value)
    }

    fn receiver_viability(
        &self,
        module: ModuleId,
        receiver: &Ty,
        candidate: &Ty,
        bounds: &[TraitSet],
        caller_bounds: &[TraitSet],
        budget: &dyn Budget,
    ) -> Result<ReceiverViability> {
        let mut probe = Unifier::default();
        let storage = UnifierStorage::new(&probe);
        let args = probe.fresh_many_in(bounds.len(), budget, &storage)?;
        let mut remapped = HashMap::<u32, Ty>::new();
        let mut capacity = 0;
        let receiver = receiver.rewrite_vars_in(budget, |var| {
            budget.lookup(0)?;
            if let Some(found) = remapped.get(&var) {
                return found.copy_in(budget);
            }
            let required = remapped
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            budget.nodes(1)?;
            reserve_map(budget, &mut remapped, &mut capacity, required)?;
            let fresh = probe.fresh_in(budget, &storage)?;
            let result = fresh.copy_in(budget)?;
            remapped.insert(var, fresh);
            Ok(result)
        })?;
        let candidate = candidate.instantiate_in(&args, budget)?;
        if probe
            .unify_in(&receiver, &candidate, budget, &storage)?
            .is_err()
        {
            return Ok(ReceiverViability::Mismatch);
        }
        for (arg, wanted) in args.iter().zip(bounds) {
            budget.work(1)?;
            let arg = probe.known_in(arg, budget)?;
            for wanted in wanted {
                budget.work(1)?;
                if !traits::holds_from_in(budget, self, module, &arg, *wanted, caller_bounds)? {
                    return Ok(ReceiverViability::MissingBound);
                }
            }
        }
        Ok(ReceiverViability::Viable)
    }

    pub(crate) fn builtin_param_bounds_in(
        &self,
        id: BuiltinId,
        budget: &dyn Budget,
    ) -> Result<Vec<TraitSet>> {
        budget.work(1)?;
        let info = self.builtin(id);
        budget.work(1)?;
        budget.nodes(1)?;
        let mut out = Vec::new();
        let mut capacity = 0;
        for _ in 0..info.generics {
            budget.work(1)?;
            let bounds = TraitSet::new_in(budget)?;
            let required = out
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut out, &mut capacity, required)?;
            budget.work(1)?;
            out.push(bounds);
        }
        budget.work(1)?;
        for &(index, wanted) in builtin_bounds(info.kind) {
            budget.work(2)?;
            if let Some(slot) = out.get_mut(index as usize) {
                let closed = traits::close_in(budget, &[wanted])?;
                for value in &closed {
                    budget.work(1)?;
                    slot.insert_in(budget, *value)?;
                }
                let retirement = closed.retirement_work_in(budget)?;
                budget.work(retirement)?;
            }
        }
        budget.poll()?;
        Ok(out)
    }
}
