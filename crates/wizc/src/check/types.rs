mod debug;
mod drop;
pub(in crate::check) mod materialize;
mod settlement;
mod unifier;
mod unify;
mod walk;

pub(in crate::check) use materialize::PrepaidText;
pub(crate) use unifier::UnifierStorage;
pub(in crate::check) use walk::PrepaidTy;

use std::fmt;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::numeric::{FloatKind, IntKind};

use materialize::{Controlled, Ordinary, Producer, ordinary};

/// How many nodes an inferred type may have ([ADR-0121]): far above anything a
/// program writes, well below what makes the checker crawl.
pub const MAX_TYPE_NODES: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StructId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct EnumId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct FnId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ConstId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BuiltinId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ModuleId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct InterfaceId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ConformanceId(pub u32);

pub enum Ty {
    /// `Int`, which is also `Int64`.
    Int,
    Float,
    /// Every other fixed-width integer domain; never `IntKind::I64`, so
    /// `Int64` keeps one representation ([ADR-0134]).
    Fixed(IntKind),
    /// `Float32` or `Float64`: raw IEEE 754 values beside finite `Float`.
    Raw(FloatKind),
    Bool,
    Str,
    /// Contiguous binary data indexed by `Byte` ([ADR-0134]).
    Bytes,
    /// Diverging expressions (`return`, `panic`, `break`); unifies with everything.
    Never,
    /// A type that already produced a diagnostic; unifies silently.
    Error,
    Tuple(Vec<Self>),
    List(Box<Self>),
    Map(Box<Self>, Box<Self>),
    Set(Box<Self>),
    Deque(Box<Self>),
    /// A min-heap; a max-heap is `Heap<Desc<T>>` ([ADR-0094]).
    Heap(Box<Self>),
    /// Parameters, result, and the authority a call may exercise.
    Fn(Vec<Self>, Box<Self>, Row),
    /// A running or finished green thread, joined for its value.
    Task(Box<Self>),
    /// A channel of values between green threads.
    Chan(Box<Self>),
    Struct(StructId, Vec<Self>),
    Enum(EnumId, Vec<Self>),
    Param(u32),
    Var(u32),
}

impl Ty {
    /// The type of an integer domain.
    pub fn integer(kind: IntKind) -> Self {
        match kind {
            IntKind::I64 => Self::Int,
            kind => Self::Fixed(kind),
        }
    }

    /// The integer domain this type is, if it is one.
    pub fn int_kind(&self) -> Option<IntKind> {
        match self {
            Self::Int => Some(IntKind::I64),
            Self::Fixed(kind) => Some(*kind),
            _ => None,
        }
    }

    #[must_use]
    pub(crate) fn take(&mut self) -> Self {
        std::mem::replace(self, Self::Error)
    }

    pub fn unit() -> Self {
        Self::Tuple(Vec::new())
    }

    pub fn is_unit(&self) -> bool {
        matches!(self, Self::Tuple(elems) if elems.is_empty())
    }

    /// Substitutes `Param(i)` with `args[i]`, instantiating a generic signature.
    #[must_use]
    pub fn instantiate(&self, args: &[Self]) -> Self {
        ordinary(walk::instantiate(self, args, &Ordinary))
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        walk::copy(self, &Controlled(budget))
    }

    pub(in crate::check) fn copy_rebinding_in(
        &self,
        budget: &dyn Budget,
        structs: impl FnMut(StructId) -> Result<StructId, CompilerError>,
        enums: impl FnMut(EnumId) -> Result<EnumId, CompilerError>,
        effects: impl FnMut(
            crate::check::effects::EffectId,
        ) -> Result<crate::check::effects::EffectId, CompilerError>,
    ) -> Result<Self, CompilerError> {
        walk::copy_rebinding(self, budget, structs, enums, rebind_row(budget, effects))
    }

    pub(in crate::check) fn copy_rebinding_prepaid_in(
        &self,
        budget: &dyn Budget,
        structs: impl FnMut(StructId) -> Result<StructId, CompilerError>,
        enums: impl FnMut(EnumId) -> Result<EnumId, CompilerError>,
        effects: impl FnMut(
            crate::check::effects::EffectId,
        ) -> Result<crate::check::effects::EffectId, CompilerError>,
    ) -> Result<PrepaidTy, CompilerError> {
        walk::copy_rebinding_prepaid(self, budget, structs, enums, rebind_row(budget, effects))
    }

