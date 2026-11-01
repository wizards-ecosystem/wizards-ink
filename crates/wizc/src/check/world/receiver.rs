use std::collections::HashMap;
use std::fmt;

use crate::check::traits::{self, TraitSet};
use crate::check::transaction::retire::{self, FixedRetirement, Retirement, admit_fixed};
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty, Unifier};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, Prepaid, RetirementPermit, reserve_map, reserve_vec,
};

use super::builtins::builtin_bounds;
use super::{PrepaidTy, ReceiverCandidateScope, ReceiverUse, ReceiverViability, ValueDef, World};

type Result<T> = std::result::Result<T, CompilerError>;

#[must_use = "inspect candidates through their typed accessors, then finish or retire the owner"]
pub(crate) struct UfcsCandidates {
    functions: Vec<FnId>,
    builtins: Vec<BuiltinId>,
    rejected_functions: Vec<FnId>,
    rejected_builtins: Vec<BuiltinId>,
    capacities: [u64; 4],
}

impl UfcsCandidates {
    pub(crate) fn functions(&self) -> &[FnId] {
        &self.functions
    }

    pub(crate) fn builtins(&self) -> &[BuiltinId] {
        &self.builtins
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.builtins.is_empty()
    }

    pub(crate) fn selection(&self) -> UfcsSelection {
        match self.functions.as_slice() {
            [id] => UfcsSelection::Function(*id),
            [_, _, ..] => UfcsSelection::MultipleFunctions,
            [] => match self.builtins.as_slice() {
                [] => UfcsSelection::None,
                [id] => UfcsSelection::Builtin(*id),
                [_, _, ..] => UfcsSelection::MultipleBuiltins,
            },
        }
    }

    pub(crate) fn for_checking(mut self) -> Self {
        if self.is_empty() {
            std::mem::swap(&mut self.functions, &mut self.rejected_functions);
            std::mem::swap(&mut self.builtins, &mut self.rejected_builtins);
            self.capacities.swap(0, 2);
            self.capacities.swap(1, 3);
        }
        self
    }

    fn new_in(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(5)?;
        Ok(RetirementPermit::new(budget, 5)?
            .create(|| Self {
                functions: Vec::new(),
                builtins: Vec::new(),
                rejected_functions: Vec::new(),
                rejected_builtins: Vec::new(),
                capacities: [0; 4],
            })
            .into_inner())
    }

    fn has_receiver_match(&self) -> bool {
        !self.functions.is_empty()
            || !self.builtins.is_empty()
            || !self.rejected_functions.is_empty()
            || !self.rejected_builtins.is_empty()
    }
}

impl UfcsCandidates {
    #[cfg(test)]
    pub(crate) fn one_function_in(budget: &dyn Budget, id: FnId) -> Result<Self> {
        let mut value = Self::new_in(budget)?;
        let result = value.function(budget, &id, false);
        value.finish_build_in(budget, result)
    }

    #[cfg(test)]
    pub(crate) fn one_builtin_in(budget: &dyn Budget, id: BuiltinId) -> Result<Self> {
        let mut value = Self::new_in(budget)?;
        let result = value.builtin(budget, &id, false);
        value.finish_build_in(budget, result)
    }

    pub(crate) fn finish_in<R: Copy>(self, budget: &dyn Budget, result: Result<R>) -> Result<R> {
        retire::finish(budget, self, result)
    }

    pub(crate) fn use_in<R: Copy>(
        self,
        budget: &dyn Budget,
        use_candidates: impl FnOnce(&Self) -> Result<R>,
    ) -> Result<R> {
        let result = use_candidates(&self);
        self.finish_in(budget, result)
    }

    pub(crate) fn retire_in(self, budget: &dyn Budget) -> Result<()> {
        self.finish_in(budget, Ok(()))
    }

    fn function(&mut self, budget: &dyn Budget, id: &FnId, rejected: bool) -> Result<()> {
        let (values, capacity) = if rejected {
            (&mut self.rejected_functions, &mut self.capacities[2])
        } else {
            (&mut self.functions, &mut self.capacities[0])
        };
        if !contains(budget, values, id)? {
            push_scalar(budget, values, capacity, || *id)?;
        }
        Ok(())
    }

    fn finish_build_in(self, budget: &dyn Budget, result: Result<()>) -> Result<Self> {
        match result {
            Ok(()) => Ok(self),
            Err(error) => finish_error(budget, self, error),
        }
    }

