mod debug;
mod drop;
pub(in crate::check) mod materialize;
mod settlement;
mod unifier;
mod unify;
mod walk;

#[cfg(test)]
mod metering_tests;
#[cfg(test)]
mod unifier_tests;

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::numeric::{FloatKind, IntKind};

pub(in crate::check) use materialize::PrepaidText;
use materialize::{Controlled, Ordinary, Producer, ordinary};
pub(crate) use unifier::UnifierStorage;
pub(in crate::check) use walk::PrepaidTy;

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
    /// Diverging expressions (`return`, `panic`, `break`); unifies with everything.
    Never,
    /// A type that already produced a diagnostic; unifies silently.
    Error,
    Tuple(Vec<Ty>),
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    Deque(Box<Ty>),
    /// A min-heap; a max-heap is `Heap<Desc<T>>` ([ADR-0094]).
    Heap(Box<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    /// A running or finished green thread, joined for its value.
    Task(Box<Ty>),
    /// A channel of values between green threads.
    Chan(Box<Ty>),
    Struct(StructId, Vec<Ty>),
    Enum(EnumId, Vec<Ty>),
    Param(u32),
    Var(u32),
}

impl Ty {
    /// The type of an integer domain.
    pub fn integer(kind: IntKind) -> Ty {
        match kind {
            IntKind::I64 => Ty::Int,
            kind => Ty::Fixed(kind),
        }
    }

    /// The integer domain this type is, if it is one.
    pub fn int_kind(&self) -> Option<IntKind> {
        match self {
            Ty::Int => Some(IntKind::I64),
            Ty::Fixed(kind) => Some(*kind),
            _ => None,
        }
    }

    pub(crate) fn take(&mut self) -> Ty {
        std::mem::replace(self, Ty::Error)
    }

    pub fn unit() -> Ty {
        Ty::Tuple(Vec::new())
    }

    pub fn is_unit(&self) -> bool {
        matches!(self, Ty::Tuple(elems) if elems.is_empty())
    }