    pub(in crate::check) fn copy_prepaid_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<PrepaidTy, CompilerError> {
        walk::copy_prepaid(self, &Controlled(budget))
    }

    pub(in crate::check) fn copy_for<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        walk::copy(self, meter)
    }

    pub(in crate::check) fn equal_for<M: Producer>(
        &self,
        other: &Self,
        meter: &M,
    ) -> Result<bool, M::Error> {
        walk::equal(self, other, meter)
    }

    /// Equality where an error type matches anything.
    pub(in crate::check) fn agrees_for<M: Producer>(
        &self,
        other: &Self,
        meter: &M,
    ) -> Result<bool, M::Error> {
        walk::agree(self, other, meter)
    }

    pub(in crate::check) fn instantiate_for<M: Producer>(
        &self,
        meter: &M,
        args: &[Self],
    ) -> Result<Self, M::Error> {
        walk::instantiate(self, args, meter)
    }

    pub(crate) fn instantiate_in(
        &self,
        args: &[Self],
        budget: &dyn Budget,
    ) -> Result<Self, CompilerError> {
        walk::instantiate(self, args, &Controlled(budget))
    }

    /// Rewrites each type variable, for a type moving to another unifier,
    /// where its row variables mean nothing: they meet any row there.
    pub(in crate::check) fn rewrite_vars_in(
        &self,
        budget: &dyn Budget,
        mut rewrite: impl FnMut(u32) -> Result<PrepaidTy, CompilerError>,
    ) -> Result<Self, CompilerError> {
        let value = walk::rebuild_nominals(
            self,
            &Controlled(budget),
            |ty| match ty {
                Self::Var(index) => rewrite(*index).map(walk::Rewrite::prepaid),
                _ => Ok(walk::Rewrite::Descend(ty)),
            },
            Ok,
            Ok,
            |row| {
                Ok(match row {
                    Row::Var(_) => Row::Forwarded,
                    row => row.clone(),
                })
            },
            Ok,
        )?;
        budget.poll()?;
        Ok(value.transfer())
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        walk::retirement_work(self, budget)
    }

    pub(in crate::check) fn retirement_work_for<M: Producer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        walk::retirement_work_for(self, meter)
    }
}

/// What a call of a function type may exercise
/// ([ADR-0037](../../../../docs/decisions/0037-surface-forks.md) section 4): a row of
/// nominal effects. Rows are ordered by inclusion, and that is the only
/// subtyping; two types equal only when their rows are equal.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Row {
    /// Bare at the top of a declared parameter's type: whatever the argument does.
    Forwarded,
    /// At most these effects. Bare anywhere else is the empty row.
    Uses(EffectRow),
    /// Not yet known: unified like a type variable, and solved from the
    /// function values that reach it.
    Var(u32),
}

impl Row {
    pub fn free() -> Self {
        Self::Uses(EffectRow::free())
    }

    /// The units a type retires for this row beyond its function node.
    pub(crate) fn retirement_work(&self) -> usize {
        usize::from(matches!(self, Self::Uses(row) if row.is_owned()))
    }

    /// The work to compare or hash this row.
    pub(crate) fn work(&self) -> usize {
        match self {
            Self::Uses(row) => row.effects().len(),
            Self::Forwarded | Self::Var(_) => 0,
        }
    }
}

/// A canonical set of nominal effects, in identity order. Empty is authority-free.
#[derive(Clone, PartialEq, Eq, Hash, Default, Debug)]
pub struct EffectRow(Option<std::sync::Arc<[crate::check::effects::EffectId]>>);

impl EffectRow {
    pub fn free() -> Self {
        Self(None)
    }

    /// The row of `effects`, which are canonical and in identity order.
    pub fn of(effects: &[crate::check::effects::EffectId]) -> Self {
        if effects.is_empty() {
            return Self(None);
        }
        Self(Some(effects.into()))
    }

