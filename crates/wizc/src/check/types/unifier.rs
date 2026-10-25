use std::cell::Cell;

use super::materialize::{Materializer, PrepaidWorkspace, Producer};
use super::walk::{self, Rewrite};
use super::{Row, Ty, Unifier};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Slot {
    Variable(Option<Ty>),
    Term {
        ty: Ty,
        fingerprint: u64,
        previous: Option<u32>,
    },
    /// A row variable, which `Row::Var` names and no type does.
    Row(Option<Row>),
}

impl Slot {
    pub(super) fn variable(&self) -> &Option<Ty> {
        match self {
            Self::Variable(value) => value,
            Self::Term { .. } => panic!("an immutable term is not a unification variable"),
            Self::Row(_) => panic!("a row variable is not a type variable"),
        }
    }

    fn variable_mut(&mut self) -> &mut Option<Ty> {
        match self {
            Self::Variable(value) => value,
            Self::Term { .. } => panic!("an immutable term cannot be bound"),
            Self::Row(_) => panic!("a row variable is not a type variable"),
        }
    }
}

pub(crate) struct UnifierStorage {
    pub(super) bindings: Cell<u64>,
    pub(super) trail: Cell<u64>,
    pub(super) row_trail: Cell<u64>,
    pub(super) term_heads: Cell<u64>,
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
        settled: fn() -> Ty,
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
                    matches!(
                        unifier.bindings.get(variable as usize),
                        Some(Slot::Variable(None))
                    ),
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
            unifier.publish_prepared_binding(variable, Some(settled()));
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
            row_trail: Cell::new(0),
            term_heads: Cell::new(0),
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
    #[cfg(test)]
    pub(in crate::check) fn shared_term_count(&self) -> usize {
        self.bindings
            .iter()
            .filter(|slot| matches!(slot, Slot::Term { .. }))
            .count()
    }

