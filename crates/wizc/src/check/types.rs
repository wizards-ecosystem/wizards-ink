mod drop;
mod walk;

use walk::{Rewrite, discard, rebuild};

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

#[derive(Debug)]
pub enum Ty {
    Int,
    Float,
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
    pub(crate) fn take(&mut self) -> Ty {
        std::mem::replace(self, Ty::Error)
    }

    pub fn unit() -> Ty {
        Ty::Tuple(Vec::new())
    }

    pub fn is_unit(&self) -> bool {
        matches!(self, Ty::Tuple(elems) if elems.is_empty())
    }

    /// Substitutes `Param(i)` with `args[i]` — instantiating a generic signature.
    pub fn instantiate(&self, args: &[Ty]) -> Ty {
        rebuild(self, |ty| match ty {
            Ty::Param(index) => {
                Rewrite::Replace(args.get(*index as usize).cloned().unwrap_or(Ty::Error))
            }
            _ => Rewrite::Descend(ty),
        })
    }
}

/// How many nodes an inferred type may have ([ADR-0121]): far above anything a
/// program writes, well below what makes the checker crawl.
pub const MAX_TYPE_NODES: usize = 512;

/// Unification over inference variables. `Never` and `Error` unify with anything
/// without binding — divergence and prior errors never cascade.
///
/// Neither pins a variable, and an error must not: pinning one to `Error` makes
/// every later use of it unify silently, so a second, unrelated mistake about
/// the same variable goes unreported. What a mistake owes the reader is one
/// diagnostic, not fewer.
#[derive(Default, Debug, PartialEq)]
pub struct Unifier {
    bindings: Vec<Option<Ty>>,
    trail: Vec<(u32, Option<Ty>)>,
    transactions: u32,
}

pub(super) struct UnifierCheckpoint {
    bindings: usize,
    trail: usize,
    depth: u32,
}

impl Unifier {
    pub(super) fn checkpoint(&mut self) -> UnifierCheckpoint {
        let Self {
            bindings,
            trail,
            transactions,
        } = self;
        *transactions += 1;
        UnifierCheckpoint {
            bindings: bindings.len(),
            trail: trail.len(),
            depth: *transactions,
        }
    }

