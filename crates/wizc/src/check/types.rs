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

#[derive(Clone, PartialEq, Debug)]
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
    pub fn unit() -> Ty {
        Ty::Tuple(Vec::new())
    }

    pub fn is_unit(&self) -> bool {
        matches!(self, Ty::Tuple(elems) if elems.is_empty())
    }

    /// Substitutes `Param(i)` with `args[i]` — instantiating a generic signature.
    pub fn instantiate(&self, args: &[Ty]) -> Ty {
        match self {
            Ty::Param(i) => args.get(*i as usize).cloned().unwrap_or(Ty::Error),
            Ty::Tuple(elems) => Ty::Tuple(elems.iter().map(|t| t.instantiate(args)).collect()),
            Ty::List(t) => Ty::List(Box::new(t.instantiate(args))),
            Ty::Map(k, v) => Ty::Map(Box::new(k.instantiate(args)), Box::new(v.instantiate(args))),
            Ty::Set(t) => Ty::Set(Box::new(t.instantiate(args))),
            Ty::Deque(t) => Ty::Deque(Box::new(t.instantiate(args))),
            Ty::Heap(t) => Ty::Heap(Box::new(t.instantiate(args))),
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|t| t.instantiate(args)).collect(),
                Box::new(ret.instantiate(args)),
            ),
            Ty::Task(t) => Ty::Task(Box::new(t.instantiate(args))),
            Ty::Chan(t) => Ty::Chan(Box::new(t.instantiate(args))),
            Ty::Struct(id, targs) => {
                Ty::Struct(*id, targs.iter().map(|t| t.instantiate(args)).collect())
            }
            Ty::Enum(id, targs) => {
                Ty::Enum(*id, targs.iter().map(|t| t.instantiate(args)).collect())
            }
            _ => self.clone(),
        }
    }
}

/// How many nodes an inferred type may have. Reached only by types that grow
/// faster than the source that builds them, so the ceiling is far above anything
/// a program writes and well below what makes the checker crawl.
pub const MAX_TYPE_NODES: usize = 512;

/// Unification over inference variables. `Never` and `Error` unify with anything
/// without binding — divergence and prior errors never cascade.
///
/// Neither pins a variable, and an error must not: pinning one to `Error` makes
/// every later use of it unify silently, so a second, unrelated mistake about
/// the same variable goes unreported. What a mistake owes the reader is one
/// diagnostic, not fewer.
#[derive(Default, Debug)]
pub struct Unifier {
    bindings: Vec<Option<Ty>>,
    trail: Vec<(u32, Option<Ty>)>,
    transactions: u32,
}

#[derive(Clone, Copy)]
pub(super) struct UnifierCheckpoint {
    bindings: usize,
    trail: usize,
}

impl Unifier {
    pub(super) fn checkpoint(&mut self) -> UnifierCheckpoint {
        self.transactions += 1;
        UnifierCheckpoint {
            bindings: self.bindings.len(),
            trail: self.trail.len(),
        }
    }

    pub(super) fn rollback(&mut self, checkpoint: UnifierCheckpoint) {
        while self.trail.len() > checkpoint.trail {
            let (var, binding) = self.trail.pop().expect("a binding after the checkpoint");
            self.bindings[var as usize] = binding;
        }
        self.bindings.truncate(checkpoint.bindings);
        self.transactions -= 1;
        debug_assert!(self.transactions > 0 || self.trail.is_empty());
    }

    pub(super) fn commit(&mut self, checkpoint: UnifierCheckpoint) {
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
        self.bindings.push(None);
        Ty::Var(self.bindings.len() as u32 - 1)
    }

    pub fn fresh_many(&mut self, n: usize) -> Vec<Ty> {
        (0..n).map(|_| self.fresh()).collect()
    }

