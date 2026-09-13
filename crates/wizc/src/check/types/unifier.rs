use std::cell::Cell;

use super::materialize::{Materializer, PrepaidWorkspace, Producer};
use super::walk::{self, Rewrite};
use super::{Ty, Unifier};

pub(crate) struct UnifierStorage {
    pub(super) bindings: Cell<u64>,
    pub(super) trail: Cell<u64>,
}

struct MarkPlan {
    variables: Vec<u32>,
    capacity: u64,
}

impl MarkPlan {
    fn new_for<M: Producer>(materializer: &M) -> Result<Self, M::Error> {
        materializer.nodes(1)?;
        materializer.prepay_retirement(1)?;
        Ok(Self {
            variables: Vec::new(),
            capacity: 0,
        })
    }

    fn remember<M: Producer>(&mut self, materializer: &M, variable: u32) -> Result<(), M::Error> {
        for seen in &self.variables {
            materializer.work(1)?;
            if *seen == variable {
                materializer.poll()?;
                return Ok(());
            }
        }
        materializer.work(1)?;
        materializer.nodes(1)?;
        materializer.grow(&mut self.variables, &mut self.capacity, 1)?;
        materializer.prepay_retirement(1)?;
        self.variables.push(variable);
        Ok(())
    }

    fn publish<M: Producer>(
        self,
        unifier: &mut Unifier,
        materializer: &M,
        storage: &UnifierStorage,
        discovered: Result<(), M::Error>,
    ) -> Result<(), M::Error> {
        let count = self.variables.len();
        let prepared = (|| {
            discovered?;
            materializer.nodes(count)?;
            let transactional = unifier.transactions > 0;
            if transactional && count != 0 {
                materializer.nodes(count)?;
                UnifierStorage::grow(materializer, &mut unifier.trail, &storage.trail, count)?;
            }
            for &variable in &self.variables {
                materializer.work(1)?;
                assert!(
                    matches!(unifier.bindings.get(variable as usize), Some(None)),
                    "a planned free type variable"
                );
                materializer.prepay_retirement(1)?;
                if transactional {
                    materializer.prepay_retirement(3)?;
                }
            }
            materializer.work(count)
        })();
        if let Err(error) = prepared {
            let stopped = materializer.poll();
            drop(self);
            stopped?;
            return Err(error);
        }

        let retirement = (|| {
            materializer.poll()?;
            materializer.work(1)?;
            materializer.work(count)?;
            materializer.poll()
        })();
        if let Err(error) = retirement {
            drop(self);
            return Err(error);
        }
        for variable in self.variables {
            unifier.publish_prepared_binding(variable, Some(Ty::Error));
        }
        Ok(())
    }
}

impl UnifierStorage {
    pub(crate) fn new(unifier: &Unifier) -> Self {
        assert!(unifier.bindings.is_empty());
        assert!(!unifier.has_open_transaction());
        Self::empty()
    }

    pub(super) fn empty() -> Self {
        Self {
            bindings: Cell::new(0),
            trail: Cell::new(0),
        }
    }

    fn grow<M: Materializer, T>(
        materializer: &M,
        values: &mut Vec<T>,
        capacity: &Cell<u64>,
        additional: usize,
    ) -> Result<(), M::Error> {
        let mut logical = capacity.get();
        let result = materializer.grow(values, &mut logical, additional);
        capacity.set(logical);
        result
    }
}

impl Unifier {
    pub(super) fn new_with<M: Producer>(materializer: &M) -> Result<Self, M::Error> {
        materializer.work(1)?;
        materializer.nodes(1)?;
        materializer.prepay_retirement(3)?;
        let unifier = Self::default();
        materializer.poll()?;
        Ok(unifier)
    }

    pub(super) fn with_temporary_with<M: Producer, R: Copy>(
        materializer: &M,
        run: impl FnOnce(&mut Self, &UnifierStorage) -> Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        let mut temporary = Self::new_with(materializer)?;
        let storage = UnifierStorage::new(&temporary);
        let result = run(&mut temporary, &storage);
        finish_temporary(temporary, materializer, result)
    }

    pub(super) fn retirement_work_with<M: Producer>(
        &self,
        materializer: &M,
    ) -> Result<usize, M::Error> {
        materializer.work(3)?;
        let mut work = 3;
        for binding in &self.bindings {
            materializer.work(1)?;
            work = materializer.add(work, 1)?;
            if let Some(ty) = binding {
                work = materializer.add(work, ty.retirement_work_for(materializer)?)?;
            }
        }
        for (_, binding) in &self.trail {
            materializer.work(3)?;
            work = materializer.add(work, 3)?;
            if let Some(ty) = binding {
                work = materializer.add(work, ty.retirement_work_for(materializer)?)?;
            }
        }
        materializer.poll()?;
        Ok(work)
    }