    pub fn effects(&self) -> &[crate::check::effects::EffectId] {
        self.0.as_deref().unwrap_or(&[])
    }

    pub fn is_free(&self) -> bool {
        self.0.is_none()
    }

    /// Whether the row owns an allocation, which its type retires with it.
    pub(in crate::check) fn is_owned(&self) -> bool {
        self.0.is_some()
    }
}

/// Unification over inference variables. `Never` and `Error` unify with anything
/// without binding: divergence and prior errors never cascade.
///
/// Neither pins a variable, and an error must not: pinning one to `Error` makes
/// every later use of it unify silently, so a second, unrelated mistake about
/// the same variable goes unreported. What a mistake owes the reader is one
/// diagnostic, not fewer.
#[derive(PartialEq, Default, Debug)]
pub struct Unifier {
    bindings: Vec<unifier::Slot>,
    trail: Vec<(u32, Option<Ty>)>,
    /// Earlier row bindings, as `trail` keeps earlier type bindings.
    row_trail: Vec<(u32, Option<Row>)>,
    transactions: u32,
    term_heads: std::collections::HashMap<u64, u32>,
}

impl Unifier {
    pub(in crate::check) fn intern_in(
        &mut self,
        ty: &Ty,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<Ty, CompilerError> {
        self.intern_with(ty, &Controlled(budget), storage)
    }

    pub(crate) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_with(&Controlled(budget))
    }

    pub(crate) fn with_temporary_in<R: Copy>(
        budget: &dyn Budget,
        run: impl FnOnce(&mut Self, &UnifierStorage) -> Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        Self::with_temporary_with(&Controlled(budget), run)
    }

