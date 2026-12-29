use std::collections::HashMap;
use std::fmt;

use crate::check::traits::{self, TraitSet};
use crate::check::transaction::retire::{self, FixedRetirement, Retirement, admit_fixed};
use crate::check::types::{Ty, Unifier};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    Prepaid, RetirementPermit, reserve_map, reserve_next, reserve_vec,
};
use wizir::ids::{BuiltinId, FnId, ModuleId};

use super::{PrepaidTy, ReceiverUse, ValueDef, World};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReceiverViability {
    Mismatch,
    MissingBound,
    Viable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverCandidateScope {
    Direct,
    Dot,
}

#[must_use = "inspect candidates through their typed accessors, then finish or retire the owner"]
pub(crate) struct UfcsCandidates {
    functions: Vec<FnId>,
    builtins: Vec<BuiltinId>,
    rejected_functions: Vec<FnId>,
    rejected_builtins: Vec<BuiltinId>,
    function_capacity: u64,
    builtin_capacity: u64,
    rejected_function_capacity: u64,
    rejected_builtin_capacity: u64,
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

    pub(in crate::check) fn selection(&self) -> UfcsSelection {
        match (self.functions.as_slice(), self.builtins.as_slice()) {
            ([], []) => UfcsSelection::None,
            ([id], []) => UfcsSelection::Function(*id),
            ([], [id]) => UfcsSelection::Builtin(*id),
            ([], [_, _, ..]) => UfcsSelection::MultipleBuiltins,
            _ => UfcsSelection::MultipleFunctions,
        }
    }

    pub(in crate::check) fn for_checking(mut self) -> Self {
        if self.is_empty() {
            std::mem::swap(&mut self.functions, &mut self.rejected_functions);
            std::mem::swap(&mut self.builtins, &mut self.rejected_builtins);
            std::mem::swap(
                &mut self.function_capacity,
                &mut self.rejected_function_capacity,
            );
            std::mem::swap(
                &mut self.builtin_capacity,
                &mut self.rejected_builtin_capacity,
            );
        }
        self
    }

    /// A labeled first argument leaves the functions that name their first parameter so, and no
    /// built-in.
    pub(in crate::check) fn keep_functions(
        &mut self,
        keep: impl Fn(FnId) -> Result<bool, CompilerError>,
    ) -> Result<(), CompilerError> {
        self.builtins.clear();
        self.rejected_builtins.clear();
        for set in [&mut self.functions, &mut self.rejected_functions] {
            let mut at = 0;
            while at < set.len() {
                if keep(set[at])? {
                    at += 1;
                } else {
                    set.remove(at);
                }
            }
        }
        Ok(())
    }

    pub(in crate::check) fn finish_in<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }

    pub(crate) fn use_in<R: Copy>(
        self,
        budget: &dyn Budget,
        use_candidates: impl FnOnce(&Self) -> Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        let result = use_candidates(&self);
        self.finish_in(budget, result)
    }

    pub(in crate::check) fn retire_in(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        self.finish_in(budget, Ok(()))
    }

    fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(5)?;
        Ok(RetirementPermit::new(budget, 5)?
            .create(|| Self {
                functions: Vec::new(),
                builtins: Vec::new(),
                rejected_functions: Vec::new(),
                rejected_builtins: Vec::new(),
                function_capacity: 0,
                builtin_capacity: 0,
                rejected_function_capacity: 0,
                rejected_builtin_capacity: 0,
            })
            .into_inner())
    }

    fn function(
        &mut self,
        budget: &dyn Budget,
        id: FnId,
        rejected: bool,
    ) -> Result<(), CompilerError> {
        let (values, capacity) = if rejected {
            (
                &mut self.rejected_functions,
                &mut self.rejected_function_capacity,
            )
        } else {
            (&mut self.functions, &mut self.function_capacity)
        };
        if !contains(budget, values, &id)? {
            push_scalar(budget, values, capacity, || id)?;
        }
        Ok(())
    }

    fn finish_build_in(
        self,
        budget: &dyn Budget,
        result: Result<(), CompilerError>,
    ) -> Result<Self, CompilerError> {
        match result {
            Ok(()) => Ok(self),
            Err(error) => finish_error(budget, self, error),
        }
    }

    fn has_receiver_match(&self) -> bool {
        !self.functions.is_empty()
            || !self.builtins.is_empty()
            || !self.rejected_functions.is_empty()
            || !self.rejected_builtins.is_empty()
    }

    fn builtin(
        &mut self,
        budget: &dyn Budget,
        id: BuiltinId,
        rejected: bool,
    ) -> Result<(), CompilerError> {
        let (values, capacity) = if rejected {
            (
                &mut self.rejected_builtins,
                &mut self.rejected_builtin_capacity,
            )
        } else {
            (&mut self.builtins, &mut self.builtin_capacity)
        };
        push_scalar(budget, values, capacity, || id)
    }

    fn append(&mut self, budget: &dyn Budget, other: &Self) -> Result<(), CompilerError> {
        for id in &other.functions {
            self.function(budget, *id, false)?;
        }
        for id in &other.rejected_functions {
            self.function(budget, *id, true)?;
        }
        for id in &other.builtins {
            self.builtin(budget, *id, false)?;
        }
        for id in &other.rejected_builtins {
            self.builtin(budget, *id, true)?;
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
            .finish_non_exhaustive()
    }
}

