//! What a REPL entry's program must keep of the one it replaces ([ADR-0145], section 6).

use std::collections::HashSet;

use crate::code::{Body, BodyId, Callee, Op, Program, Shape, Type, TypeId};
use crate::ids::{BuiltinId, Close, FnId, ModuleId};

const LOCAL_CHANGED: &str = "a retained local's type changed";
const CLOSURE_CHANGED: &str = "a retained closure's declaration changed";

/// Whether the verified program `next` may resume the state the verified program `previous` left: each local keeps its
/// type, each closure its declaration, and each function value what it calls.
pub fn verify_successor(previous: &Program, next: &Program) -> Result<(), &'static str> {
    let old = main_body(previous).ok_or("the previous session main is missing")?;
    let new = main_body(next).ok_or("the new session main is missing")?;
    let mut successor = Successor {
        previous,
        next,
        compared: HashSet::new(),
    };
    let kept = old.persistent as usize;
    if old.persistent > new.persistent
        || !successor.same_types(&old.entry[..kept], &new.entry[..kept])
    {
        return Err(LOCAL_CHANGED);
    }
    for body in &previous.bodies {
        let Some((module, site, instance)) = body.site else {
            continue;
        };
        let Some(&id) = next.closure_bodies.get(&(module.0, site, instance)) else {
            return Err(CLOSURE_CHANGED);
        };
        if !successor.same_declaration(body, next.body(id)) {
            return Err(CLOSURE_CHANGED);
        }
    }
    if previous
        .bodies
        .iter()
        .any(|body| holds_dictionary(previous, body))
        && !successor.same_conformances()
    {
        return Err(CLOSURE_CHANGED);
    }
    if !successor.same_calls(old.module) {
        return Err(CLOSURE_CHANGED);
    }
    Ok(())
}

fn main_body(program: &Program) -> Option<&Body> {
    let id = program.fn_body(program.main_fn()?)?;
    Some(program.body(id))
}

fn holds_dictionary(program: &Program, body: &Body) -> bool {
    body.captures
        .iter()
        .any(|capture| matches!(program.types.shape(capture.ty), Shape::Dict(..)))
}

/// What an instruction names outside its body.
enum Named {
    Callee(Callee),
    Body(BodyId),
}

fn named(program: &Program, op: Op) -> Option<Named> {
    Some(match op {
        Op::Call(_, callee, ..) => Named::Callee(program.resolve_callee(callee)),
        Op::FnRef(_, id) => Named::Callee(Callee::Fn(id)),
        Op::BuiltinRef(_, id) => Named::Callee(Callee::Builtin(id)),
        Op::StructCtorRef(_, id) => Named::Callee(Callee::Struct(id)),
        Op::VariantRef(_, id, variant) => Named::Callee(Callee::Variant(id, variant)),
        Op::ConstRef(_, id) => Named::Body(program.consts[id.0 as usize]),
        Op::Closure(_, body, _) | Op::CallDefault(_, body) => Named::Body(body),
        _ => return None,
    })
}

struct Successor<'program> {
    previous: &'program Program,
    next: &'program Program,
    compared: HashSet<(TypeId, TypeId)>,
}

