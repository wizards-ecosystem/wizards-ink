use std::cell::Cell;

use super::materialize::Materializer;
use super::walk::{self, Rewrite};
use super::{Ty, Unifier};

pub(crate) struct UnifierStorage {
    pub(super) bindings: Cell<u64>,
    pub(super) trail: Cell<u64>,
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
    pub(super) fn fresh_with<M: Materializer>(
        &mut self,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Ty, M::Error> {
        materializer.work(1)?;
        let index = materializer.index(self.bindings.len())?;
        materializer.nodes(2)?;
        UnifierStorage::grow(materializer, &mut self.bindings, &storage.bindings, 1)?;
        self.bindings.push(None);
        Ok(Ty::Var(index))
    }

    pub(super) fn fresh_many_with<M: Materializer>(
        &mut self,
        count: usize,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Vec<Ty>, M::Error> {
        let mut result = Vec::new();
        materializer.grow(&mut result, &mut 0, count)?;
        for _ in 0..count {
            materializer.work(1)?;
            result.push(self.fresh_with(materializer, storage)?);
        }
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

    pub(super) fn shallow_with<M: Materializer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        walk::copy(self.shallow_ref_with(ty, materializer)?, materializer)
    }

    pub(super) fn resolve_with<M: Materializer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        walk::rebuild_with(ty, materializer, |ty| {
            Ok(match self.shallow_ref_with(ty, materializer)? {
                Ty::Var(_) => {
                    materializer.nodes(1)?;
                    Rewrite::Replace(Ty::Error)
                }
                ty => Rewrite::Descend(ty),
            })
        })
    }

    pub(super) fn known_with<M: Materializer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        walk::rebuild_with(ty, materializer, |ty| {
            Ok(Rewrite::Descend(self.shallow_ref_with(ty, materializer)?))
        })
    }

    pub(super) fn mark_with<M: Materializer>(
        &mut self,
        ty: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<(), M::Error> {
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        materializer.frame(&mut pending, &mut pending_capacity, || ty)?;
        let mut variables = Vec::new();
        let mut variables_capacity = 0;
        while !pending.is_empty() {
            materializer.work(1)?;
            let ty = pending.pop().expect("a pending mark type");
            let ty = self.shallow_ref_with(ty, materializer)?;
            match ty {
                Ty::Var(var) => {
                    materializer.push(&mut variables, &mut variables_capacity, *var)?;
                }
                _ => children(materializer, &mut pending, &mut pending_capacity, ty)?,
            }
        }
        for var in variables {
            materializer.work(1)?;
            if self.bindings[var as usize].is_none() {
                materializer.nodes(1)?;
                self.set_with(var, Some(Ty::Error), materializer, storage)?;
            }
        }
        Ok(())
    }

    pub(super) fn size_exceeds_with<M: Materializer>(
        &self,
        ty: &Ty,
        limit: usize,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        materializer.frame(&mut pending, &mut capacity, || ty)?;
        let mut remaining = limit;
        while !pending.is_empty() {
            materializer.work(1)?;
            let ty = pending.pop().expect("a pending size type");
            if remaining == 0 {
                return Ok(true);
            }
            remaining -= 1;
            children(
                materializer,
                &mut pending,
                &mut capacity,
                self.shallow_ref_with(ty, materializer)?,
            )?;
        }
        Ok(false)
    }

    pub(super) fn is_resolved_with<M: Materializer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        materializer.frame(&mut pending, &mut capacity, || ty)?;
        while !pending.is_empty() {
            materializer.work(1)?;
            let ty = pending.pop().expect("a pending resolution type");
            let ty = self.shallow_ref_with(ty, materializer)?;
            if matches!(ty, Ty::Var(_)) {
                return Ok(false);
            }
            children(materializer, &mut pending, &mut capacity, ty)?;
        }
        Ok(true)
    }

    pub(super) fn occurs_with<M: Materializer>(
        &self,
        var: u32,
        ty: &Ty,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        materializer.frame(&mut pending, &mut capacity, || ty)?;
        while !pending.is_empty() {
            materializer.work(1)?;
            let ty = pending.pop().expect("a pending occurrence type");
            let ty = self.shallow_ref_with(ty, materializer)?;
            if matches!(ty, Ty::Var(found) if *found == var) {
                return Ok(true);
            }
            children(materializer, &mut pending, &mut capacity, ty)?;
        }
        Ok(false)
    }

    pub(super) fn set_with<M: Materializer>(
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
        }
        let old = std::mem::replace(&mut self.bindings[var as usize], binding);
        if self.transactions > 0 {
            self.trail.push((var, old));
        }
        Ok(())
    }

    pub(super) fn probe_with<M: Materializer>(
        &self,
        left: &Ty,
        right: &Ty,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        materializer.nodes(1)?;
        let mut scratch = Self::default();
        let storage = UnifierStorage::new(&scratch);
        UnifierStorage::grow(
            materializer,
            &mut scratch.bindings,
            &storage.bindings,
            self.bindings.len(),
        )?;
        for binding in &self.bindings {
            materializer.work(1)?;
            materializer.nodes(1)?;
            let binding = match binding {
                Some(ty) => Some(walk::copy(ty, materializer)?),
                None => None,
            };
            scratch.bindings.push(binding);
        }
        Ok(scratch
            .unify_with(left, right, materializer, &storage)?
            .is_ok())
    }

    pub(super) fn join_with<M: Materializer>(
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

fn children<'a, M: Materializer>(
    materializer: &M,
    pending: &mut Vec<&'a Ty>,
    capacity: &mut u64,
    ty: &'a Ty,
) -> Result<(), M::Error> {
    for child in ty.children().rev() {
        materializer.work(1)?;
        materializer.frame(pending, capacity, || child)?;
    }
    Ok(())
}