    fn builtin(&mut self, budget: &dyn Budget, id: &BuiltinId, rejected: bool) -> Result<()> {
        let (values, capacity) = if rejected {
            (&mut self.rejected_builtins, &mut self.capacities[3])
        } else {
            (&mut self.builtins, &mut self.capacities[1])
        };
        push_scalar(budget, values, capacity, || *id)
    }

    fn append(&mut self, budget: &dyn Budget, other: &Self) -> Result<()> {
        for id in &other.functions {
            push_scalar(budget, &mut self.functions, &mut self.capacities[0], || *id)?;
        }
        for id in &other.rejected_functions {
            push_scalar(
                budget,
                &mut self.rejected_functions,
                &mut self.capacities[2],
                || *id,
            )?;
        }
        for id in &other.builtins {
            push_scalar(budget, &mut self.builtins, &mut self.capacities[1], || *id)?;
        }
        for id in &other.rejected_builtins {
            push_scalar(
                budget,
                &mut self.rejected_builtins,
                &mut self.capacities[3],
                || *id,
            )?;
        }
        Ok(())
    }
}

impl fmt::Debug for UfcsCandidates {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UfcsCandidates")
            .field("functions", &self.functions)
            .field("builtins", &self.builtins)
            .field("rejected_functions", &self.rejected_functions)
            .field("rejected_builtins", &self.rejected_builtins)
            .finish()
    }
}

impl Retirement for UfcsCandidates {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(5)?;
        let count = self
            .functions
            .len()
            .checked_add(self.builtins.len())
            .and_then(|count| count.checked_add(self.rejected_functions.len()))
            .and_then(|count| count.checked_add(self.rejected_builtins.len()))
            .ok_or_else(|| budget.overflow_error())?;
        let count = u64::try_from(count).map_err(|_| budget.overflow_error())?;
        budget.work(count)?;
        retire::add(budget, 5, count)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UfcsSelection {
    None,
    Function(FnId),
    MultipleFunctions,
    Builtin(BuiltinId),
    MultipleBuiltins,
}

struct CandidateTiers {
    values: Vec<UfcsCandidates>,
    capacity: u64,
}

impl CandidateTiers {
    fn new_in(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(2)?;
        Ok(RetirementPermit::new(budget, 2)?
            .create(|| Self {
                values: Vec::new(),
                capacity: 0,
            })
            .into_inner())
    }

    fn push(&mut self, budget: &dyn Budget, value: UfcsCandidates) -> Result<()> {
        push_transferred(budget, &mut self.values, &mut self.capacity, value)
    }

    fn iter(&self) -> std::slice::Iter<'_, UfcsCandidates> {
        self.values.iter()
    }

    fn take(&mut self, budget: &dyn Budget, index: usize) -> Result<UfcsCandidates> {
        budget.work(1)?;
        Ok(self.values.swap_remove(index))
    }

    fn finish(self, budget: &dyn Budget, result: Result<UfcsCandidates>) -> Result<UfcsCandidates> {
        finish_with_candidates(budget, self, result)
    }
}