impl Retirement for UfcsCandidates {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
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
pub(in crate::check) enum UfcsSelection {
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
    fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(2)?;
        Ok(RetirementPermit::new(budget, 2)?
            .create(|| Self {
                values: Vec::new(),
                capacity: 0,
            })
            .into_inner())
    }

    fn push(&mut self, budget: &dyn Budget, value: UfcsCandidates) -> Result<(), CompilerError> {
        push_transferred(budget, &mut self.values, &mut self.capacity, value)
    }

    fn iter(&self) -> std::slice::Iter<'_, UfcsCandidates> {
        self.values.iter()
    }

    fn take(&mut self, budget: &dyn Budget, index: usize) -> Result<UfcsCandidates, CompilerError> {
        budget.work(1)?;
        Ok(self.values.swap_remove(index))
    }

    fn finish(
        self,
        budget: &dyn Budget,
        result: Result<UfcsCandidates, CompilerError>,
    ) -> Result<UfcsCandidates, CompilerError> {
        finish_with_candidates(budget, self, result)
    }
}

impl Retirement for CandidateTiers {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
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
    fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(2)?;
        Ok(RetirementPermit::new(budget, 2)?
            .create(|| Self {
                values: Vec::new(),
                capacity: 0,
            })
            .into_inner())
    }

    fn push(&mut self, budget: &dyn Budget, id: FnId) -> Result<(), CompilerError> {
        push_scalar(budget, &mut self.values, &mut self.capacity, || id)
    }

    fn functions(&self) -> &[FnId] {
        &self.values
    }

    fn finish(
        self,
        budget: &dyn Budget,
        result: Result<UfcsCandidates, CompilerError>,
    ) -> Result<UfcsCandidates, CompilerError> {
        finish_with_candidates(budget, self, result)
    }
}