    pub(super) fn rollback(&mut self, checkpoint: UnifierCheckpoint) {
        assert_eq!(
            self.transactions, checkpoint.depth,
            "unifier transactions must nest"
        );
        while self.trail.len() > checkpoint.trail {
            let (var, binding) = self.trail.pop().expect("a binding after the checkpoint");
            let discarded = std::mem::replace(&mut self.bindings[var as usize], binding);
            discard(discarded);
        }
        discard(self.bindings.drain(checkpoint.bindings..).flatten());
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
            discard(self.trail.drain(..).filter_map(|(_, binding)| binding));
        }
    }

    pub(super) fn has_open_transaction(&self) -> bool {
        self.transactions != 0 || !self.trail.is_empty()
    }

    pub fn fresh(&mut self) -> Ty {
        self.bindings.push(None);
        Ty::Var(self.bindings.len() as u32 - 1)
    }

    pub fn fresh_many(&mut self, n: usize) -> Vec<Ty> {
        (0..n).map(|_| self.fresh()).collect()
    }

    /// Follows variable bindings one level.
    pub fn shallow(&self, ty: &Ty) -> Ty {
        self.shallow_ref(ty).clone()
    }

    /// [`Self::shallow`] without the clone, for walks that only read.
    fn shallow_ref<'a>(&'a self, ty: &'a Ty) -> &'a Ty {
        let mut ty = ty;
        while let Ty::Var(v) = ty {
            match &self.bindings[*v as usize] {
                Some(bound) => ty = bound,
                None => return ty,
            }
        }
        ty
    }

    /// Fully resolves; unresolved variables become `Error`.
    pub fn resolve(&self, ty: &Ty) -> Ty {
        rebuild(ty, |ty| match self.shallow_ref(ty) {
            Ty::Var(_) => Rewrite::Replace(Ty::Error),
            ty => Rewrite::Descend(ty),
        })
    }

    /// Binds every variable still free in a type to `Error`.
    ///
    /// A unification that failed has already been reported; leaving its
    /// variables free means the next reader asks about a type nobody could
    /// have written, and complains again. Errors are marks, not walls
    /// ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    pub fn mark(&mut self, ty: &Ty) {
        let mut pending = vec![ty];
        let mut variables = Vec::new();
        while let Some(ty) = pending.pop() {
            let ty = self.shallow_ref(ty);
            match ty {
                Ty::Var(var) => variables.push(*var),
                _ => pending.extend(ty.children().rev()),
            }
        }
        for var in variables {
            if self.bindings[var as usize].is_none() {
                self.set(var, Some(Ty::Error));
            }
        }
    }

    /// Fully resolves, leaving what is still unknown as a variable.
    ///
    /// `resolve` answers "what is this type" and has to give an answer;
    /// this answers "what is known about this type", which a hole asks.
    pub fn known(&self, ty: &Ty) -> Ty {
        rebuild(ty, |ty| Rewrite::Descend(self.shallow_ref(ty)))
    }

    /// Whether the type has more than `limit` nodes, counted through bindings and
    /// stopped as soon as the answer is known.
    pub fn size_exceeds(&self, ty: &Ty, limit: usize) -> bool {
        let mut pending = vec![ty];
        let mut budget = limit;
        while let Some(ty) = pending.pop() {
            if budget == 0 {
                return true;
            }
            budget -= 1;
            pending.extend(self.shallow_ref(ty).children().rev());
        }
        false
    }

    pub fn is_resolved(&self, ty: &Ty) -> bool {
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            let ty = self.shallow_ref(ty);
            if matches!(ty, Ty::Var(_)) {
                return false;
            }
            pending.extend(ty.children().rev());
        }
        true
    }

    pub fn unify(&mut self, a: &Ty, b: &Ty) -> Result<(), (Ty, Ty)> {
        let originals = match (self.shallow(a), self.shallow(b)) {
            (Ty::Error | Ty::Never, other) | (other, Ty::Error | Ty::Never) => {
                discard([other]);
                return Ok(());
            }
            (Ty::Var(x), Ty::Var(y)) if x == y => return Ok(()),
            (Ty::Var(var), ty) | (ty, Ty::Var(var)) => return self.bind(var, ty),
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Str, Ty::Str) => return Ok(()),
            (Ty::Param(x), Ty::Param(y)) if x == y => return Ok(()),
            pair => pair,
        };
        let mut pending = vec![(originals.0.clone(), originals.1.clone())];
        while let Some((a, b)) = pending.pop() {
            let mut a = if matches!(a, Ty::Var(_)) {
                self.shallow(&a)
            } else {
                a
            };
            let mut b = if matches!(b, Ty::Var(_)) {
                self.shallow(&b)
            } else {
                b
            };
            let compatible = match (&mut a, &mut b) {
                (Ty::Error | Ty::Never, _) | (_, Ty::Error | Ty::Never) => true,
                (Ty::Var(x), Ty::Var(y)) if x == y => true,
                (Ty::Var(var), ty) | (ty, Ty::Var(var)) => match self.bind(*var, ty.take()) {
                    Ok(()) => true,
                    Err((left, right)) => {
                        discard([left, right]);
                        false
                    }
                },
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str) => true,
                (Ty::Param(x), Ty::Param(y)) if x == y => true,
                (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => {
                    schedule_pairs(&mut pending, std::mem::take(xs), std::mem::take(ys));
                    true
                }
                (Ty::List(x), Ty::List(y))
                | (Ty::Set(x), Ty::Set(y))
                | (Ty::Deque(x), Ty::Deque(y))
                | (Ty::Heap(x), Ty::Heap(y))
                | (Ty::Task(x), Ty::Task(y))
                | (Ty::Chan(x), Ty::Chan(y)) => {
                    pending.push((x.take(), y.take()));
                    true
                }
                (Ty::Map(xk, xv), Ty::Map(yk, yv)) => {
                    pending.push((xv.take(), yv.take()));
                    pending.push((xk.take(), yk.take()));
                    true
                }
                (Ty::Fn(xp, xr), Ty::Fn(yp, yr)) if xp.len() == yp.len() => {
                    pending.push((xr.take(), yr.take()));
                    schedule_pairs(&mut pending, std::mem::take(xp), std::mem::take(yp));
                    true
                }
                (Ty::Struct(x, xa), Ty::Struct(y, ya)) if x == y => {
                    schedule_pairs(&mut pending, std::mem::take(xa), std::mem::take(ya));
                    true
                }
                (Ty::Enum(x, xa), Ty::Enum(y, ya)) if x == y => {
                    schedule_pairs(&mut pending, std::mem::take(xa), std::mem::take(ya));
                    true
                }
                _ => false,
            };
            if !compatible {
                discard(pending.into_iter().flat_map(|(left, right)| [left, right]));
                return Err(originals);
            }
        }
        discard([originals.0, originals.1]);
        Ok(())
    }

    fn bind(&mut self, var: u32, ty: Ty) -> Result<(), (Ty, Ty)> {
        if self.occurs(var, &ty) {
            return Err((Ty::Var(var), ty));
        }
        self.set(var, Some(ty));
        Ok(())
    }

    fn set(&mut self, var: u32, binding: Option<Ty>) {
        let old = std::mem::replace(&mut self.bindings[var as usize], binding);
        if self.transactions > 0 {
            self.trail.push((var, old));
        } else {
            discard(old);
        }
    }

    fn occurs(&self, var: u32, ty: &Ty) -> bool {
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            let ty = self.shallow_ref(ty);
            if matches!(ty, Ty::Var(found) if *found == var) {
                return true;
            }
            pending.extend(ty.children().rev());
        }
        false
    }

    /// Whether `a` and `b` could unify, without committing any bindings.
    pub fn probe(&self, a: &Ty, b: &Ty) -> bool {
        let mut scratch = Unifier {
            bindings: self.bindings.clone(),
            trail: Vec::new(),
            transactions: 0,
        };
        match scratch.unify(a, b) {
            Ok(()) => true,
            Err((left, right)) => {
                discard([left, right]);
                false
            }
        }
    }

    /// The joined type of two branches: divergence defers to the other side.
    pub fn join(&self, a: &Ty, b: &Ty) -> Ty {
        if matches!(self.shallow_ref(a), Ty::Never) {
            b.clone()
        } else {
            a.clone()
        }
    }
}