    pub(super) fn fresh_with<M: Producer>(
        &mut self,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Ty, M::Error> {
        materializer.work(1)?;
        let index = materializer.index(self.bindings.len())?;
        materializer.nodes(2)?;
        UnifierStorage::grow(materializer, &mut self.bindings, &storage.bindings, 1)?;
        materializer.prepay_retirement(1)?;
        materializer.prepay_retirement(1)?;
        materializer.poll()?;
        self.bindings.push(None);
        Ok(Ty::Var(index))
    }

    pub(super) fn fresh_many_with<M: Producer>(
        &mut self,
        count: usize,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Vec<Ty>, M::Error> {
        materializer.work(1)?;
        materializer.nodes(1)?;
        materializer.prepay_retirement(1)?;
        let start = self.bindings.len();
        let end = materializer.add(start, count)?;
        if count > 0 {
            materializer.index(end.checked_sub(1).expect("a nonempty type variable range"))?;
        }
        let mut result = Vec::new();
        let mut result_capacity = 0;
        materializer.grow(&mut result, &mut result_capacity, count)?;
        UnifierStorage::grow(materializer, &mut self.bindings, &storage.bindings, count)?;
        for _ in 0..count {
            materializer.work(2)?;
            materializer.nodes(2)?;
            materializer.prepay_retirement(1)?;
            materializer.prepay_retirement(1)?;
        }
        materializer.poll()?;
        for index in start..end {
            result.push(Ty::Var(
                u32::try_from(index).expect("a validated type variable index"),
            ));
        }
        self.bindings.resize_with(end, || None);
        Ok(result)
    }

    pub(super) fn shallow_ref_with<'a, M: Materializer>(
        &'a self,
        mut ty: &'a Ty,
        materializer: &M,
    ) -> Result<&'a Ty, M::Error> {
        loop {
            materializer.work(1)?;
            let Ty::Var(var) = ty else { return Ok(ty) };
            match &self.bindings[*var as usize] {
                Some(bound) => ty = bound,
                None => return Ok(ty),
            }
        }
    }