    /// Follows variable bindings one level.
    pub fn shallow(&self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        while let Ty::Var(v) = ty {
            match &self.bindings[v as usize] {
                Some(bound) => ty = bound.clone(),
                None => return Ty::Var(v),
            }
        }
        ty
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
        match self.shallow(ty) {
            Ty::Var(_) => Ty::Error,
            Ty::Tuple(elems) => Ty::Tuple(elems.iter().map(|t| self.resolve(t)).collect()),
            Ty::List(t) => Ty::List(Box::new(self.resolve(&t))),
            Ty::Map(k, v) => Ty::Map(Box::new(self.resolve(&k)), Box::new(self.resolve(&v))),
            Ty::Set(t) => Ty::Set(Box::new(self.resolve(&t))),
            Ty::Deque(t) => Ty::Deque(Box::new(self.resolve(&t))),
            Ty::Heap(t) => Ty::Heap(Box::new(self.resolve(&t))),
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|t| self.resolve(t)).collect(),
                Box::new(self.resolve(&ret)),
            ),
            Ty::Task(t) => Ty::Task(Box::new(self.resolve(&t))),
            Ty::Chan(t) => Ty::Chan(Box::new(self.resolve(&t))),
            Ty::Struct(id, args) => Ty::Struct(id, args.iter().map(|t| self.resolve(t)).collect()),
            Ty::Enum(id, args) => Ty::Enum(id, args.iter().map(|t| self.resolve(t)).collect()),
            other => other,
        }
    }

    /// Binds every variable still free in a type to `Error`.
    ///
    /// A unification that failed has already been reported; leaving its
    /// variables free means the next reader asks about a type nobody could
    /// have written, and complains again. Errors are marks, not walls
    /// ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    pub fn mark(&mut self, ty: &Ty) {
        match self.shallow(ty) {
            Ty::Var(v) => self.set(v, Some(Ty::Error)),
            Ty::List(t) | Ty::Set(t) | Ty::Deque(t) | Ty::Heap(t) | Ty::Task(t) | Ty::Chan(t) => {
                self.mark(&t)
            }
            Ty::Map(k, v) => {
                self.mark(&k);
                self.mark(&v);
            }
            Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => {
                for item in items {
                    self.mark(&item);
                }
            }
            Ty::Fn(params, ret) => {
                for param in params {
                    self.mark(&param);
                }
                self.mark(&ret);
            }
            _ => {}
        }
    }

    /// Fully resolves, leaving what is still unknown as a variable.
    ///
    /// `resolve` answers "what is this type" and has to give an answer;
    /// this answers "what is known about this type", which a hole asks.
    pub fn known(&self, ty: &Ty) -> Ty {
        match self.shallow(ty) {
            Ty::Tuple(elems) => Ty::Tuple(elems.iter().map(|t| self.known(t)).collect()),
            Ty::List(t) => Ty::List(Box::new(self.known(&t))),
            Ty::Map(k, v) => Ty::Map(Box::new(self.known(&k)), Box::new(self.known(&v))),
            Ty::Set(t) => Ty::Set(Box::new(self.known(&t))),
            Ty::Deque(t) => Ty::Deque(Box::new(self.known(&t))),
            Ty::Heap(t) => Ty::Heap(Box::new(self.known(&t))),
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|t| self.known(t)).collect(),
                Box::new(self.known(&ret)),
            ),
            Ty::Task(t) => Ty::Task(Box::new(self.known(&t))),
            Ty::Chan(t) => Ty::Chan(Box::new(self.known(&t))),
            Ty::Struct(id, args) => Ty::Struct(id, args.iter().map(|t| self.known(t)).collect()),
            Ty::Enum(id, args) => Ty::Enum(id, args.iter().map(|t| self.known(t)).collect()),
            other => other,
        }
    }

    /// Whether the type has more than `limit` nodes, counted through bindings and
    /// stopped as soon as the answer is known.
    ///
    /// A type's written size bounds nothing: `let v = (u, u)` doubles what `u`
    /// names, so a type grows `2^n` over `n` lines of ordinary source. The parser
    /// bounds how deeply a program may be *written*
    /// ([`MAX_NESTING`](../syntax/parser.rs)); this bounds how deeply one may be
    /// inferred.
    pub fn size_exceeds(&self, ty: &Ty, limit: usize) -> bool {
        fn walk(u: &Unifier, ty: &Ty, budget: &mut usize) -> bool {
            if *budget == 0 {
                return true;
            }
            *budget -= 1;
            let mut over = |parts: &[Ty]| parts.iter().any(|t| walk(u, t, budget));
            match u.shallow_ref(ty) {
                Ty::Tuple(parts) | Ty::Struct(_, parts) | Ty::Enum(_, parts) => over(parts),
                Ty::List(t) | Ty::Set(t) | Ty::Deque(t) | Ty::Heap(t) => walk(u, t, budget),
                Ty::Task(t) | Ty::Chan(t) => walk(u, t, budget),
                Ty::Map(k, v) => walk(u, k, budget) || walk(u, v, budget),
                Ty::Fn(params, ret) => over(params) || walk(u, ret, budget),
                _ => false,
            }
        }
        let mut budget = limit;
        walk(self, ty, &mut budget)
    }

    pub fn is_resolved(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Var(_) => false,
            Ty::Tuple(elems) => elems.iter().all(|t| self.is_resolved(t)),
            Ty::List(t) | Ty::Set(t) | Ty::Deque(t) | Ty::Heap(t) => self.is_resolved(&t),
            Ty::Map(k, v) => self.is_resolved(&k) && self.is_resolved(&v),
            Ty::Fn(params, ret) => {
                params.iter().all(|t| self.is_resolved(t)) && self.is_resolved(&ret)
            }
            Ty::Task(t) | Ty::Chan(t) => self.is_resolved(&t),
            Ty::Struct(_, args) | Ty::Enum(_, args) => args.iter().all(|t| self.is_resolved(t)),
            _ => true,
        }
    }

    pub fn unify(&mut self, a: &Ty, b: &Ty) -> Result<(), (Ty, Ty)> {
        let a = self.shallow(a);
        let b = self.shallow(b);
        match (&a, &b) {
            (Ty::Error, _) | (_, Ty::Error) => Ok(()),
            (Ty::Never, _) | (_, Ty::Never) => Ok(()),
            (Ty::Var(x), Ty::Var(y)) if x == y => Ok(()),
            (Ty::Var(x), _) => self.bind(*x, b),
            (_, Ty::Var(y)) => self.bind(*y, a),
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Str, Ty::Str) => Ok(()),
            (Ty::Param(x), Ty::Param(y)) if x == y => Ok(()),
            (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => {
                self.unify_all(xs, ys).map_err(|_| (a.clone(), b.clone()))
            }
            (Ty::List(x), Ty::List(y)) => self.unify(x, y).map_err(|_| (a.clone(), b.clone())),
            (Ty::Set(x), Ty::Set(y))
            | (Ty::Deque(x), Ty::Deque(y))
            | (Ty::Heap(x), Ty::Heap(y)) => self.unify(x, y).map_err(|_| (a.clone(), b.clone())),
            (Ty::Map(xk, xv), Ty::Map(yk, yv)) => self
                .unify(xk, yk)
                .and_then(|()| self.unify(xv, yv))
                .map_err(|_| (a.clone(), b.clone())),
            (Ty::Fn(xp, xr), Ty::Fn(yp, yr)) if xp.len() == yp.len() => self
                .unify_all(xp, yp)
                .and_then(|()| self.unify(xr, yr))
                .map_err(|_| (a.clone(), b.clone())),
            (Ty::Task(x), Ty::Task(y)) | (Ty::Chan(x), Ty::Chan(y)) => {
                self.unify(x, y).map_err(|_| (a.clone(), b.clone()))
            }
            (Ty::Struct(x, xa), Ty::Struct(y, ya)) if x == y => {
                self.unify_all(xa, ya).map_err(|_| (a.clone(), b.clone()))
            }
            (Ty::Enum(x, xa), Ty::Enum(y, ya)) if x == y => {
                self.unify_all(xa, ya).map_err(|_| (a.clone(), b.clone()))
            }
            _ => Err((a, b)),
        }
    }

    fn unify_all(&mut self, xs: &[Ty], ys: &[Ty]) -> Result<(), (Ty, Ty)> {
        for (x, y) in xs.iter().zip(ys) {
            self.unify(x, y)?;
        }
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
        let slot = &mut self.bindings[var as usize];
        if self.transactions > 0 {
            self.trail.push((var, slot.clone()));
        }
        *slot = binding;
    }

    fn occurs(&self, var: u32, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Var(v) => v == var,
            Ty::Tuple(elems) => elems.iter().any(|t| self.occurs(var, t)),
            Ty::List(t) | Ty::Set(t) | Ty::Deque(t) | Ty::Heap(t) => self.occurs(var, &t),
            Ty::Map(k, v) => self.occurs(var, &k) || self.occurs(var, &v),
            Ty::Fn(params, ret) => {
                params.iter().any(|t| self.occurs(var, t)) || self.occurs(var, &ret)
            }
            Ty::Task(t) | Ty::Chan(t) => self.occurs(var, &t),
            Ty::Struct(_, args) | Ty::Enum(_, args) => args.iter().any(|t| self.occurs(var, t)),
            _ => false,
        }
    }

    /// Whether `a` and `b` could unify, without committing any bindings.
    pub fn probe(&self, a: &Ty, b: &Ty) -> bool {
        let mut scratch = Unifier {
            bindings: self.bindings.clone(),
            trail: Vec::new(),
            transactions: 0,
        };
        scratch.unify(a, b).is_ok()
    }

    /// The joined type of two branches: divergence defers to the other side.
    pub fn join(&self, a: &Ty, b: &Ty) -> Ty {
        if matches!(self.shallow(a), Ty::Never) {
            b.clone()
        } else {
            a.clone()
        }
    }
}