    pub(in crate::check) fn retirement_work_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        let work = self.retirement_work_with(&Controlled(budget))?;
        u64::try_from(work).map_err(|_| budget.overflow_error())
    }

    pub(super) fn prepare_checkpoint(&self) -> UnifierCheckpoint {
        UnifierCheckpoint {
            bindings: self.bindings.len(),
            trail: self.trail.len(),
            row_trail: self.row_trail.len(),
            depth: self
                .transactions
                .checked_add(1)
                .expect("representable unifier depth"),
        }
    }

    pub(super) fn prepare_checkpoint_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<UnifierCheckpoint, CompilerError> {
        let bindings = self.bindings.len();
        let trail = self.trail.len();
        let row_trail = self.row_trail.len();
        let depth = self
            .transactions
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        budget.work(1)?;
        budget.nodes(1)?;
        let checkpoint = RetirementPermit::new(budget, 1)?.create(|| UnifierCheckpoint {
            bindings,
            trail,
            row_trail,
            depth,
        });
        budget.poll()?;
        Ok(checkpoint.into_inner())
    }

    pub(super) fn open_checkpoint(&mut self, prepared: UnifierCheckpoint) -> UnifierCheckpoint {
        assert_eq!(
            self.bindings.len(),
            prepared.bindings,
            "changed prepared unifier bindings"
        );
        assert_eq!(
            self.trail.len(),
            prepared.trail,
            "changed prepared unifier trail"
        );
        assert_eq!(
            self.row_trail.len(),
            prepared.row_trail,
            "changed prepared unifier row trail"
        );
        assert_eq!(
            self.transactions.checked_add(1),
            Some(prepared.depth),
            "changed prepared unifier depth"
        );
        self.transactions = prepared.depth;
        prepared
    }

    #[cfg(test)]
    pub(super) fn checkpoint(&mut self) -> UnifierCheckpoint {
        let prepared = self.prepare_checkpoint();
        self.open_checkpoint(prepared)
    }

    pub(super) fn settlement_work_in(
        &self,
        checkpoint: &UnifierCheckpoint,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        settlement::work(self, checkpoint, rollback, budget)
    }

    pub(super) fn rollback(&mut self, checkpoint: UnifierCheckpoint) {
        assert_eq!(
            self.transactions, checkpoint.depth,
            "unifier transactions must nest"
        );
        while self.trail.len() > checkpoint.trail {
            let (var, binding) = self.trail.pop().expect("a binding after the checkpoint");
            self.bindings[var as usize] = unifier::Slot::Variable(binding);
        }
        while self.row_trail.len() > checkpoint.row_trail {
            let (var, binding) = self
                .row_trail
                .pop()
                .expect("a row binding after the checkpoint");
            self.bindings[var as usize] = unifier::Slot::Row(binding);
        }
        while self.bindings.len() > checkpoint.bindings {
            if let unifier::Slot::Term {
                fingerprint,
                previous,
                ..
            } = self.bindings.pop().expect("a slot after the checkpoint")
            {
                match previous {
                    Some(previous) => {
                        *self
                            .term_heads
                            .get_mut(&fingerprint)
                            .expect("a term bucket") = previous;
                    }
                    None => {
                        self.term_heads.remove(&fingerprint);
                    }
                }
            }
        }
        self.transactions -= 1;
        debug_assert!(self.transactions > 0 || self.trail.is_empty());
        debug_assert!(self.transactions > 0 || self.row_trail.is_empty());
    }

    pub(super) fn commit(&mut self, checkpoint: UnifierCheckpoint) {
        assert_eq!(
            self.transactions, checkpoint.depth,
            "unifier transactions must nest"
        );
        debug_assert!(self.bindings.len() >= checkpoint.bindings);
        debug_assert!(self.trail.len() >= checkpoint.trail);
        debug_assert!(self.row_trail.len() >= checkpoint.row_trail);
        debug_assert!(self.transactions > 0);
        self.transactions -= 1;
        if self.transactions == 0 {
            self.trail.clear();
            self.row_trail.clear();
        }
    }

    pub(super) fn has_open_transaction(&self) -> bool {
        self.transactions != 0 || !self.trail.is_empty() || !self.row_trail.is_empty()
    }

    pub(crate) fn fresh_row_in(
        &mut self,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<Row, CompilerError> {
        self.fresh_row_with(&Controlled(budget), storage)
    }

    /// Fully resolves for use in another unifier: unresolved type variables
    /// become `Error`, and unresolved rows meet any row, as `Forwarded` does.
    pub(crate) fn resolve_detached_in(
        &self,
        ty: &Ty,
        budget: &dyn Budget,
    ) -> Result<Ty, CompilerError> {
        self.resolve_detached_with(ty, &Controlled(budget))
    }

    pub(crate) fn unify_rows_in(
        &mut self,
        left: &Row,
        right: &Row,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<bool, CompilerError> {
        self.unify_rows_with(left, right, &Controlled(budget), storage)
    }

    /// The row a row variable is bound to, followed to its end; an unbound
    /// variable answers for itself.
    pub(crate) fn row_in(&self, row: &Row, budget: &dyn Budget) -> Result<Row, CompilerError> {
        self.row_with(row, &Controlled(budget))
    }

    pub fn fresh(&mut self) -> Ty {
        ordinary(self.fresh_with(&Ordinary, &UnifierStorage::empty()))
    }

    pub(crate) fn fresh_in(
        &mut self,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<Ty, CompilerError> {
        self.fresh_with(&Controlled(budget), storage)
    }

    pub fn fresh_many(&mut self, count: usize) -> Vec<Ty> {
        ordinary(self.fresh_many_with(count, &Ordinary, &UnifierStorage::empty()))
    }

    pub(crate) fn fresh_many_in(
        &mut self,
        count: usize,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<Vec<Ty>, CompilerError> {
        self.fresh_many_with(count, &Controlled(budget), storage)
    }

    /// Follows variable bindings one level.
    pub fn shallow(&self, ty: &Ty) -> Ty {
        ordinary(self.shallow_with(ty, &Ordinary))
    }

    pub(crate) fn shallow_in(&self, ty: &Ty, budget: &dyn Budget) -> Result<Ty, CompilerError> {
        self.shallow_with(ty, &Controlled(budget))
    }

    /// Fully resolves; unresolved variables become `Error`.
    pub fn resolve(&self, ty: &Ty) -> Ty {
        ordinary(self.resolve_with(ty, &Ordinary))
    }

    pub(crate) fn resolve_in(&self, ty: &Ty, budget: &dyn Budget) -> Result<Ty, CompilerError> {
        self.resolve_with(ty, &Controlled(budget))
    }

    /// Fully resolves a type whose rows are settled: unresolved type variables
    /// become `Error`, and a row nothing reached is authority-free.
    pub(in crate::check) fn resolve_settled_prepaid_in(
        &self,
        ty: &Ty,
        budget: &dyn Budget,
    ) -> Result<PrepaidTy, CompilerError> {
        self.resolve_settled_prepaid_with(ty, &Controlled(budget))
    }

    /// Binds every variable still free in a type to `Error`.
    ///
    /// A unification that failed has already been reported; leaving its
    /// variables free means the next reader asks about a type nobody could
    /// have written, and complains again. Errors are marks, not walls
    /// ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    pub fn mark(&mut self, ty: &Ty) {
        ordinary(self.mark_with(ty, &Ordinary, &UnifierStorage::empty(), || Ty::Error));
    }

    pub(crate) fn mark_in(
        &mut self,
        ty: &Ty,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<(), CompilerError> {
        self.mark_with(ty, &Controlled(budget), storage, || Ty::Error)
    }

    /// Binds every variable still free in a type to `Never`: what only a hole
    /// could produce is never produced.
    pub(crate) fn settle_uninhabited_in(
        &mut self,
        ty: &Ty,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<(), CompilerError> {
        self.mark_with(ty, &Controlled(budget), storage, || Ty::Never)
    }

    pub(crate) fn occurs_in(
        &self,
        var: u32,
        ty: &Ty,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        self.occurs_with(var, ty, &Controlled(budget))
    }

    /// Fully resolves, leaving what is still unknown as a variable.
    ///
    /// `resolve` answers "what is this type" and has to give an answer;
    /// this answers "what is known about this type", which a hole asks.
    pub fn known(&self, ty: &Ty) -> Ty {
        ordinary(self.known_with(ty, &Ordinary))
    }

    pub(crate) fn known_in(&self, ty: &Ty, budget: &dyn Budget) -> Result<Ty, CompilerError> {
        self.known_with(ty, &Controlled(budget))
    }

    /// Whether the type has more than `limit` nodes, counted through bindings and
    /// stopped as soon as the answer is known.
    pub fn size_exceeds(&self, ty: &Ty, limit: usize) -> bool {
        ordinary(self.size_exceeds_with(ty, limit, &Ordinary))
    }

    pub(crate) fn size_exceeds_in(
        &self,
        ty: &Ty,
        limit: usize,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        self.size_exceeds_with(ty, limit, &Controlled(budget))
    }

    pub fn is_resolved(&self, ty: &Ty) -> bool {
        ordinary(self.is_resolved_with(ty, &Ordinary))
    }

    pub(crate) fn is_resolved_in(
        &self,
        ty: &Ty,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        self.is_resolved_with(ty, &Controlled(budget))
    }

    pub fn unify(&mut self, left: &Ty, right: &Ty) -> Result<(), (Ty, Ty)> {
        ordinary(self.unify_with(left, right, &Ordinary, &UnifierStorage::empty()))
    }

    pub(crate) fn unify_in(
        &mut self,
        left: &Ty,
        right: &Ty,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<Result<(), (Ty, Ty)>, CompilerError> {
        self.unify_with(left, right, &Controlled(budget), storage)
    }

    pub(crate) fn is_compatible_in(
        &mut self,
        left: &Ty,
        right: &Ty,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<bool, CompilerError> {
        let materializer = Controlled(budget);
        self.unify_owned_with(left, right, &materializer, storage)?
            .into_compatibility(&materializer)
    }

    /// Whether `a` and `b` could unify, without committing any bindings.
    pub fn probe(&self, a: &Ty, b: &Ty) -> bool {
        ordinary(self.probe_with(a, b, &Ordinary))
    }

    /// The joined type of two branches: divergence defers to the other side.
    pub fn join(&self, a: &Ty, b: &Ty) -> Ty {
        ordinary(self.join_with(a, b, &Ordinary))
    }

    pub(crate) fn join_in(
        &self,
        left: &Ty,
        right: &Ty,
        budget: &dyn Budget,
    ) -> Result<Ty, CompilerError> {
        self.join_with(left, right, &Controlled(budget))
    }

    #[cfg(test)]
    fn set(&mut self, var: u32, binding: Option<Ty>) {
        ordinary(self.set_with(var, binding, &Ordinary, &UnifierStorage::empty()));
    }
}

pub(super) struct UnifierCheckpoint {
    bindings: usize,
    trail: usize,
    row_trail: usize,
    depth: u32,
}

pub trait TypeNames {
    fn struct_name(&self, id: StructId) -> &str;
    fn enum_name(&self, id: EnumId) -> &str;
    /// What the author called this type parameter, where that is known.
    ///
    /// A type parameter is an index in the IR and a *name* in the source, and
    /// a tool that says `T0` where the author wrote `Elem` is reading
    /// something the IR lost ([docs/design/tooling.md] rule 3).
    fn param_name(&self, _index: u32) -> Option<&str> {
        None
    }
    /// The dotted path of an effect a function type's row names.
    fn effect_path(&self, id: crate::check::effects::EffectId) -> &str;
}

/// A world plus the type-parameter names of one definition.
pub struct WithParams<'names> {
    pub names: &'names dyn TypeNames,
    pub params: &'names [String],
}

impl fmt::Debug for WithParams<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("WithParams").finish_non_exhaustive()
    }
}

impl TypeNames for WithParams<'_> {
    fn struct_name(&self, id: StructId) -> &str {
        self.names.struct_name(id)
    }

    fn enum_name(&self, id: EnumId) -> &str {
        self.names.enum_name(id)
    }

    fn param_name(&self, index: u32) -> Option<&str> {
        self.params.get(index as usize).map(String::as_str)
    }

    fn effect_path(&self, id: crate::check::effects::EffectId) -> &str {
        self.names.effect_path(id)
    }
}

/// Renames the effects of a row, keeping it in identity order.
pub(in crate::check) fn rebind_row(
    budget: &dyn Budget,
    mut effects: impl FnMut(
        crate::check::effects::EffectId,
    ) -> Result<crate::check::effects::EffectId, CompilerError>,
) -> impl FnMut(&Row) -> Result<Row, CompilerError> {
    move |row| {
        let Row::Uses(row) = row else {
            return Ok(row.clone());
        };
        if row.is_free() {
            return Ok(Row::free());
        }
        budget.nodes(1)?;
        let mut renamed = Vec::new();
        crate::compiler_control::materialize::reserve_vec(
            budget,
            &mut renamed,
            &mut 0,
            row.effects().len(),
        )?;
        for &effect in row.effects() {
            budget.work(1)?;
            renamed.push(effects(effect)?);
        }
        budget.sort(renamed.len() as u64, 4)?;
        renamed.sort_unstable();
        Ok(Row::Uses(EffectRow::of(&renamed)))
    }
}

pub fn display(ty: &Ty, names: &dyn TypeNames) -> String {
    ordinary(walk::write(ty, names, &Ordinary)).into_inner()
}

pub(crate) fn with_display_in<R>(
    ty: &Ty,
    names: &dyn TypeNames,
    budget: &dyn Budget,
    use_text: impl FnOnce(&str) -> Result<R, CompilerError>,
) -> Result<R, CompilerError> {
    walk::write(ty, names, &Controlled(budget))?.retire_with(&Controlled(budget), use_text)
}

pub(crate) fn display_for_parent_in(
    ty: &Ty,
    names: &dyn TypeNames,
    budget: &dyn Budget,
    permit: RetirementPermit,
) -> Result<String, CompilerError> {
    walk::write_to(
        ty,
        names,
        &Controlled(budget),
        PrepaidText::from_permit(permit),
    )
    .map(PrepaidText::into_inner)
}

pub(in crate::check) fn display_prepaid_in(
    ty: &Ty,
    names: &dyn TypeNames,
    budget: &dyn Budget,
) -> Result<materialize::PrepaidText, CompilerError> {
    walk::write(ty, names, &Controlled(budget))
}

#[cfg(test)]
mod tests;