    pub(super) fn shallow_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        walk::copy(self.shallow_ref_with(ty, materializer)?, materializer)
    }

    pub(super) fn resolve_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        walk::rebuild_with(ty, materializer, |ty| {
            Ok(match self.shallow_ref_with(ty, materializer)? {
                Ty::Var(_) => {
                    materializer.nodes(1)?;
                    Rewrite::materialized_error(materializer)?
                }
                ty => Rewrite::Descend(ty),
            })
        })
    }

    pub(super) fn resolve_prepaid_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<super::PrepaidTy, M::Error> {
        walk::rebuild_prepaid(ty, materializer, |ty| {
            Ok(match self.shallow_ref_with(ty, materializer)? {
                Ty::Var(_) => {
                    materializer.nodes(1)?;
                    Rewrite::materialized_error(materializer)?
                }
                ty => Rewrite::Descend(ty),
            })
        })
    }

    pub(super) fn known_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        walk::rebuild_with(ty, materializer, |ty| {
            Ok(Rewrite::Descend(self.shallow_ref_with(ty, materializer)?))
        })
    }

    pub(super) fn mark_with<M: Producer>(
        &mut self,
        ty: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<(), M::Error> {
        let mut pending = PrepaidWorkspace::new_for(materializer)?;
        let mut plan = MarkPlan::new_for(materializer)?;
        let discovered = (|| {
            pending.frame(materializer, || ty)?;
            while !pending.is_empty() {
                materializer.work(1)?;
                let ty = pending.pop(materializer)?.expect("a pending mark type");
                let ty = self.shallow_ref_with(ty, materializer)?;
                match ty {
                    Ty::Var(variable) => plan.remember(materializer, *variable)?,
                    _ => schedule_read_children(materializer, &mut pending, ty)?,
                }
            }
            Ok(())
        })();
        let discovered = pending.finish(materializer, discovered);
        plan.publish(self, materializer, storage, discovered)
    }

    pub(super) fn size_exceeds_with<M: Producer>(
        &self,
        ty: &Ty,
        limit: usize,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(materializer)?;
        let result = (|| {
            pending.frame(materializer, || ty)?;
            let mut remaining = limit;
            while !pending.is_empty() {
                materializer.work(1)?;
                let ty = pending.pop(materializer)?.expect("a pending size type");
                if remaining == 0 {
                    return Ok(true);
                }
                remaining -= 1;
                schedule_read_children(
                    materializer,
                    &mut pending,
                    self.shallow_ref_with(ty, materializer)?,
                )?;
            }
            Ok(false)
        })();
        pending.finish(materializer, result)
    }

    pub(super) fn is_resolved_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(materializer)?;
        let result = (|| {
            pending.frame(materializer, || ty)?;
            while !pending.is_empty() {
                materializer.work(1)?;
                let ty = pending
                    .pop(materializer)?
                    .expect("a pending resolution type");
                let ty = self.shallow_ref_with(ty, materializer)?;
                if matches!(ty, Ty::Var(_)) {
                    return Ok(false);
                }
                schedule_read_children(materializer, &mut pending, ty)?;
            }
            Ok(true)
        })();
        pending.finish(materializer, result)
    }

    pub(super) fn occurs_with<M: Producer>(
        &self,
        var: u32,
        ty: &Ty,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(materializer)?;
        let result = (|| {
            pending.frame(materializer, || ty)?;
            while !pending.is_empty() {
                materializer.work(1)?;
                let ty = pending
                    .pop(materializer)?
                    .expect("a pending occurrence type");
                let ty = self.shallow_ref_with(ty, materializer)?;
                if matches!(ty, Ty::Var(found) if *found == var) {
                    return Ok(true);
                }
                schedule_read_children(materializer, &mut pending, ty)?;
            }
            Ok(false)
        })();
        pending.finish(materializer, result)
    }

    pub(super) fn set_with<M: Producer>(
        &mut self,
        var: u32,
        binding: Option<Ty>,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<(), M::Error> {
        materializer.work(1)?;
        if self.transactions > 0 {
            materializer.nodes(1)?;
            UnifierStorage::grow(materializer, &mut self.trail, &storage.trail, 1)?;
            materializer.prepay_retirement(3)?;
            materializer.poll()?;
            self.publish_prepared_binding(var, binding);
            return Ok(());
        }
        let retirement = match &self.bindings[var as usize] {
            Some(old) => Some(old.retirement_work_for(materializer)?),
            None => None,
        };
        if let Some(work) = retirement {
            materializer.work(work)?;
        }
        materializer.poll()?;
        self.publish_prepared_binding(var, binding);
        Ok(())
    }

    fn publish_prepared_binding(&mut self, var: u32, binding: Option<Ty>) {
        let old = replace_binding(&mut self.bindings[var as usize], binding);
        if self.transactions > 0 {
            self.trail.push((var, old));
        } else {
            drop(old);
        }
    }

    pub(super) fn probe_with<M: Producer>(
        &self,
        left: &Ty,
        right: &Ty,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        Self::with_temporary_with(materializer, |scratch, storage| {
            UnifierStorage::grow(
                materializer,
                &mut scratch.bindings,
                &storage.bindings,
                self.bindings.len(),
            )?;
            for binding in &self.bindings {
                materializer.work(1)?;
                materializer.nodes(1)?;
                materializer.prepay_retirement(1)?;
                let binding = match binding {
                    Some(ty) => Some(walk::copy(ty, materializer)?),
                    None => None,
                };
                materializer.poll()?;
                scratch.bindings.push(binding);
            }
            scratch
                .unify_owned_with(left, right, materializer, storage)?
                .into_compatibility(materializer)
        })
    }

    pub(super) fn join_with<M: Producer>(
        &self,
        left: &Ty,
        right: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        let chosen = if matches!(self.shallow_ref_with(left, materializer)?, Ty::Never) {
            right
        } else {
            left
        };
        walk::copy(chosen, materializer)
    }
}

fn finish_temporary<M: Producer, R>(
    temporary: Unifier,
    materializer: &M,
    result: Result<R, M::Error>,
) -> Result<R, M::Error> {
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            let stopped = materializer.poll();
            drop(temporary);
            stopped?;
            return Err(error);
        }
    };
    let retirement = (|| {
        let work = temporary.retirement_work_with(materializer)?;
        materializer.work(work)?;
        materializer.poll()
    })();
    match retirement {
        Ok(()) => {
            drop(temporary);
            Ok(result)
        }
        Err(error) => {
            let stopped = materializer.poll();
            drop(temporary);
            stopped?;
            Err(error)
        }
    }
}

fn replace_binding(slot: &mut Option<Ty>, binding: Option<Ty>) -> Option<Ty> {
    match (slot.as_mut(), binding) {
        (Some(old), Some(binding)) => Some(std::mem::replace(old, binding)),
        (Some(_), None) => slot.take(),
        (None, Some(binding)) => {
            *slot = Some(binding);
            None
        }
        (None, None) => None,
    }
}

fn schedule_read_children<'a, M: Producer>(
    materializer: &M,
    pending: &mut PrepaidWorkspace<&'a Ty>,
    ty: &'a Ty,
) -> Result<(), M::Error> {
    for child in ty.children().rev() {
        materializer.work(1)?;
        pending.frame(materializer, || child)?;
    }
    Ok(())
}