pub fn display(ty: &Ty, names: &dyn TypeNames) -> String {
    let mut out = String::new();
    write_ty(&mut out, ty, names);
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

fn write_ty(out: &mut String, ty: &Ty, names: &dyn TypeNames) {
    match ty {
        Ty::Int => out.push_str("Int"),
        Ty::Float => out.push_str("Float"),
        Ty::Bool => out.push_str("Bool"),
        Ty::Str => out.push_str("String"),
        Ty::Never => out.push_str("Never"),
        Ty::Error => out.push_str("{error}"),
        Ty::Var(_) => out.push('_'),
        Ty::Param(i) => match names.param_name(*i) {
            Some(name) => out.push_str(name),
            None => out.push_str(&anonymous_param(*i)),
        },
        Ty::Tuple(elems) if elems.is_empty() => out.push_str("()"),
        Ty::Tuple(elems) => {
            out.push('(');
            for (i, t) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_ty(out, t, names);
            }
            out.push(')');
        }
        Ty::List(t) => {
            out.push_str("List<");
            write_ty(out, t, names);
            out.push('>');
        }
        Ty::Map(k, v) => {
            out.push_str("Map<");
            write_ty(out, k, names);
            out.push_str(", ");
            write_ty(out, v, names);
            out.push('>');
        }
        Ty::Set(t) => {
            out.push_str("Set<");
            write_ty(out, t, names);
            out.push('>');
        }
        Ty::Heap(t) => {
            out.push_str("Heap<");
            write_ty(out, t, names);
            out.push('>');
        }
        Ty::Deque(t) => {
            out.push_str("Deque<");
            write_ty(out, t, names);
            out.push('>');
        }
        Ty::Fn(params, ret) => {
            out.push_str("fn(");
            for (i, t) in params.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_ty(out, t, names);
            }
            out.push(')');
            if !ret.is_unit() {
                out.push_str(" -> ");
                write_ty(out, ret, names);
            }
        }
        Ty::Task(t) => {
            out.push_str("Task<");
            write_ty(out, t, names);
            out.push('>');
        }
        Ty::Chan(t) => {
            out.push_str("Channel<");
            write_ty(out, t, names);
            out.push('>');
        }
        Ty::Struct(id, args) => write_named(out, names.struct_name(*id), args, names),
        Ty::Enum(id, args) => write_named(out, names.enum_name(*id), args, names),
    }
}

fn write_named(out: &mut String, name: &str, args: &[Ty], names: &dyn TypeNames) {
    out.push_str(name);
    if !args.is_empty() {
        out.push('<');
        for (i, t) in args.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            write_ty(out, t, names);
        }
        out.push('>');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