impl Retirement for CandidateTiers {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(2)?;
        let mut work = 2;
        for value in &self.values {
            work = retire::add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

struct FunctionBuffer {
    values: Vec<FnId>,
    capacity: u64,
}

impl FunctionBuffer {
    fn new_in(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(2)?;
        Ok(RetirementPermit::new(budget, 2)?
            .create(|| Self {
                values: Vec::new(),
                capacity: 0,
            })
            .into_inner())
    }

    fn push(&mut self, budget: &dyn Budget, id: &FnId) -> Result<()> {
        push_scalar(budget, &mut self.values, &mut self.capacity, || *id)
    }

    fn functions(&self) -> &[FnId] {
        &self.values
    }

    fn finish(self, budget: &dyn Budget, result: Result<UfcsCandidates>) -> Result<UfcsCandidates> {
        finish_with_candidates(budget, self, result)
    }
}

impl Retirement for FunctionBuffer {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(2)?;
        let count = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(count)?;
        retire::add(budget, 2, count)
    }
}

#[derive(Clone, Copy)]
struct ReceiverQuery<'query> {
    module: ModuleId,
    name: &'query str,
    receiver: &'query Ty,
    caller_bounds: &'query [TraitSet],
    scope: ReceiverCandidateScope,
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
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Dot,
            },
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
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Direct,
            },
            budget,
        )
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
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Dot,
            },
            receiver_use,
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
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Direct,
            },
            ReceiverUse::Any,
            budget,
        )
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

    pub(crate) fn ufcs_candidate_pool_in(
        &self,
        module: ModuleId,
        name: &str,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let mut found = UfcsCandidates::new_in(budget)?;
        let result = (|| {
            for info in &self.modules {
                budget.work(1)?;
                budget.lookup(name.len() as u64)?;
                let Some(definition) = info.values.get(name) else {
                    continue;
                };
                for id in definition.fns() {
                    budget.work(1)?;
                    let function = self.fn_info(*id);
                    if function.module == module || function.public {
                        found.function(budget, id, false)?;
                    }
                }
            }
            budget.lookup(name.len() as u64)?;
            if let Some(prelude) = self.prelude_fns.get(name) {
                for id in prelude {
                    budget.work(1)?;
                    found.function(budget, id, false)?;
                }
            }
            budget.lookup(name.len() as u64)?;
            if let Some(ValueDef::Builtins(builtins)) = self.prelude_values.get(name) {
                for id in builtins {
                    found.builtin(budget, id, false)?;
                }
            }
            Ok(())
        })();
        found.finish_build_in(budget, result)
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
        let mut candidates = UfcsCandidates::new_in(budget)?;
        if matches!(receiver, Ty::Error) {
            return Ok(candidates);
        }
        let result = (|| {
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
                    ReceiverViability::MissingBound => candidates.function(budget, id, true)?,
                    ReceiverViability::Viable => candidates.function(budget, id, false)?,
                }
            }
            Ok(())
        })();
        candidates.finish_build_in(budget, result)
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
        let mut param_bounds = RetirementPermit::new(budget, 1)?
            .create(Vec::new)
            .into_inner();
        let mut capacity = 0;
        for _ in 0..info.generics {
            budget.work(1)?;
            let bounds = TraitSet::new_in(budget)?;
            let required = param_bounds
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut param_bounds, &mut capacity, required)?;
            budget.work(1)?;
            param_bounds.push(bounds);
        }
        budget.work(1)?;
        for &(index, wanted) in builtin_bounds(info.kind) {
            budget.work(2)?;
            if let Some(slot) = param_bounds.get_mut(index as usize) {
                let closed = traits::close_in(budget, &[wanted])?;
                let copied = (|| {
                    for value in &closed {
                        budget.work(1)?;
                        slot.insert_in(budget, *value)?;
                    }
                    Ok(())
                })();
                retire::finish(budget, closed, copied)?;
            }
        }
        budget.poll()?;
        Ok(param_bounds)
    }

    fn receiver_candidates(
        &self,
        query: ReceiverQuery<'_>,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let mut tiers = self.receiver_candidate_tiers(query, budget)?;
        let result = (|| {
            let mut selected = None;
            for (index, tier) in tiers.iter().enumerate() {
                budget.work(1)?;
                if tier.has_receiver_match() {
                    selected = Some(index);
                    break;
                }
            }
            match selected {
                Some(index) => tiers.take(budget, index),
                None => UfcsCandidates::new_in(budget),
            }
        })();
        tiers.finish(budget, result)
    }

    fn shadowed_candidates(
        &self,
        query: ReceiverQuery<'_>,
        receiver_use: ReceiverUse,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let tiers = self.receiver_candidate_tiers(query, budget)?;
        let mut shadowed = match UfcsCandidates::new_in(budget) {
            Ok(shadowed) => shadowed,
            Err(error) => return finish_error(budget, tiers, error),
        };
        let selected = (|| {
            let mut winner = None;
            for tier in tiers.iter() {
                budget.work(1)?;
                match (winner, tier.has_receiver_match()) {
                    (None, true) => winner = Some(!tier.is_empty()),
                    (Some(_), _) => shadowed.append(budget, tier)?,
                    (None, false) => {}
                }
            }
            Ok(winner == Some(true))
        })();
        let result = match selected {
            Ok(true) => self.restrict_to_use(shadowed, receiver_use, budget),
            Ok(false) => shadowed
                .retire_in(budget)
                .and_then(|()| UfcsCandidates::new_in(budget)),
            Err(error) => finish_error(budget, shadowed, error),
        };
        tiers.finish(budget, result)
    }

    fn restrict_to_use(
        &self,
        mut found: UfcsCandidates,
        receiver_use: ReceiverUse,
        budget: &dyn Budget,
    ) -> Result<UfcsCandidates> {
        let result = self.restrict_candidates_to_use(&mut found, receiver_use, budget);
        found.finish_build_in(budget, result)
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
        Unifier::with_temporary_in(budget, |probe, storage| {
            let args = probe.fresh_many_in(bounds.len(), budget, storage)?;
            budget.nodes(1)?;
            let mut remapped = RetirementPermit::new(budget, 1)?
                .create(HashMap::<u32, Ty>::new)
                .into_inner();
            let mut capacity = 0;
            let receiver = receiver.rewrite_vars_in(budget, |var| {
                budget.nodes(1)?;
                let mut key = RetirementPermit::new(budget, 1)?.create(|| var);
                budget.lookup(0)?;
                if let Some(found) = remapped.get(&*key.as_mut()) {
                    return finish_key_with_ty(budget, key, found.copy_prepaid_in(budget));
                }
                let required = remapped
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                budget.nodes(1)?;
                reserve_map(budget, &mut remapped, &mut capacity, required)?;
                let entry = RetirementPermit::new(budget, 1)?;
                let fresh = probe.fresh_in(budget, storage)?;
                let result = fresh.copy_prepaid_in(budget)?;
                let (key, fresh) = entry.create(|| (key.into_inner(), fresh)).into_inner();
                assert!(
                    remapped.insert(key, fresh).is_none(),
                    "a fresh receiver variable"
                );
                Ok(result)
            })?;
            let candidate = candidate.instantiate_in(&args, budget)?;
            let result = (|| {
                if !probe.is_compatible_in(&receiver, &candidate, budget, storage)? {
                    return Ok(ReceiverViability::Mismatch);
                }
                for (arg, wanted) in args.iter().zip(bounds) {
                    budget.work(1)?;
                    let arg = probe.known_in(arg, budget)?;
                    let holds = (|| {
                        for wanted in wanted {
                            budget.work(1)?;
                            if !traits::holds_from_in(
                                budget,
                                self,
                                module,
                                &arg,
                                *wanted,
                                caller_bounds,
                            )? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    })();
                    if !retire::finish(budget, arg, holds)? {
                        return Ok(ReceiverViability::MissingBound);
                    }
                }
                Ok(ReceiverViability::Viable)
            })();
            let result = retire::finish(budget, candidate, result);
            let result = retire::finish(budget, receiver, result);
            let result = retire::finish(budget, remapped, result);
            retire::finish(budget, args, result)
        })
    }

    fn receiver_candidate_tiers(
        &self,
        query: ReceiverQuery<'_>,
        budget: &dyn Budget,
    ) -> Result<CandidateTiers> {
        let ReceiverQuery {
            module,
            name,
            receiver,
            caller_bounds,
            scope,
        } = query;
        budget.work(1)?;
        let mut tiers = CandidateTiers::new_in(budget)?;
        if matches!(receiver, Ty::Error) {
            return Ok(tiers);
        }
        let result = (|| {
            budget.lookup(name.len() as u64)?;
            let local = match self.module(module).values.get(name) {
                Some(definition) => self.function_candidates_in(
                    module,
                    definition.fns(),
                    receiver,
                    caller_bounds,
                    budget,
                )?,
                None => UfcsCandidates::new_in(budget)?,
            };
            tiers.push(budget, local)?;

            let mut outer = FunctionBuffer::new_in(budget)?;
            let outer_result = (|| {
                if scope == ReceiverCandidateScope::Dot
                    && let Some(home) = self.receiver_home_module(receiver)
                    && home != module
                {
                    budget.lookup(name.len() as u64)?;
                    if let Some(definition) = self.module(home).values.get(name) {
                        for id in definition.fns() {
                            budget.work(1)?;
                            if self.fn_info(*id).public {
                                outer.push(budget, id)?;
                            }
                        }
                    }
                }
                budget.lookup(name.len() as u64)?;
                if let Some(prelude) = self.prelude_fns.get(name) {
                    for id in prelude {
                        budget.work(1)?;
                        if !contains(budget, outer.functions(), id)? {
                            outer.push(budget, id)?;
                        }
                    }
                }
                self.function_candidates_in(
                    module,
                    outer.functions(),
                    receiver,
                    caller_bounds,
                    budget,
                )
            })();
            let outer = outer.finish(budget, outer_result)?;
            tiers.push(budget, outer)?;

            let mut builtins = UfcsCandidates::new_in(budget)?;
            let builtins_result = (|| {
                budget.lookup(name.len() as u64)?;
                if let Some(ValueDef::Builtins(set)) = self.prelude_values.get(name) {
                    for id in set {
                        budget.work(1)?;
                        let sig = self.builtin(*id);
                        let Some(first) = sig.params.first() else {
                            continue;
                        };
                        let bounds = self.builtin_param_bounds_in(*id, budget)?;
                        let viability = self.receiver_viability(
                            module,
                            receiver,
                            first,
                            &bounds,
                            caller_bounds,
                            budget,
                        );
                        match retire::finish(budget, bounds, viability)? {
                            ReceiverViability::Mismatch => {}
                            ReceiverViability::MissingBound => {
                                builtins.builtin(budget, id, true)?
                            }
                            ReceiverViability::Viable => builtins.builtin(budget, id, false)?,
                        }
                    }
                }
                Ok(())
            })();
            let builtins = builtins.finish_build_in(budget, builtins_result)?;
            tiers.push(budget, builtins)?;
            Ok(())
        })();
        match result {
            Ok(()) => Ok(tiers),
            Err(error) => finish_error(budget, tiers, error),
        }
    }

    fn restrict_candidates_to_use(
        &self,
        found: &mut UfcsCandidates,
        receiver_use: ReceiverUse,
        budget: &dyn Budget,
    ) -> Result<()> {
        for functions in [&mut found.functions, &mut found.rejected_functions] {
            retain_candidates(budget, functions, |id| {
                receiver_use.accepts(
                    self.fn_info(*id)
                        .params
                        .first()
                        .is_some_and(|param| param.inout),
                )
            })?;
        }
        for builtins in [&mut found.builtins, &mut found.rejected_builtins] {
            retain_candidates(budget, builtins, |id| {
                receiver_use.accepts(self.builtin(*id).first_inout)
            })?;
        }
        Ok(())
    }

    fn receiver_home_module(&self, receiver: &Ty) -> Option<ModuleId> {
        match receiver {
            Ty::Struct(id, _) => Some(self.struct_info(*id).module),
            Ty::Enum(id, _) => Some(self.enum_info(*id).module),
            _ => None,
        }
    }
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

fn push_scalar<T: FixedRetirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    make: impl FnOnce() -> T,
) -> Result<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(admit_fixed(budget, make)?);
    Ok(())
}