impl Successor<'_> {
    fn same_declaration(&mut self, old: &Body, new: &Body) -> bool {
        old.params == new.params
            && old.generics == new.generics
            && self.same_shape(old.result, new.result)
            && self.same_types(&old.entry, &new.entry)
            && old.captures.len() == new.captures.len()
            && old.captures.iter().zip(&new.captures).all(|(left, right)| {
                left.storage == right.storage
                    && left.ownership == right.ownership
                    && self.same_shape(left.ty, right.ty)
            })
    }

    /// Whether every conformance keeps its number, which is all a dictionary names it by.
    fn same_conformances(&mut self) -> bool {
        let (previous, next) = (self.previous, self.next);
        previous.conformances.len() <= next.conformances.len()
            && previous
                .conformances
                .iter()
                .zip(&next.conformances)
                .all(|(old, new)| {
                    old.interface == new.interface
                        && old.generics == new.generics
                        && self.same_shapes(&old.args, &new.args)
                        && old.witnesses.len() == new.witnesses.len()
                        && old.witnesses.iter().zip(&new.witnesses).all(
                            |((old, old_args), (new, new_args))| {
                                old == new && self.same_shapes(old_args, new_args)
                            },
                        )
                })
    }

    fn same_shapes(&mut self, old: &[TypeId], new: &[TypeId]) -> bool {
        old.len() == new.len()
            && old
                .iter()
                .zip(new)
                .all(|(&left, &right)| self.same_shape(left, right))
    }

    /// Whether every function value the session's code builds, and each of the session's own bodies it reaches, calls the
    /// same functions. A session renames its own declarations, so only a name of the prelude can come to mean something
    /// else.
    fn same_calls(&self, session: ModuleId) -> bool {
        let mut pending = Vec::new();
        for body in self
            .previous
            .bodies
            .iter()
            .filter(|body| body.module == session)
        {
            for &op in &body.code {
                let value = match op {
                    Op::FnRef(_, id) => (self.previous.fns[id.0 as usize], self.function(id)),
                    Op::Closure(_, id, _) => (id, self.closure(id)),
                    _ => continue,
                };
                let (left, Some(right)) = value else {
                    return false;
                };
                pending.push((left, right));
            }
        }
        let mut seen = HashSet::new();
        while let Some((left, right)) = pending.pop() {
            let (old, new) = (self.previous.body(left), self.next.body(right));
            if old.module != session || !seen.insert(left) {
                continue;
            }
            let mut calls = old.code.iter().filter_map(|&op| named(self.previous, op));
            let mut others = new.code.iter().filter_map(|&op| named(self.next, op));
            loop {
                match (calls.next(), others.next()) {
                    (None, None) => break,
                    (Some(Named::Body(left)), Some(Named::Body(right))) => {
                        pending.push((left, right));
                    }
                    (Some(Named::Callee(left)), Some(Named::Callee(right)))
                        if self.same_callee(left, right) =>
                    {
                        for id in self.functions(left) {
                            let Some(right) = self.function(id) else {
                                return false;
                            };
                            pending.push((self.previous.fns[id.0 as usize], right));
                        }
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    /// The functions a call to `callee` in the previous program can enter, the `close` of a struct it makes included.
    fn functions(&self, callee: Callee) -> Vec<FnId> {
        match callee {
            Callee::Fn(id) => vec![id],
            Callee::Struct(id) => match self.previous.world.struct_info(id).close {
                Some(Close::Fn(close)) => vec![close],
                _ => Vec::new(),
            },
            Callee::Bound(_, index) => self.previous.bound_calls[index as usize]
                .arms
                .iter()
                .map(|&arm| self.previous.dictionary_calls[arm as usize].function)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The next program's body of the function `id` names in the previous one.
    fn function(&self, id: FnId) -> Option<BodyId> {
        let info = self.previous.world.fn_info(id);
        let site = (info.module, info.site, info.instance);
        self.next.fn_body(*self.next.world.fn_sites.get(&site)?)
    }

    /// The next program's body of the closure whose body in the previous one is `id`.
    fn closure(&self, id: BodyId) -> Option<BodyId> {
        let (module, site, instance) = self.previous.body(id).site?;
        self.next
            .closure_bodies
            .get(&(module.0, site, instance))
            .copied()
    }

    fn same_callee(&self, left: Callee, right: Callee) -> bool {
        match (left, right) {
            (Callee::Fn(left), Callee::Fn(right)) => self.same_function(left, right),
            (Callee::Builtin(left), Callee::Builtin(right)) => self.same_builtin(left, right),
            (Callee::Struct(..), Callee::Struct(..))
            | (Callee::Variant(..), Callee::Variant(..)) => left == right,
            (Callee::Value(_), Callee::Value(_)) | (Callee::Bound(..), Callee::Bound(..)) => true,
            _ => false,
        }
    }

    /// A program numbers only the functions it reaches, so an id means nothing in another one.
    fn same_function(&self, left: FnId, right: FnId) -> bool {
        let left = self.previous.world.fn_info(left);
        let right = self.next.world.fn_info(right);
        (left.module, left.site, left.instance) == (right.module, right.site, right.instance)
    }

    fn same_builtin(&self, left: BuiltinId, right: BuiltinId) -> bool {
        self.previous.world.builtins[left.0 as usize].id
            == self.next.world.builtins[right.0 as usize].id
    }

    fn same_close(&self, left: Option<Close>, right: Option<Close>) -> bool {
        match (left, right) {
            (None, None) => true,
            (Some(Close::Fn(left)), Some(Close::Fn(right))) => self.same_function(left, right),
            (Some(Close::Builtin(left)), Some(Close::Builtin(right))) => {
                self.same_builtin(left, right)
            }
            _ => false,
        }
    }

    fn same_types(&mut self, old: &[Type], new: &[Type]) -> bool {
        old.len() == new.len()
            && old.iter().zip(new).all(|pair| match pair {
                (Type::Void, Type::Void) => true,
                (&Type::Owned(left), &Type::Owned(right))
                | (&Type::Lent(left), &Type::Lent(right)) => self.same_shape(left, right),
                _ => false,
            })
    }

    fn same_shape(&mut self, left: TypeId, right: TypeId) -> bool {
        let (old, new) = (self.previous, self.next);
        let mut pending = vec![(left, right)];
        while let Some((a, b)) = pending.pop() {
            if !self.compared.insert((a, b)) {
                continue;
            }
            let (left, right) = (old.types.shape(a), new.types.shape(b));
            let head = match (left, right) {
                (Shape::Struct(a, _), Shape::Struct(b, _)) if a == b => {
                    let left = old.world.struct_info(*a);
                    let right = new.world.struct_info(*b);
                    if left.generics != right.generics
                        || left.fields != right.fields
                        || !self.same_close(left.close, right.close)
                        || left.field_types.len() != right.field_types.len()
                    {
                        return false;
                    }
                    pending.extend(
                        left.field_types
                            .iter()
                            .copied()
                            .zip(right.field_types.iter().copied()),
                    );
                    true
                }
                (Shape::Enum(a, _), Shape::Enum(b, _)) if a == b => {
                    let left = old.world.enum_info(*a);
                    let right = new.world.enum_info(*b);
                    if left.generics != right.generics
                        || left.variants != right.variants
                        || left.labels != right.labels
                        || left.payloads.len() != right.payloads.len()
                    {
                        return false;
                    }
                    for (old_fields, new_fields) in left.payloads.iter().zip(&right.payloads) {
                        if old_fields.len() != new_fields.len() {
                            return false;
                        }
                        pending.extend(old_fields.iter().copied().zip(new_fields.iter().copied()));
                    }
                    true
                }
                (Shape::Struct(..) | Shape::Enum(..), _) => false,
                (Shape::Dict(a, _), Shape::Dict(b, _)) | (Shape::Param(a), Shape::Param(b)) => {
                    a == b
                }
                (Shape::Fixed(a), Shape::Fixed(b)) => a == b,
                (Shape::Raw(a), Shape::Raw(b)) => a == b,
                _ => std::mem::discriminant(left) == std::mem::discriminant(right),
            };
            if !head || left.components().count() != right.components().count() {
                return false;
            }
            pending.extend(left.components().zip(right.components()));
        }
        true
    }
}