pub fn display(ty: &Ty, names: &dyn TypeNames) -> String {
    let mut out = String::new();
    walk::write(&mut out, ty, names);
    out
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

/// What to call a type parameter nobody named — a builtin's, say.
///
/// `T0` is the index the IR holds, and reading it back out is reading an
/// implementation detail. The letters are what the author would have written.
fn anonymous_param(index: u32) -> String {
    const LETTERS: [&str; 7] = ["T", "U", "V", "W", "X", "Y", "Z"];
    match LETTERS.get(index as usize) {
        Some(letter) => (*letter).to_string(),
        None => format!("T{index}"),
    }
}

fn schedule_pairs(pending: &mut Vec<(Ty, Ty)>, mut left: Vec<Ty>, mut right: Vec<Ty>) {
    let count = left.len().min(right.len());
    pending.extend(left.drain(..count).zip(right.drain(..count)).rev());
    discard(left);
    discard(right);
}

impl Drop for Unifier {
    fn drop(&mut self) {
        discard(self.bindings.drain(..).flatten());
        discard(self.trail.drain(..).filter_map(|(_, binding)| binding));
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
                assert!(u.unify(&unknown, &concrete).is_ok());
                let resolved = u.resolve(&unknown);
                assert!(resolved == concrete);

                let occurs_var = u.fresh();
                let occurs_ty = nested(occurs_var.clone(), depth);
                let Err((left, right)) = u.unify(&occurs_var, &occurs_ty) else {
                    panic!("a cyclic inference type was accepted");
                };
                discard([left, right]);
                u.mark(&occurs_ty);
                assert!(u.is_resolved(&occurs_ty));

                let held = u.fresh();
                assert!(u.unify(&held, &concrete).is_ok());
                let held_result = u.known(&held);
                assert!(held_result == concrete);
                discard([
                    template,
                    concrete,
                    copied,
                    unknown,
                    known,
                    unresolved,
                    resolved,
                    occurs_ty,
                    held_result,
                ]);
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