    /// Substitutes `Param(i)` with `args[i]`, instantiating a generic signature.
    pub fn instantiate(&self, args: &[Ty]) -> Ty {
        ordinary(walk::instantiate(self, args, &Ordinary))
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Ty, CompilerError> {
        walk::copy(self, &Controlled(budget))
    }

    pub(in crate::check) fn copy_rebinding_in(
        &self,
        budget: &dyn Budget,
        structs: impl FnMut(StructId) -> Result<StructId, CompilerError>,
        enums: impl FnMut(EnumId) -> Result<EnumId, CompilerError>,
    ) -> Result<Ty, CompilerError> {
        walk::copy_rebinding(self, budget, structs, enums)
    }

    pub(in crate::check) fn copy_rebinding_prepaid_in(
        &self,
        budget: &dyn Budget,
        structs: impl FnMut(StructId) -> Result<StructId, CompilerError>,
        enums: impl FnMut(EnumId) -> Result<EnumId, CompilerError>,
    ) -> Result<PrepaidTy, CompilerError> {
        walk::copy_rebinding_prepaid(self, budget, structs, enums)
    }

    pub(in crate::check) fn copy_prepaid_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<PrepaidTy, CompilerError> {
        walk::copy_prepaid(self, &Controlled(budget))
    }

    pub(in crate::check) fn copy_for<M: Producer>(&self, meter: &M) -> Result<Ty, M::Error> {
        walk::copy(self, meter)
    }

    pub(in crate::check) fn equal_for<M: Producer>(
        &self,
        other: &Ty,
        meter: &M,
    ) -> Result<bool, M::Error> {
        walk::equal(self, other, meter)
    }

    /// Equality where an error type matches anything.
    pub(in crate::check) fn agrees_for<M: Producer>(
        &self,
        other: &Ty,
        meter: &M,
    ) -> Result<bool, M::Error> {
        walk::agree(self, other, meter)
    }

    pub(in crate::check) fn instantiate_for<M: Producer>(
        &self,
        meter: &M,
        args: &[Ty],
    ) -> Result<Ty, M::Error> {
        walk::instantiate(self, args, meter)
    }

    pub(crate) fn instantiate_in(
        &self,
        args: &[Ty],
        budget: &dyn Budget,
    ) -> Result<Ty, CompilerError> {
        walk::instantiate(self, args, &Controlled(budget))
    }

    pub(in crate::check) fn rewrite_vars_in(
        &self,
        budget: &dyn Budget,
        mut rewrite: impl FnMut(u32) -> Result<PrepaidTy, CompilerError>,
    ) -> Result<Ty, CompilerError> {
        let value = walk::rebuild_with(self, &Controlled(budget), |ty| match ty {
            Ty::Var(index) => rewrite(*index).map(walk::Rewrite::prepaid),
            _ => Ok(walk::Rewrite::Descend(ty)),
        })?;
        budget.poll()?;
        Ok(value)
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

/// How many nodes an inferred type may have ([ADR-0121]): far above anything a
/// program writes, well below what makes the checker crawl.
pub const MAX_TYPE_NODES: usize = 512;

/// Unification over inference variables. `Never` and `Error` unify with anything
/// without binding: divergence and prior errors never cascade.
///
/// Neither pins a variable, and an error must not: pinning one to `Error` makes
/// every later use of it unify silently, so a second, unrelated mistake about
/// the same variable goes unreported. What a mistake owes the reader is one
/// diagnostic, not fewer.
#[derive(Default, Debug, PartialEq)]
pub struct Unifier {
    bindings: Vec<unifier::Slot>,
    trail: Vec<(u32, Option<Ty>)>,
    transactions: u32,
    term_heads: std::collections::HashMap<u64, u32>,
}

pub(super) struct UnifierCheckpoint {
    bindings: usize,
    trail: usize,
    depth: u32,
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
        let depth = self
            .transactions
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        budget.work(1)?;
        budget.nodes(1)?;
        let checkpoint = RetirementPermit::new(budget, 1)?.create(|| UnifierCheckpoint {
            bindings,
            trail,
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
    }

    pub(super) fn commit(&mut self, checkpoint: UnifierCheckpoint) {
        assert_eq!(
            self.transactions, checkpoint.depth,
            "unifier transactions must nest"
        );
        debug_assert!(self.bindings.len() >= checkpoint.bindings);
        debug_assert!(self.trail.len() >= checkpoint.trail);
        debug_assert!(self.transactions > 0);
        self.transactions -= 1;
        if self.transactions == 0 {
            self.trail.clear();
        }
    }

    pub(super) fn has_open_transaction(&self) -> bool {
        self.transactions != 0 || !self.trail.is_empty()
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

    pub(in crate::check) fn resolve_prepaid_in(
        &self,
        ty: &Ty,
        budget: &dyn Budget,
    ) -> Result<PrepaidTy, CompilerError> {
        self.resolve_prepaid_with(ty, &Controlled(budget))
    }

    /// Binds every variable still free in a type to `Error`.
    ///
    /// A unification that failed has already been reported; leaving its
    /// variables free means the next reader asks about a type nobody could
    /// have written, and complains again. Errors are marks, not walls
    /// ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    pub fn mark(&mut self, ty: &Ty) {
        ordinary(self.mark_with(ty, &Ordinary, &UnifierStorage::empty()));
    }

    pub(crate) fn mark_in(
        &mut self,
        ty: &Ty,
        budget: &dyn Budget,
        storage: &UnifierStorage,
    ) -> Result<(), CompilerError> {
        self.mark_with(ty, &Controlled(budget), storage)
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

    #[cfg(test)]
    fn set(&mut self, var: u32, binding: Option<Ty>) {
        ordinary(self.set_with(var, binding, &Ordinary, &UnifierStorage::empty()));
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
}

/// A world plus the type-parameter names of one definition.
pub struct WithParams<'a> {
    pub names: &'a dyn TypeNames,
    pub params: &'a [String],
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
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Names;

    impl TypeNames for Names {
        fn struct_name(&self, _id: StructId) -> &str {
            "Record"
        }

        fn enum_name(&self, _id: EnumId) -> &str {
            "Choice"
        }
    }

    fn nested(mut inner: Ty, depth: usize) -> Ty {
        for _ in 0..depth {
            inner = Ty::List(Box::new(inner));
        }
        inner
    }

    #[test]
    fn rebuilding_and_display_preserve_every_type_constructor() {
        let ty = Ty::Tuple(vec![
            Ty::Int,
            Ty::Float,
            Ty::Bool,
            Ty::Str,
            Ty::Never,
            Ty::Error,
            Ty::Var(9),
            Ty::Param(0),
            Ty::List(Box::new(Ty::Param(0))),
            Ty::Map(Box::new(Ty::Param(0)), Box::new(Ty::Param(1))),
            Ty::Set(Box::new(Ty::Param(1))),
            Ty::Deque(Box::new(Ty::Param(0))),
            Ty::Heap(Box::new(Ty::Param(1))),
            Ty::Fn(vec![Ty::Param(0), Ty::Param(1)], Box::new(Ty::unit())),
            Ty::Fn(
                vec![],
                Box::new(Ty::Task(Box::new(Ty::Chan(Box::new(Ty::Enum(
                    EnumId(0),
                    vec![Ty::Struct(StructId(0), vec![Ty::Param(0)])],
                )))))),
            ),
        ]);
        assert_eq!(ty, ty.clone());
        let instantiated = ty.instantiate(&[Ty::Int, Ty::Str]);
        assert_eq!(
            display(&instantiated, &Names),
            "(Int, Float, Bool, String, Never, {error}, _, Int, List<Int>, Map<Int, String>, Set<String>, Deque<Int>, Heap<String>, fn(Int, String), fn() -> Task<Channel<Choice<Record<Int>>>>)"
        );
        assert_ne!(
            Ty::Struct(StructId(0), vec![]),
            Ty::Struct(StructId(1), vec![])
        );
        assert_ne!(
            Ty::Enum(EnumId(0), vec![]),
            Ty::Enum(EnumId(0), vec![Ty::Int])
        );
        assert_ne!(Ty::List(Box::new(Ty::Int)), Ty::List(Box::new(Ty::Str)));
    }

    #[test]
    fn instantiation_does_not_rewrite_parameters_inside_its_arguments() {
        let argument = Ty::List(Box::new(Ty::Param(1)));
        assert_eq!(
            Ty::Param(0).instantiate(&[argument.clone(), Ty::Int]),
            argument
        );
        assert_eq!(Ty::Param(1).instantiate(&[]), Ty::Error);
    }

    #[test]
    fn unification_keeps_left_to_right_bindings_and_the_original_parent_error() {
        let mut u = Unifier::default();
        let first = u.fresh();
        let later = u.fresh();
        let left = Ty::Fn(
            vec![first.clone(), Ty::Int, later.clone()],
            Box::new(Ty::Bool),
        );
        let right = Ty::Fn(vec![Ty::Str, Ty::Bool, Ty::Float], Box::new(Ty::Str));
        assert_eq!(u.unify(&left, &right), Err((left.clone(), right.clone())));
        assert_eq!(u.known(&first), Ty::Str);
        assert!(!u.is_resolved(&later));
    }

    #[test]
    fn size_counts_bound_occurrences_and_mark_visits_each_free_variable_once() {
        let mut u = Unifier::default();
        let variable = u.fresh();
        let shared = u.fresh();
        u.unify(&shared, &Ty::List(Box::new(variable.clone())))
            .unwrap();
        let ty = Ty::Tuple(vec![shared.clone(), shared]);
        assert!(u.size_exceeds(&ty, 4));
        assert!(!u.size_exceeds(&ty, 5));
        assert!(!u.is_resolved(&ty));
        let checkpoint = u.checkpoint();
        u.mark(&ty);
        assert_eq!(u.trail.len(), 1);
        assert_eq!(u.known(&variable), Ty::Error);
        assert!(u.is_resolved(&ty));
        u.rollback(checkpoint);
        assert_eq!(u.known(&variable), variable);
    }

    #[test]
    fn type_operations_fit_a_small_host_stack_without_recursive_temporaries() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let depth = 8192;
                let template = nested(Ty::Param(0), depth);
                let concrete = template.instantiate(&[Ty::Int]);
                let copied = concrete.clone();
                assert!(concrete == copied);
                assert_eq!(display(&concrete, &Names).len(), depth * 6 + 3);

                let mut u = Unifier::default();
                let variable = u.fresh();
                let unknown = template.instantiate(std::slice::from_ref(&variable));
                assert!(!u.is_resolved(&unknown));
                assert!(u.size_exceeds(&unknown, MAX_TYPE_NODES));
                let known = u.known(&unknown);
                let unresolved = u.resolve(&unknown);
                assert!(known == unknown);
                assert!(unresolved == nested(Ty::Error, depth));
                assert!(u.unify(&unknown, &concrete).is_ok());
                let resolved = u.resolve(&unknown);
                assert!(resolved == concrete);

                let occurs_var = u.fresh();
                let occurs_ty = nested(occurs_var.clone(), depth);
                let Err((left, right)) = u.unify(&occurs_var, &occurs_ty) else {
                    panic!("a cyclic inference type was accepted");
                };
                drop((left, right));
                u.mark(&occurs_ty);
                assert!(u.is_resolved(&occurs_ty));

                let held = u.fresh();
                assert!(u.unify(&held, &concrete).is_ok());
                let held_result = u.known(&held);
                assert!(held_result == concrete);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn unifier_transactions_dispose_replaced_deep_types_iteratively() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut u = Unifier::default();
                u.fresh();
                u.set(0, Some(nested(Ty::Int, 8192)));
                let checkpoint = u.checkpoint();
                u.set(0, Some(nested(Ty::Str, 8192)));
                u.rollback(checkpoint);
                let checkpoint = u.checkpoint();
                u.set(0, Some(nested(Ty::Bool, 8192)));
                u.commit(checkpoint);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn unify_basics() {
        let mut u = Unifier::default();
        let v = u.fresh();
        assert!(u.unify(&v, &Ty::Int).is_ok());
        assert_eq!(u.shallow(&v), Ty::Int);
        assert!(u.unify(&v, &Ty::Float).is_err());
    }

    #[test]
    fn unify_generic_containers() {
        let mut u = Unifier::default();
        let elem = u.fresh();
        let list = Ty::List(Box::new(elem.clone()));
        assert!(u.unify(&list, &Ty::List(Box::new(Ty::Str))).is_ok());
        assert_eq!(u.resolve(&elem), Ty::Str);
    }

    #[test]
    fn never_unifies_without_binding() {
        let mut u = Unifier::default();
        let v = u.fresh();
        assert!(u.unify(&v, &Ty::Never).is_ok());
        assert!(u.unify(&v, &Ty::Int).is_ok());
        assert_eq!(u.resolve(&v), Ty::Int);
    }

    #[test]
    fn occurs_check() {
        let mut u = Unifier::default();
        let v = u.fresh();
        let list = Ty::List(Box::new(v.clone()));
        assert!(u.unify(&v, &list).is_err());
    }

    #[test]
    fn probe_does_not_commit() {
        let mut u = Unifier::default();
        let v = u.fresh();
        assert!(u.probe(&v, &Ty::Int));
        assert!(u.unify(&v, &Ty::Str).is_ok());
    }

    #[test]
    fn nested_commit_remains_undoable_by_its_parent() {
        let mut u = Unifier::default();
        let outer_var = u.fresh();
        let inner_var = u.fresh();
        let outer = u.checkpoint();
        u.unify(&outer_var, &Ty::Int).unwrap();
        let inner = u.checkpoint();
        u.unify(&inner_var, &Ty::Str).unwrap();
        u.commit(inner);
        assert_eq!(u.resolve(&outer_var), Ty::Int);
        assert_eq!(u.resolve(&inner_var), Ty::Str);

        u.rollback(outer);
        assert!(!u.is_resolved(&outer_var));
        assert!(!u.is_resolved(&inner_var));
        assert!(!u.has_open_transaction());
    }

    #[test]
    fn nested_rollback_keeps_the_parent_and_top_level_commit_keeps_state() {
        let mut u = Unifier::default();
        let outer_var = u.fresh();
        let inner_var = u.fresh();
        let outer = u.checkpoint();
        u.unify(&outer_var, &Ty::Int).unwrap();
        let inner = u.checkpoint();
        u.unify(&inner_var, &Ty::Str).unwrap();
        u.rollback(inner);
        assert_eq!(u.resolve(&outer_var), Ty::Int);
        assert!(!u.is_resolved(&inner_var));

        u.commit(outer);
        assert_eq!(u.resolve(&outer_var), Ty::Int);
        assert!(!u.has_open_transaction());
    }

    #[test]
    #[should_panic(expected = "unifier transactions must nest")]
    fn a_checkpoint_cannot_close_its_parent_before_its_child() {
        let mut u = Unifier::default();
        let outer = u.checkpoint();
        let _inner = u.checkpoint();
        u.rollback(outer);
    }
}