impl Retirement for FunctionBuffer {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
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
    pub(in crate::check) fn ufcs_candidates_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
        self.receiver_candidates(
            budget,
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Dot,
            },
        )
    }

    pub(in crate::check) fn direct_receiver_candidates_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
        self.receiver_candidates(
            budget,
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Direct,
            },
        )
    }

    pub(in crate::check) fn shadowed_dot_candidates_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
        self.shadowed_candidates(
            budget,
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Dot,
            },
            receiver_use,
        )
    }

    pub(in crate::check) fn shadowed_direct_candidates_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
        self.shadowed_candidates(
            budget,
            ReceiverQuery {
                module,
                name,
                receiver,
                caller_bounds,
                scope: ReceiverCandidateScope::Direct,
            },
            ReceiverUse::Any,
        )
    }

    pub(crate) fn ufcs_candidates_for_use_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
        let found = self.ufcs_candidates_in(budget, module, name, receiver, caller_bounds)?;
        self.restrict_to_use(budget, found, receiver_use)
    }

    pub(in crate::check) fn ufcs_candidate_pool_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
    ) -> Result<UfcsCandidates, CompilerError> {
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
            Ok(())
        })();
        found.finish_build_in(budget, result)
    }

    pub(in crate::check) fn function_candidates_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        set: &[FnId],
        receiver: &Ty,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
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
                    budget,
                    module,
                    receiver,
                    &first.ty,
                    &info.bounds,
                    caller_bounds,
                )? {
                    ReceiverViability::Mismatch => {}
                    ReceiverViability::MissingBound => candidates.function(budget, *id, true)?,
                    ReceiverViability::Viable => candidates.function(budget, *id, false)?,
                }
            }
            Ok(())
        })();
        candidates.finish_build_in(budget, result)
    }

    fn receiver_candidates(
        &self,
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
    ) -> Result<UfcsCandidates, CompilerError> {
        let mut tiers = self.receiver_candidate_tiers(budget, query)?;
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
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
        receiver_use: ReceiverUse,
    ) -> Result<UfcsCandidates, CompilerError> {
        let tiers = self.receiver_candidate_tiers(budget, query)?;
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
            Ok(true) => self.restrict_to_use(budget, shadowed, receiver_use),
            Ok(false) => shadowed
                .retire_in(budget)
                .and_then(|()| UfcsCandidates::new_in(budget)),
            Err(error) => finish_error(budget, shadowed, error),
        };
        tiers.finish(budget, result)
    }

    fn restrict_to_use(
        &self,
        budget: &dyn Budget,
        mut found: UfcsCandidates,
        receiver_use: ReceiverUse,
    ) -> Result<UfcsCandidates, CompilerError> {
        let result = self.restrict_candidates_to_use(budget, &mut found, receiver_use);
        found.finish_build_in(budget, result)
    }

    fn receiver_viability(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        receiver: &Ty,
        candidate: &Ty,
        bounds: &[TraitSet],
        caller_bounds: &[TraitSet],
    ) -> Result<ReceiverViability, CompilerError> {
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
                    let holds = self.holds_every_bound(budget, module, &arg, wanted, caller_bounds);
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
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
    ) -> Result<CandidateTiers, CompilerError> {
        budget.work(1)?;
        let mut tiers = CandidateTiers::new_in(budget)?;
        if matches!(query.receiver, Ty::Error) {
            return Ok(tiers);
        }
        let result = (|| {
            if matches!(query.receiver, Ty::Var(_)) {
                return tiers.push(budget, self.united_receiver_tier(budget, query)?);
            }
            tiers.push(budget, self.local_receiver_tier(budget, query)?)?;
            tiers.push(budget, self.outer_receiver_tier(budget, query)?)?;
            tiers.push(budget, self.builtin_receiver_tier(budget, query)?)?;
            Ok(())
        })();
        match result {
            Ok(()) => Ok(tiers),
            Err(error) => finish_error(budget, tiers, error),
        }
    }

    fn restrict_candidates_to_use(
        &self,
        budget: &dyn Budget,
        found: &mut UfcsCandidates,
        receiver_use: ReceiverUse,
    ) -> Result<(), CompilerError> {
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
                receiver_use.accepts(self.builtin(*id).written.first_inout)
            })?;
        }
        Ok(())
    }

    fn holds_every_bound(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        arg: &Ty,
        wanted: &TraitSet,
        caller_bounds: &[TraitSet],
    ) -> Result<bool, CompilerError> {
        for wanted in wanted {
            budget.work(1)?;
            if !traits::holds_from_in(budget, self, module, arg, *wanted, caller_bounds)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// A receiver whose type is not known yet fits every group, so no group may shadow another.
    fn united_receiver_tier(
        &self,
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
    ) -> Result<UfcsCandidates, CompilerError> {
        let mut united = self.local_receiver_tier(budget, query)?;
        let result = (|| {
            let outer = self.outer_receiver_tier(budget, query)?;
            let appended = united.append(budget, &outer);
            outer.finish_in(budget, appended)?;
            let builtins = self.builtin_receiver_tier(budget, query)?;
            let appended = united.append(budget, &builtins);
            builtins.finish_in(budget, appended)
        })();
        united.finish_build_in(budget, result)
    }

    fn local_receiver_tier(
        &self,
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
    ) -> Result<UfcsCandidates, CompilerError> {
        budget.lookup(query.name.len() as u64)?;
        match self.module(query.module).values.get(query.name) {
            Some(definition) => self.function_candidates_in(
                budget,
                query.module,
                definition.fns(),
                query.receiver,
                query.caller_bounds,
            ),
            None => UfcsCandidates::new_in(budget),
        }
    }

    fn outer_receiver_tier(
        &self,
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
    ) -> Result<UfcsCandidates, CompilerError> {
        let ReceiverQuery {
            module,
            name,
            receiver,
            caller_bounds,
            scope,
        } = query;
        let mut outer = FunctionBuffer::new_in(budget)?;
        let outer_result = (|| {
            budget.lookup(name.len() as u64)?;
            let local = self
                .module(module)
                .values
                .get(name)
                .map_or(&[][..], ValueDef::fns);
            if scope == ReceiverCandidateScope::Dot
                && let Some(home) = self.receiver_home_module(receiver)
                && home != module
            {
                budget.lookup(name.len() as u64)?;
                if let Some(definition) = self.module(home).values.get(name) {
                    for id in definition.fns() {
                        budget.work(1)?;
                        if self.fn_info(*id).public && !contains(budget, local, id)? {
                            outer.push(budget, *id)?;
                        }
                    }
                }
            }
            budget.lookup(name.len() as u64)?;
            if let Some(prelude) = self.prelude_fns.get(name) {
                for id in prelude {
                    budget.work(1)?;
                    if !contains(budget, local, id)? && !contains(budget, outer.functions(), id)? {
                        outer.push(budget, *id)?;
                    }
                }
            }
            self.function_candidates_in(budget, module, outer.functions(), receiver, caller_bounds)
        })();
        outer.finish(budget, outer_result)
    }

    fn builtin_receiver_tier(
        &self,
        budget: &dyn Budget,
        query: ReceiverQuery<'_>,
    ) -> Result<UfcsCandidates, CompilerError> {
        budget.lookup(query.name.len() as u64)?;
        let mut set: Vec<BuiltinId> = match self.prelude_values.get(query.name) {
            Some(ValueDef::Builtins(set)) => set.clone(),
            _ => Vec::new(),
        };
        if query.scope == ReceiverCandidateScope::Dot
            && let Some(home) = self.receiver_home_module(query.receiver)
        {
            budget.lookup(query.name.len() as u64)?;
            if let Some(ValueDef::Builtins(own)) = self.module(home).values.get(query.name) {
                for id in own {
                    budget.work(1)?;
                    if !set.contains(id) {
                        set.push(*id);
                    }
                }
            }
        }
        self.builtin_candidates_in(
            budget,
            query.module,
            &set,
            query.receiver,
            query.caller_bounds,
        )
    }

    pub(in crate::check) fn builtin_candidates_in(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        set: &[BuiltinId],
        receiver: &Ty,
        caller_bounds: &[TraitSet],
    ) -> Result<UfcsCandidates, CompilerError> {
        let mut builtins = UfcsCandidates::new_in(budget)?;
        let builtins_result = (|| {
            for id in set {
                budget.work(1)?;
                let sig = self.builtin(*id);
                let Some(first) = sig.params.first() else {
                    continue;
                };
                let bounds = self.builtin_param_bounds_in(*id, budget)?;
                let viability = self.receiver_viability(
                    budget,
                    module,
                    receiver,
                    first,
                    &bounds,
                    caller_bounds,
                );
                match retire::finish(budget, bounds, viability)? {
                    ReceiverViability::Mismatch => {}
                    ReceiverViability::MissingBound => builtins.builtin(budget, *id, true)?,
                    ReceiverViability::Viable => builtins.builtin(budget, *id, false)?,
                }
            }
            Ok(())
        })();
        builtins.finish_build_in(budget, builtins_result)
    }

    fn receiver_home_module(&self, receiver: &Ty) -> Option<ModuleId> {
        match receiver {
            Ty::Struct(id, _) => Some(self.struct_info(*id).module),
            Ty::Enum(id, _) => Some(self.enum_info(*id).module),
            _ => None,
        }
    }
}

fn contains<T: PartialEq>(
    budget: &dyn Budget,
    values: &[T],
    value: &T,
) -> Result<bool, CompilerError> {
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
) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    reserve_next(budget, values, capacity)?;
    values.push(admit_fixed(budget, make)?);
    Ok(())
}

fn finish_error<T: Retirement, R>(
    budget: &dyn Budget,
    owner: T,
    error: CompilerError,
) -> Result<R, CompilerError> {
    Err(retire::reject_owner(budget, owner, error))
}

fn push_transferred(
    budget: &dyn Budget,
    values: &mut Vec<UfcsCandidates>,
    capacity: &mut u64,
    value: UfcsCandidates,
) -> Result<(), CompilerError> {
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
    result: Result<UfcsCandidates, CompilerError>,
) -> Result<UfcsCandidates, CompilerError> {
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
    result: Result<PrepaidTy, CompilerError>,
) -> Result<PrepaidTy, CompilerError> {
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
) -> Result<(), CompilerError> {
    let mut removed = 0u64;
    for value in &*values {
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