    pub(super) fn intern_with<M: Producer>(
        &mut self,
        ty: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Ty, M::Error> {
        walk::rebuild_nominals(
            ty,
            materializer,
            |ty| Ok(Rewrite::Descend(ty)),
            Ok,
            Ok,
            walk::copy_row,
            |value| self.intern_node(value, materializer, storage),
        )
        .map(super::PrepaidTy::transfer)
    }

    fn intern_node<M: Producer>(
        &mut self,
        value: super::PrepaidTy,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<super::PrepaidTy, M::Error> {
        use std::hash::{Hash, Hasher};
        let ty = value.as_ref();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        materializer.work(1)?;
        std::mem::discriminant(ty).hash(&mut hash);
        match ty {
            Ty::Struct(id, _) => id.hash(&mut hash),
            Ty::Enum(id, _) => id.hash(&mut hash),
            Ty::Tuple(_)
            | Ty::List(_)
            | Ty::Map(_, _)
            | Ty::Set(_)
            | Ty::Deque(_)
            | Ty::Heap(_)
            | Ty::Fn(..)
            | Ty::Task(_)
            | Ty::Chan(_) => {}
            _ => return Ok(value),
        }
        for child in ty.children() {
            materializer.work(1)?;
            std::mem::discriminant(child).hash(&mut hash);
            match child {
                Ty::Var(id) | Ty::Param(id) => id.hash(&mut hash),
                Ty::Fixed(kind) => kind.hash(&mut hash),
                Ty::Raw(kind) => kind.hash(&mut hash),
                Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Bytes | Ty::Never | Ty::Error => {}
                _ => unreachable!("interned children are scalar references"),
            }
        }
        if let Ty::Fn(_, _, row) = ty {
            materializer.work(row.work())?;
            row.hash(&mut hash);
        }
        let fingerprint = hash.finish();
        self.intern_fingerprint(value, fingerprint, materializer, storage)
    }

    pub(super) fn intern_fingerprint<M: Producer>(
        &mut self,
        value: super::PrepaidTy,
        fingerprint: u64,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<super::PrepaidTy, M::Error> {
        let ty = value.as_ref();
        materializer.work(4)?;
        let previous = self.term_heads.get(&fingerprint).copied();
        let mut cursor = previous;
        while let Some(index) = cursor {
            materializer.work(1)?;
            let Slot::Term {
                ty: existing,
                previous,
                ..
            } = &self.bindings[index as usize]
            else {
                unreachable!("a canonical bucket contains immutable terms")
            };
            if walk::equal(ty, existing, materializer)? {
                let reference = super::PrepaidTy::new(materializer, || Ty::Var(index))?;
                let work = ty.retirement_work_for(materializer)?;
                materializer.work(work)?;
                materializer.poll()?;
                drop(value);
                return Ok(reference);
            }
            cursor = *previous;
        }
        let index = materializer.index(self.bindings.len())?;
        materializer.nodes(1)?;
        materializer.prepay_retirement(8)?;
        UnifierStorage::grow(materializer, &mut self.bindings, &storage.bindings, 1)?;
        if previous.is_none() {
            materializer.nodes(1)?;
            materializer.prepay_retirement(2)?;
            let mut capacity = storage.term_heads.get();
            let result = materializer.grow_map(&mut self.term_heads, &mut capacity, 1);
            storage.term_heads.set(capacity);
            result?;
        }
        let reference = super::PrepaidTy::new(materializer, || Ty::Var(index))?;
        materializer.work(5)?;
        materializer.poll()?;
        self.bindings.push(Slot::Term {
            ty: value.transfer(),
            fingerprint,
            previous,
        });
        self.term_heads.insert(fingerprint, index);
        Ok(reference)
    }

    pub(super) fn new_with<M: Producer>(materializer: &M) -> Result<Self, M::Error> {
        materializer.work(1)?;
        materializer.nodes(1)?;
        materializer.prepay_retirement(4)?;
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
        materializer.work(4)?;
        let mut work = 4;
        for binding in &self.bindings {
            materializer.work(1)?;
            work = materializer.add(work, 1)?;
            match binding {
                Slot::Variable(Some(ty)) => {
                    work = materializer.add(work, ty.retirement_work_for(materializer)?)?;
                }
                Slot::Term { ty, .. } => {
                    materializer.work(3)?;
                    work = materializer.add(work, 3)?;
                    work = materializer.add(work, ty.retirement_work_for(materializer)?)?;
                }
                Slot::Row(Some(row)) => {
                    work = materializer.add(work, row.retirement_work())?;
                }
                Slot::Variable(None) | Slot::Row(None) => {}
            }
        }
        if !self.term_heads.is_empty() {
            let entries = materializer.add(self.term_heads.len(), self.term_heads.len())?;
            materializer.work(entries)?;
            work = materializer.add(work, entries)?;
        }
        for (_, binding) in &self.trail {
            materializer.work(3)?;
            work = materializer.add(work, 3)?;
            if let Some(ty) = binding {
                work = materializer.add(work, ty.retirement_work_for(materializer)?)?;
            }
        }
        for (_, binding) in &self.row_trail {
            materializer.work(3)?;
            work = materializer.add(work, 3)?;
            if let Some(row) = binding {
                work = materializer.add(work, row.retirement_work())?;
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
        self.bindings.push(Slot::Variable(None));
        Ok(Ty::Var(index))
    }

    pub(super) fn fresh_row_with<M: Producer>(
        &mut self,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Row, M::Error> {
        materializer.work(1)?;
        let index = materializer.index(self.bindings.len())?;
        materializer.nodes(1)?;
        UnifierStorage::grow(materializer, &mut self.bindings, &storage.bindings, 1)?;
        materializer.prepay_retirement(1)?;
        materializer.poll()?;
        self.bindings.push(Slot::Row(None));
        Ok(Row::Var(index))
    }

    pub(super) fn row_with<M: Materializer>(
        &self,
        row: &Row,
        materializer: &M,
    ) -> Result<Row, M::Error> {
        let mut row = row;
        loop {
            materializer.work(1)?;
            let Row::Var(var) = row else {
                return Ok(row.clone());
            };
            match &self.bindings[*var as usize] {
                Slot::Row(Some(bound)) => row = bound,
                Slot::Row(None) => return Ok(row.clone()),
                Slot::Variable(_) | Slot::Term { .. } => {
                    unreachable!("a row variable names a row slot")
                }
            }
        }
    }

    /// Unifies two rows: a forwarded row meets anything, a variable takes
    /// the other row, and two known rows must be equal.
    pub(super) fn unify_rows_with<M: Producer>(
        &mut self,
        left: &Row,
        right: &Row,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<bool, M::Error> {
        let left = self.row_with(left, materializer)?;
        let right = self.row_with(right, materializer)?;
        materializer.work(left.work())?;
        match (left, right) {
            (Row::Forwarded, _) | (_, Row::Forwarded) => Ok(true),
            (Row::Var(left), Row::Var(right)) if left == right => Ok(true),
            (Row::Var(var), row) | (row, Row::Var(var)) => {
                self.set_row_with(var, row, materializer, storage)?;
                Ok(true)
            }
            (left, right) => Ok(left == right),
        }
    }

    fn set_row_with<M: Producer>(
        &mut self,
        var: u32,
        row: Row,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<(), M::Error> {
        materializer.work(1)?;
        if self.transactions > 0 {
            materializer.nodes(1)?;
            UnifierStorage::grow(materializer, &mut self.row_trail, &storage.row_trail, 1)?;
            materializer.prepay_retirement(3)?;
        }
        materializer.prepay_retirement(row.retirement_work())?;
        materializer.poll()?;
        let Slot::Row(slot) = &mut self.bindings[var as usize] else {
            unreachable!("a row variable names a row slot")
        };
        let old = slot.replace(row);
        if self.transactions > 0 {
            self.row_trail.push((var, old));
        }
        Ok(())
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
        self.bindings.resize_with(end, || Slot::Variable(None));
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
                Slot::Variable(Some(bound)) | Slot::Term { ty: bound, .. } => ty = bound,
                Slot::Variable(None) => return Ok(ty),
                Slot::Row(_) => unreachable!("a type variable names a type slot"),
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

    pub(super) fn resolve_detached_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            materializer,
            |ty| {
                Ok(match self.shallow_ref_with(ty, materializer)? {
                    Ty::Var(_) => {
                        materializer.nodes(1)?;
                        Rewrite::materialized_error(materializer)?
                    }
                    ty => Rewrite::Descend(ty),
                })
            },
            Ok,
            Ok,
            |row| {
                Ok(match self.row_with(row, materializer)? {
                    Row::Var(_) => Row::Forwarded,
                    row => row,
                })
            },
            Ok,
        )?;
        materializer.poll()?;
        Ok(value.transfer())
    }

    pub(super) fn resolve_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        Ok(self.resolve_prepaid_with(ty, materializer)?.transfer())
    }

    pub(super) fn resolve_prepaid_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<super::PrepaidTy, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            materializer,
            |ty| {
                Ok(match self.shallow_ref_with(ty, materializer)? {
                    Ty::Var(_) => {
                        materializer.nodes(1)?;
                        Rewrite::materialized_error(materializer)?
                    }
                    ty => Rewrite::Descend(ty),
                })
            },
            Ok,
            Ok,
            |row| self.row_with(row, materializer),
            Ok,
        )?;
        materializer.poll()?;
        Ok(value)
    }

    pub(super) fn resolve_settled_prepaid_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<super::PrepaidTy, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            materializer,
            |ty| {
                Ok(match self.shallow_ref_with(ty, materializer)? {
                    Ty::Var(_) => {
                        materializer.nodes(1)?;
                        Rewrite::materialized_error(materializer)?
                    }
                    ty => Rewrite::Descend(ty),
                })
            },
            Ok,
            Ok,
            |row| {
                Ok(match self.row_with(row, materializer)? {
                    Row::Var(_) => Row::free(),
                    row => row,
                })
            },
            Ok,
        )?;
        materializer.poll()?;
        Ok(value)
    }

    pub(super) fn known_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
    ) -> Result<Ty, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            materializer,
            |ty| Ok(Rewrite::Descend(self.shallow_ref_with(ty, materializer)?)),
            Ok,
            Ok,
            |row| self.row_with(row, materializer),
            Ok,
        )?;
        materializer.poll()?;
        Ok(value.transfer())
    }

    pub(super) fn mark_with<M: Producer>(
        &mut self,
        ty: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
        settled: fn() -> Ty,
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
        plan.publish(self, materializer, storage, discovered, settled)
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

    pub(super) fn open_only_where_with<M: Producer>(
        &self,
        ty: &Ty,
        materializer: &M,
        mut open: impl FnMut(u32) -> Result<bool, M::Error>,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(materializer)?;
        let result = (|| {
            let mut free = false;
            pending.frame(materializer, || ty)?;
            while !pending.is_empty() {
                materializer.work(1)?;
                let ty = pending
                    .pop(materializer)?
                    .expect("a pending open type");
                let ty = self.shallow_ref_with(ty, materializer)?;
                if let Ty::Var(var) = ty {
                    if !open(*var)? {
                        return Ok(false);
                    }
                    free = true;
                }
                schedule_read_children(materializer, &mut pending, ty)?;
            }
            Ok(free)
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
        let retirement = match self.bindings[var as usize].variable() {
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
        let old = replace_binding(self.bindings[var as usize].variable_mut(), binding);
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
                    Slot::Variable(Some(ty)) => Slot::Variable(Some(walk::copy(ty, materializer)?)),
                    Slot::Variable(None) => Slot::Variable(None),
                    Slot::Row(row) => Slot::Row(row.clone()),
                    Slot::Term {
                        ty,
                        fingerprint,
                        previous,
                    } => {
                        materializer.prepay_retirement(3)?;
                        Slot::Term {
                            ty: walk::copy(ty, materializer)?,
                            fingerprint: *fingerprint,
                            previous: *previous,
                        }
                    }
                };
                materializer.poll()?;
                scratch.bindings.push(binding);
            }
            if !self.term_heads.is_empty() {
                let mut capacity = storage.term_heads.get();
                let reserved = materializer.grow_map(
                    &mut scratch.term_heads,
                    &mut capacity,
                    self.term_heads.len(),
                );
                storage.term_heads.set(capacity);
                reserved?;
                for (&fingerprint, &index) in &self.term_heads {
                    materializer.work(4)?;
                    materializer.nodes(1)?;
                    materializer.prepay_retirement(2)?;
                    materializer.poll()?;
                    scratch.term_heads.insert(fingerprint, index);
                }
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
