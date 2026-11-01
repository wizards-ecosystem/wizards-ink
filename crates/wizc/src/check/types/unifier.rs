use std::cell::Cell;

use super::materialize::{Materializer, PrepaidWorkspace, Producer};
use super::walk::{self, Rewrite};
use super::{Row, Ty, Unifier};

#[derive(Clone, PartialEq, Debug)]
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
    pub(super) fn variable(&self) -> Option<&Ty> {
        match self {
            Self::Variable(value) => value.as_ref(),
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

pub(in crate::check) struct UnifierStorage {
    pub(super) bindings: Cell<u64>,
    pub(super) trail: Cell<u64>,
    pub(super) row_trail: Cell<u64>,
    pub(super) term_heads: Cell<u64>,
}

impl UnifierStorage {
    pub(in crate::check) fn new(unifier: &Unifier) -> Self {
        assert!(unifier.bindings.is_empty(), "an unbound unifier");
        assert!(!unifier.has_open_transaction(), "a settled unifier");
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
        meter: &M,
        values: &mut Vec<T>,
        capacity: &Cell<u64>,
        additional: usize,
    ) -> Result<(), M::Error> {
        let mut logical = capacity.get();
        let result = meter.grow(values, &mut logical, additional);
        capacity.set(logical);
        result
    }
}

struct MarkPlan {
    variables: Vec<u32>,
    capacity: u64,
}

impl MarkPlan {
    fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self {
            variables: Vec::new(),
            capacity: 0,
        })
    }

    fn remember<M: Producer>(&mut self, meter: &M, variable: u32) -> Result<(), M::Error> {
        for seen in &self.variables {
            meter.work(1)?;
            if *seen == variable {
                meter.poll()?;
                return Ok(());
            }
        }
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.variables, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        self.variables.push(variable);
        Ok(())
    }

    fn publish<M: Producer>(
        self,
        unifier: &mut Unifier,
        meter: &M,
        storage: &UnifierStorage,
        discovered: Result<(), M::Error>,
        settled: fn() -> Ty,
    ) -> Result<(), M::Error> {
        let count = self.variables.len();
        let prepared = (|| {
            discovered?;
            meter.nodes(count)?;
            let transactional = unifier.transactions > 0;
            if transactional && count != 0 {
                meter.nodes(count)?;
                UnifierStorage::grow(meter, &mut unifier.trail, &storage.trail, count)?;
            }
            for &variable in &self.variables {
                meter.work(1)?;
                assert!(
                    matches!(
                        unifier.bindings.get(variable as usize),
                        Some(Slot::Variable(None))
                    ),
                    "a planned free type variable"
                );
                meter.prepay_retirement(1)?;
                if transactional {
                    meter.prepay_retirement(3)?;
                }
            }
            meter.work(count)
        })();
        if let Err(error) = prepared {
            let stopped = meter.poll();
            drop(self);
            stopped?;
            return Err(error);
        }

        let retirement = (|| {
            meter.poll()?;
            meter.work(1)?;
            meter.work(count)?;
            meter.poll()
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
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<Ty, M::Error> {
        walk::rebuild_nominals(
            ty,
            meter,
            |ty| Ok(Rewrite::Descend(ty)),
            Ok,
            Ok,
            walk::copy_row,
            |value| self.intern_node(value, meter, storage),
        )
        .map(super::PrepaidTy::transfer)
    }

    pub(super) fn intern_fingerprint<M: Producer>(
        &mut self,
        value: super::PrepaidTy,
        fingerprint: u64,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<super::PrepaidTy, M::Error> {
        let ty = value.as_ref();
        meter.work(4)?;
        let previous = self.term_heads.get(&fingerprint).copied();
        let mut cursor = previous;
        while let Some(index) = cursor {
            meter.work(1)?;
            let Slot::Term {
                ty: existing,
                previous,
                ..
            } = &self.bindings[index as usize]
            else {
                unreachable!("a canonical bucket contains immutable terms")
            };
            if walk::equal(ty, existing, meter)? {
                let reference = super::PrepaidTy::new(meter, || Ty::Var(index))?;
                let work = ty.retirement_work_for(meter)?;
                meter.work(work)?;
                meter.poll()?;
                drop(value);
                return Ok(reference);
            }
            cursor = *previous;
        }
        let index = meter.index(self.bindings.len())?;
        meter.nodes(1)?;
        meter.prepay_retirement(8)?;
        UnifierStorage::grow(meter, &mut self.bindings, &storage.bindings, 1)?;
        if previous.is_none() {
            meter.nodes(1)?;
            meter.prepay_retirement(2)?;
            let mut capacity = storage.term_heads.get();
            let result = meter.grow_map(&mut self.term_heads, &mut capacity, 1);
            storage.term_heads.set(capacity);
            result?;
        }
        let reference = super::PrepaidTy::new(meter, || Ty::Var(index))?;
        meter.work(5)?;
        meter.poll()?;
        self.bindings.push(Slot::Term {
            ty: value.transfer(),
            fingerprint,
            previous,
        });
        self.term_heads.insert(fingerprint, index);
        Ok(reference)
    }

    pub(super) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(4)?;
        let unifier = Self::default();
        meter.poll()?;
        Ok(unifier)
    }

    pub(super) fn with_temporary_with<M: Producer, R: Copy>(
        meter: &M,
        run: impl FnOnce(&mut Self, &UnifierStorage) -> Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        let mut temporary = Self::new_with(meter)?;
        let storage = UnifierStorage::new(&temporary);
        let result = run(&mut temporary, &storage);
        finish_temporary(temporary, meter, result)
    }

    pub(super) fn retirement_work_with<M: Producer>(&self, meter: &M) -> Result<usize, M::Error> {
        meter.work(4)?;
        let mut work = 4;
        for binding in &self.bindings {
            meter.work(1)?;
            work = meter.add(work, 1)?;
            match binding {
                Slot::Variable(Some(ty)) => {
                    work = meter.add(work, ty.retirement_work_for(meter)?)?;
                }
                Slot::Term { ty, .. } => {
                    meter.work(3)?;
                    work = meter.add(work, 3)?;
                    work = meter.add(work, ty.retirement_work_for(meter)?)?;
                }
                Slot::Row(Some(row)) => {
                    work = meter.add(work, row.retirement_work())?;
                }
                Slot::Variable(None) | Slot::Row(None) => {}
            }
        }
        if !self.term_heads.is_empty() {
            let entries = meter.add(self.term_heads.len(), self.term_heads.len())?;
            meter.work(entries)?;
            work = meter.add(work, entries)?;
        }
        for (_, binding) in &self.trail {
            meter.work(3)?;
            work = meter.add(work, 3)?;
            if let Some(ty) = binding {
                work = meter.add(work, ty.retirement_work_for(meter)?)?;
            }
        }
        for (_, binding) in &self.row_trail {
            meter.work(3)?;
            work = meter.add(work, 3)?;
            if let Some(row) = binding {
                work = meter.add(work, row.retirement_work())?;
            }
        }
        meter.poll()?;
        Ok(work)
    }

    pub(super) fn fresh_with<M: Producer>(
        &mut self,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<Ty, M::Error> {
        meter.work(1)?;
        let index = meter.index(self.bindings.len())?;
        meter.nodes(2)?;
        UnifierStorage::grow(meter, &mut self.bindings, &storage.bindings, 1)?;
        meter.prepay_retirement(1)?;
        meter.prepay_retirement(1)?;
        meter.poll()?;
        self.bindings.push(Slot::Variable(None));
        Ok(Ty::Var(index))
    }

    pub(super) fn fresh_row_with<M: Producer>(
        &mut self,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<Row, M::Error> {
        meter.work(1)?;
        let index = meter.index(self.bindings.len())?;
        meter.nodes(1)?;
        UnifierStorage::grow(meter, &mut self.bindings, &storage.bindings, 1)?;
        meter.prepay_retirement(1)?;
        meter.poll()?;
        self.bindings.push(Slot::Row(None));
        Ok(Row::Var(index))
    }

    pub(super) fn row_with<M: Materializer>(&self, row: &Row, meter: &M) -> Result<Row, M::Error> {
        let mut row = row;
        loop {
            meter.work(1)?;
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

    /// Unifies two rows: a forwarded row meets anything, a variable takes the other, known rows must be equal.
    pub(super) fn unify_rows_with<M: Producer>(
        &mut self,
        left: &Row,
        right: &Row,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<bool, M::Error> {
        let left = self.row_with(left, meter)?;
        let right = self.row_with(right, meter)?;
        meter.work(left.work())?;
        match (left, right) {
            (Row::Forwarded, _) | (_, Row::Forwarded) => Ok(true),
            (Row::Var(left), Row::Var(right)) if left == right => Ok(true),
            (Row::Var(var), row) | (row, Row::Var(var)) => {
                self.set_row_with(var, row, meter, storage)?;
                Ok(true)
            }
            (left, right) => Ok(left == right),
        }
    }

    pub(super) fn fresh_many_with<M: Producer>(
        &mut self,
        count: usize,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<Vec<Ty>, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        let start = self.bindings.len();
        let end = meter.add(start, count)?;
        if count > 0 {
            meter.index(end.checked_sub(1).expect("a nonempty type variable range"))?;
        }
        let mut variables = Vec::new();
        let mut variables_capacity = 0;
        meter.grow(&mut variables, &mut variables_capacity, count)?;
        UnifierStorage::grow(meter, &mut self.bindings, &storage.bindings, count)?;
        for _ in 0..count {
            meter.work(2)?;
            meter.nodes(2)?;
            meter.prepay_retirement(1)?;
            meter.prepay_retirement(1)?;
        }
        meter.poll()?;
        for index in start..end {
            variables.push(Ty::Var(
                u32::try_from(index).expect("a validated type variable index"),
            ));
        }
        self.bindings.resize_with(end, || Slot::Variable(None));
        Ok(variables)
    }

    pub(super) fn shallow_ref_with<'unifier, M: Materializer>(
        &'unifier self,
        mut ty: &'unifier Ty,
        meter: &M,
    ) -> Result<&'unifier Ty, M::Error> {
        loop {
            meter.work(1)?;
            let Ty::Var(var) = ty else { return Ok(ty) };
            match &self.bindings[*var as usize] {
                Slot::Variable(Some(bound)) | Slot::Term { ty: bound, .. } => ty = bound,
                Slot::Variable(None) => return Ok(ty),
                Slot::Row(_) => unreachable!("a type variable names a type slot"),
            }
        }
    }

    pub(super) fn shallow_with<M: Producer>(&self, ty: &Ty, meter: &M) -> Result<Ty, M::Error> {
        walk::copy(self.shallow_ref_with(ty, meter)?, meter)
    }

    pub(super) fn resolve_detached_with<M: Producer>(
        &self,
        ty: &Ty,
        meter: &M,
    ) -> Result<Ty, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            meter,
            |ty| {
                Ok(match self.shallow_ref_with(ty, meter)? {
                    Ty::Var(_) => {
                        meter.nodes(1)?;
                        Rewrite::materialized_error(meter)?
                    }
                    ty => Rewrite::Descend(ty),
                })
            },
            Ok,
            Ok,
            |row| {
                Ok(match self.row_with(row, meter)? {
                    Row::Var(_) => Row::Forwarded,
                    row => row,
                })
            },
            Ok,
        )?;
        meter.poll()?;
        Ok(value.transfer())
    }

    pub(super) fn resolve_with<M: Producer>(&self, ty: &Ty, meter: &M) -> Result<Ty, M::Error> {
        Ok(self.resolve_prepaid_with(ty, meter)?.transfer())
    }

    pub(super) fn resolve_prepaid_with<M: Producer>(
        &self,
        ty: &Ty,
        meter: &M,
    ) -> Result<super::PrepaidTy, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            meter,
            |ty| {
                Ok(match self.shallow_ref_with(ty, meter)? {
                    Ty::Var(_) => {
                        meter.nodes(1)?;
                        Rewrite::materialized_error(meter)?
                    }
                    ty => Rewrite::Descend(ty),
                })
            },
            Ok,
            Ok,
            |row| self.row_with(row, meter),
            Ok,
        )?;
        meter.poll()?;
        Ok(value)
    }

    pub(super) fn resolve_settled_prepaid_with<M: Producer>(
        &self,
        ty: &Ty,
        meter: &M,
    ) -> Result<super::PrepaidTy, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            meter,
            |ty| {
                Ok(match self.shallow_ref_with(ty, meter)? {
                    Ty::Var(_) => {
                        meter.nodes(1)?;
                        Rewrite::materialized_error(meter)?
                    }
                    ty => Rewrite::Descend(ty),
                })
            },
            Ok,
            Ok,
            |row| {
                Ok(match self.row_with(row, meter)? {
                    Row::Var(_) => Row::free(),
                    row => row,
                })
            },
            Ok,
        )?;
        meter.poll()?;
        Ok(value)
    }

    pub(super) fn known_with<M: Producer>(&self, ty: &Ty, meter: &M) -> Result<Ty, M::Error> {
        let value = walk::rebuild_nominals(
            ty,
            meter,
            |ty| Ok(Rewrite::Descend(self.shallow_ref_with(ty, meter)?)),
            Ok,
            Ok,
            |row| self.row_with(row, meter),
            Ok,
        )?;
        meter.poll()?;
        Ok(value.transfer())
    }

    pub(super) fn mark_with<M: Producer>(
        &mut self,
        ty: &Ty,
        meter: &M,
        storage: &UnifierStorage,
        settled: fn() -> Ty,
    ) -> Result<(), M::Error> {
        let mut pending = PrepaidWorkspace::new_for(meter)?;
        let mut plan = MarkPlan::new_for(meter)?;
        let discovered = (|| {
            pending.frame(meter, || ty)?;
            while !pending.is_empty() {
                meter.work(1)?;
                let ty = pending.pop(meter)?.expect("a pending mark type");
                let ty = self.shallow_ref_with(ty, meter)?;
                match ty {
                    Ty::Var(variable) => plan.remember(meter, *variable)?,
                    _ => schedule_read_children(meter, &mut pending, ty)?,
                }
            }
            Ok(())
        })();
        let discovered = pending.finish(meter, discovered);
        plan.publish(self, meter, storage, discovered, settled)
    }

    pub(super) fn size_exceeds_with<M: Producer>(
        &self,
        ty: &Ty,
        limit: usize,
        meter: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(meter)?;
        let result = (|| {
            pending.frame(meter, || ty)?;
            let mut remaining = limit;
            while !pending.is_empty() {
                meter.work(1)?;
                let ty = pending.pop(meter)?.expect("a pending size type");
                if remaining == 0 {
                    return Ok(true);
                }
                remaining -= 1;
                schedule_read_children(meter, &mut pending, self.shallow_ref_with(ty, meter)?)?;
            }
            Ok(false)
        })();
        pending.finish(meter, result)
    }

    pub(super) fn is_resolved_with<M: Producer>(
        &self,
        ty: &Ty,
        meter: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(meter)?;
        let result = (|| {
            pending.frame(meter, || ty)?;
            while !pending.is_empty() {
                meter.work(1)?;
                let ty = pending.pop(meter)?.expect("a pending resolution type");
                let ty = self.shallow_ref_with(ty, meter)?;
                if matches!(ty, Ty::Var(_)) {
                    return Ok(false);
                }
                schedule_read_children(meter, &mut pending, ty)?;
            }
            Ok(true)
        })();
        pending.finish(meter, result)
    }

    pub(super) fn occurs_with<M: Producer>(
        &self,
        var: u32,
        ty: &Ty,
        meter: &M,
    ) -> Result<bool, M::Error> {
        let mut pending = PrepaidWorkspace::new_for(meter)?;
        let result = (|| {
            pending.frame(meter, || ty)?;
            while !pending.is_empty() {
                meter.work(1)?;
                let ty = pending.pop(meter)?.expect("a pending occurrence type");
                let ty = self.shallow_ref_with(ty, meter)?;
                if matches!(ty, Ty::Var(found) if *found == var) {
                    return Ok(true);
                }
                schedule_read_children(meter, &mut pending, ty)?;
            }
            Ok(false)
        })();
        pending.finish(meter, result)
    }

    pub(super) fn set_with<M: Producer>(
        &mut self,
        var: u32,
        binding: Option<Ty>,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        if self.transactions > 0 {
            meter.nodes(1)?;
            UnifierStorage::grow(meter, &mut self.trail, &storage.trail, 1)?;
            meter.prepay_retirement(3)?;
            meter.poll()?;
            self.publish_prepared_binding(var, binding);
            return Ok(());
        }
        let retirement = match self.bindings[var as usize].variable() {
            Some(old) => Some(old.retirement_work_for(meter)?),
            None => None,
        };
        if let Some(work) = retirement {
            meter.work(work)?;
        }
        meter.poll()?;
        self.publish_prepared_binding(var, binding);
        Ok(())
    }

    pub(super) fn probe_with<M: Producer>(
        &self,
        left: &Ty,
        right: &Ty,
        meter: &M,
    ) -> Result<bool, M::Error> {
        Self::with_temporary_with(meter, |scratch, storage| {
            UnifierStorage::grow(
                meter,
                &mut scratch.bindings,
                &storage.bindings,
                self.bindings.len(),
            )?;
            for binding in &self.bindings {
                meter.work(1)?;
                meter.nodes(1)?;
                meter.prepay_retirement(1)?;
                let binding = match binding {
                    Slot::Variable(Some(ty)) => Slot::Variable(Some(walk::copy(ty, meter)?)),
                    Slot::Variable(None) => Slot::Variable(None),
                    Slot::Row(row) => Slot::Row(row.clone()),
                    Slot::Term {
                        ty,
                        fingerprint,
                        previous,
                    } => {
                        meter.prepay_retirement(3)?;
                        Slot::Term {
                            ty: walk::copy(ty, meter)?,
                            fingerprint: *fingerprint,
                            previous: *previous,
                        }
                    }
                };
                meter.poll()?;
                scratch.bindings.push(binding);
            }
            if !self.term_heads.is_empty() {
                let mut capacity = storage.term_heads.get();
                let reserved = meter.grow_map(
                    &mut scratch.term_heads,
                    &mut capacity,
                    self.term_heads.len(),
                );
                storage.term_heads.set(capacity);
                reserved?;
                for (&fingerprint, &index) in &self.term_heads {
                    meter.work(4)?;
                    meter.nodes(1)?;
                    meter.prepay_retirement(2)?;
                    meter.poll()?;
                    scratch.term_heads.insert(fingerprint, index);
                }
            }
            scratch
                .unify_owned_with(left, right, meter, storage)?
                .into_compatibility(meter)
        })
    }

    pub(super) fn join_with<M: Producer>(
        &self,
        left: &Ty,
        right: &Ty,
        meter: &M,
    ) -> Result<Ty, M::Error> {
        let chosen = if matches!(self.shallow_ref_with(left, meter)?, Ty::Never) {
            right
        } else {
            left
        };
        walk::copy(chosen, meter)
    }

    fn intern_node<M: Producer>(
        &mut self,
        value: super::PrepaidTy,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<super::PrepaidTy, M::Error> {
        use std::hash::{Hash, Hasher};
        let ty = value.as_ref();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        meter.work(1)?;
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
            meter.work(1)?;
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
            meter.work(row.work())?;
            row.hash(&mut hash);
        }
        let fingerprint = hash.finish();
        self.intern_fingerprint(value, fingerprint, meter, storage)
    }

    fn set_row_with<M: Producer>(
        &mut self,
        var: u32,
        row: Row,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        if self.transactions > 0 {
            meter.nodes(1)?;
            UnifierStorage::grow(meter, &mut self.row_trail, &storage.row_trail, 1)?;
            meter.prepay_retirement(3)?;
        }
        meter.prepay_retirement(row.retirement_work())?;
        meter.poll()?;
        let Slot::Row(slot) = &mut self.bindings[var as usize] else {
            unreachable!("a row variable names a row slot")
        };
        let old = slot.replace(row);
        if self.transactions > 0 {
            self.row_trail.push((var, old));
        }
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
}

fn finish_temporary<M: Producer, R>(
    temporary: Unifier,
    meter: &M,
    result: Result<R, M::Error>,
) -> Result<R, M::Error> {
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            let stopped = meter.poll();
            drop(temporary);
            stopped?;
            return Err(error);
        }
    };
    let retirement = (|| {
        let work = temporary.retirement_work_with(meter)?;
        meter.work(work)?;
        meter.poll()
    })();
    match retirement {
        Ok(()) => {
            drop(temporary);
            Ok(result)
        }
        Err(error) => {
            let stopped = meter.poll();
            drop(temporary);
            stopped?;
            Err(error)
        }
    }
}

fn schedule_read_children<'pending, M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<&'pending Ty>,
    ty: &'pending Ty,
) -> Result<(), M::Error> {
    for child in ty.children().rev() {
        meter.work(1)?;
        pending.frame(meter, || child)?;
    }
    Ok(())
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

#[cfg(test)]
mod tests;