fn finish_error<T: Retirement, R>(
    budget: &dyn Budget,
    owner: T,
    error: CompilerError,
) -> Result<R> {
    Err(retire::reject_owner(budget, owner, error))
}

fn push_transferred(
    budget: &dyn Budget,
    values: &mut Vec<UfcsCandidates>,
    capacity: &mut u64,
    value: UfcsCandidates,
) -> Result<()> {
    let result = (|| {
        budget.work(1)?;
        let required = values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, values, capacity, required)
    })();
    match result {
        Ok(()) => {
            values.push(value);
            Ok(())
        }
        Err(error) => finish_error(budget, value, error),
    }
}

fn finish_with_candidates<T: Retirement>(
    budget: &dyn Budget,
    owner: T,
    result: Result<UfcsCandidates>,
) -> Result<UfcsCandidates> {
    match result {
        Ok(result) => {
            retire::finish(budget, owner, Ok(()))?;
            Ok(result)
        }
        Err(error) => finish_error(budget, owner, error),
    }
}

fn finish_key_with_ty(
    budget: &dyn Budget,
    key: Prepaid<u32>,
    result: Result<PrepaidTy>,
) -> Result<PrepaidTy> {
    match result {
        Ok(result) => {
            retire::finish(budget, key.into_inner(), Ok(()))?;
            Ok(result)
        }
        Err(error) => Err(retire::reject_owner(budget, key.into_inner(), error)),
    }
}

fn retain_candidates<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    keep: impl Fn(&T) -> bool,
) -> Result<()> {
    let mut removed = 0u64;
    for value in values.iter() {
        budget.work(1)?;
        if !keep(value) {
            removed = removed
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    budget.work(removed)?;
    budget.poll()?;
    values.retain(keep);
    budget.poll()
}

#[cfg(test)]
mod tests;
