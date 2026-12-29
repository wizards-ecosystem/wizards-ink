//! What a register holds at an instruction: a type from the program's table, the representation the
//! engines distinguish it by, and whether its frame owns it ([ADR-0228], [ADR-0236] item 2).

use std::collections::{BTreeMap, HashMap};

use crate::ids::{EnumId, StructId};
use crate::numeric::{FloatKind, IntKind, NumKind};
use crate::prelude::{FAULT, SECRET};

use super::{Reg, ScalarType};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Rep {
    Int,
    Float,
    /// An integer domain other than `Int`.
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Unit,
    Str,
    Bytes,
    Secret,
    Host(StructId),
    List,
    Map,
    Set,
    Deque,
    Heap,
    Tuple(u32),
    Struct(StructId),
    Enum(EnumId),
    Closure,
    /// A function value of any callable kind.
    Callable,
    Task,
    Chan,
    Fault,
    /// A value of a type parameter, a dictionary, or none at all: nothing an engine specializes on.
    Any,
}

impl Rep {
    pub fn of_struct(id: StructId) -> Self {
        if id == FAULT {
            Self::Fault
        } else if id == SECRET {
            Self::Secret
        } else if crate::types::catalogue::opaque(id) {
            Self::Host(id)
        } else {
            Self::Struct(id)
        }
    }

    /// A struct, an enum or a non-empty tuple: a value held in a block.
    pub const fn is_block(self) -> bool {
        matches!(self, Self::Struct(_) | Self::Enum(_) | Self::Tuple(1..))
    }

    /// The unboxed slot this representation lives in, when it has one.
    pub fn scalar(self) -> Option<ScalarType> {
        match self {
            Self::Int => Some(ScalarType::Int),
            Self::Float => Some(ScalarType::Float),
            Self::Fixed(kind) => ScalarType::of(NumKind::Int(kind)),
            Self::Raw(kind) => Some(ScalarType::Raw(kind)),
            Self::Bool => Some(ScalarType::Bool),
            Self::Unit => Some(ScalarType::Unit),
            _ => None,
        }
    }
}

/// An entry of the program's type table.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TypeId(pub u32);

/// What one entry of the type table is, its components named by their entries.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    /// No value has it: what a call that never returns writes.
    Never,
    Int,
    Float,
    /// A fixed-width integer domain other than `Int`.
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Unit,
    Str,
    Bytes,
    List(TypeId),
    Map(TypeId, TypeId),
    Set(TypeId),
    Deque(TypeId),
    Heap(TypeId),
    /// Without elements only as what is left of a resource with no fields taken apart; `()` is `Unit`.
    Tuple(Vec<TypeId>),
    /// A declaration at its type arguments; its fields are the declaration's field types instantiated.
    Struct(StructId, Vec<TypeId>),
    Enum(EnumId, Vec<TypeId>),
    /// A closure value: its parameters and result. Only ever a register's own type, never a part.
    Closure(Vec<TypeId>, TypeId),
    /// A function value of any callable kind.
    Callable(Vec<TypeId>, TypeId),
    Task(TypeId),
    Chan(TypeId),
    /// A type parameter of the scope it appears in, equal only to itself.
    Param(u32),
    /// The dictionary of an interface at its type arguments, Self last.
    Dict(u32, Vec<TypeId>),
}

impl Shape {
    pub fn of_number(kind: NumKind) -> Self {
        match kind {
            NumKind::Int(IntKind::I64) => Self::Int,
            NumKind::Int(kind) => Self::Fixed(kind),
            NumKind::Raw(kind) => Self::Raw(kind),
        }
    }

    /// The entries it names, in encoding order.
    pub fn components(&self) -> impl Iterator<Item = TypeId> + '_ {
        let (single, many, last): (Option<TypeId>, &[TypeId], Option<TypeId>) = match self {
            Self::List(element)
            | Self::Set(element)
            | Self::Deque(element)
            | Self::Heap(element)
            | Self::Task(element)
            | Self::Chan(element) => (Some(*element), &[], None),
            Self::Map(key, value) => (Some(*key), &[], Some(*value)),
            Self::Tuple(parts)
            | Self::Struct(_, parts)
            | Self::Enum(_, parts)
            | Self::Dict(_, parts) => (None, parts, None),
            Self::Closure(params, result) | Self::Callable(params, result) => {
                (None, params, Some(*result))
            }
            _ => (None, &[], None),
        };
        single.into_iter().chain(many.iter().copied()).chain(last)
    }

    /// Whether two shapes are one constructor, so their components correspond one to one.
    pub fn same_constructor(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Struct(id, _), Self::Struct(other, _)) => id == other,
            (Self::Enum(id, _), Self::Enum(other, _)) => id == other,
            (Self::Dict(id, parts), Self::Dict(other, others)) => {
                id == other && parts.len() == others.len()
            }
            (Self::Tuple(parts), Self::Tuple(others))
            | (Self::Closure(parts, _), Self::Closure(others, _))
            | (Self::Callable(parts, _), Self::Callable(others, _)) => parts.len() == others.len(),
            (Self::Fixed(kind), Self::Fixed(other)) => kind == other,
            (Self::Raw(kind), Self::Raw(other)) => kind == other,
            (Self::Param(index), Self::Param(other)) => index == other,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// The same shape with its components replaced, in encoding order.
    pub(crate) fn rebuilt(&self, parts: &[TypeId]) -> Self {
        let mut parts = parts.iter().copied();
        let mut next = || parts.next().unwrap_or(TypeId(0));
        match self {
            Self::List(_) => Self::List(next()),
            Self::Set(_) => Self::Set(next()),
            Self::Deque(_) => Self::Deque(next()),
            Self::Heap(_) => Self::Heap(next()),
            Self::Task(_) => Self::Task(next()),
            Self::Chan(_) => Self::Chan(next()),
            Self::Map(..) => {
                let key = next();
                Self::Map(key, next())
            }
            Self::Tuple(old) => Self::Tuple(old.iter().map(|_| next()).collect()),
            Self::Struct(id, old) => Self::Struct(*id, old.iter().map(|_| next()).collect()),
            Self::Enum(id, old) => Self::Enum(*id, old.iter().map(|_| next()).collect()),
            Self::Dict(id, old) => Self::Dict(*id, old.iter().map(|_| next()).collect()),
            Self::Closure(old, _) => {
                let params = old.iter().map(|_| next()).collect();
                Self::Closure(params, next())
            }
            Self::Callable(old, _) => {
                let params = old.iter().map(|_| next()).collect();
                Self::Callable(params, next())
            }
            shape => shape.clone(),
        }
    }

    pub fn rep(&self) -> Rep {
        match self {
            Self::Never | Self::Param(_) | Self::Dict(..) => Rep::Any,
            Self::Int => Rep::Int,
            Self::Float => Rep::Float,
            Self::Fixed(kind) => Rep::Fixed(*kind),
            Self::Raw(kind) => Rep::Raw(*kind),
            Self::Bool => Rep::Bool,
            Self::Unit => Rep::Unit,
            Self::Str => Rep::Str,
            Self::Bytes => Rep::Bytes,
            Self::List(_) => Rep::List,
            Self::Map(..) => Rep::Map,
            Self::Set(_) => Rep::Set,
            Self::Deque(_) => Rep::Deque,
            Self::Heap(_) => Rep::Heap,
            Self::Tuple(parts) => Rep::Tuple(parts.len() as u32),
            Self::Struct(id, _) => Rep::of_struct(*id),
            Self::Enum(id, _) => Rep::Enum(*id),
            Self::Closure(..) => Rep::Closure,
            Self::Callable(..) => Rep::Callable,
            Self::Task(_) => Rep::Task,
            Self::Chan(_) => Rep::Chan,
        }
    }
}

/// How deep a type of an image may nest, so no pass recurses further than this on any bytes.
pub const MAX_TYPE_DEPTH: u32 = 128;

/// What a template's variables stand for: the callee's or declaration's type parameters, each
/// bound at most once.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Binding(Vec<(u32, TypeId)>);

impl Binding {
    /// Each variable `i` stands for `args[i]`.
    pub fn of(args: &[TypeId]) -> Self {
        Self((0..).zip(args.iter().copied()).collect())
    }

    pub fn get(&self, index: u32) -> Option<TypeId> {
        self.0
            .iter()
            .find(|(bound, _)| *bound == index)
            .map(|&(_, ty)| ty)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, TypeId)> + '_ {
        self.0.iter().copied()
    }

    /// Binds `index`, joining an uninhabited occurrence with a later inhabited one.
    fn set(&mut self, index: u32, ty: TypeId, types: &mut Types, whole: bool) -> bool {
        if let Some((_, bound)) = self.0.iter_mut().find(|(slot, _)| *slot == index) {
            if whole {
                let Some(joined) = types.join(*bound, ty) else {
                    return false;
                };
                *bound = joined;
                true
            } else {
                *bound == ty
            }
        } else {
            self.0.push((index, ty));
            true
        }
    }

    /// The arguments `0..count`, when each is bound.
    pub fn args(&self, count: u32) -> Option<Vec<TypeId>> {
        (0..count).map(|index| self.get(index)).collect()
    }
}

/// The program's type table: each shape once, so two types are equal exactly when their ids are.
#[derive(Clone, Default, Debug)]
pub struct Types {
    shapes: Vec<Shape>,
    index: HashMap<Shape, TypeId>,
    /// Per entry, one past the highest `Param` in it, or zero.
    params: Vec<u32>,
    /// Per entry, how deep it nests: a leaf is 1.
    depths: Vec<u32>,
}

impl Types {
    pub fn intern(&mut self, shape: Shape) -> TypeId {
        if let Some(&id) = self.index.get(&shape) {
            return id;
        }
        let id = TypeId(self.shapes.len() as u32);
        let params = match shape {
            Shape::Param(index) => index.saturating_add(1),
            _ => shape
                .components()
                .map(|part| self.params(part))
                .max()
                .unwrap_or(0),
        };
        let depth = shape
            .components()
            .map(|part| self.depth(part))
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.params.push(params);
        self.depths.push(depth);
        self.index.insert(shape.clone(), id);
        self.shapes.push(shape);
        id
    }

    pub fn find(&self, shape: &Shape) -> Option<TypeId> {
        self.index.get(shape).copied()
    }

    pub fn get(&self, id: TypeId) -> Option<&Shape> {
        self.shapes.get(id.0 as usize)
    }

    /// The shape of an entry of this table.
    pub fn shape(&self, id: TypeId) -> &Shape {
        &self.shapes[id.0 as usize]
    }

    pub fn rep(&self, id: TypeId) -> Rep {
        self.get(id).map_or(Rep::Any, Shape::rep)
    }

    /// One past the highest type parameter it names, or zero.
    pub fn params(&self, id: TypeId) -> u32 {
        self.params.get(id.0 as usize).copied().unwrap_or(u32::MAX)
    }

    pub fn depth(&self, id: TypeId) -> u32 {
        self.depths.get(id.0 as usize).copied().unwrap_or(u32::MAX)
    }

    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }

    pub fn never(&mut self) -> TypeId {
        self.intern(Shape::Never)
    }

    pub fn is_never(&self, id: TypeId) -> bool {
        matches!(self.get(id), Some(Shape::Never))
    }

    /// A closure as the function value it is everywhere but its own register.
    pub fn widen(&mut self, id: TypeId) -> TypeId {
        match self.get(id) {
            Some(Shape::Closure(params, result)) => {
                let shape = Shape::Callable(params.clone(), *result);
                self.intern(shape)
            }
            _ => id,
        }
    }

    /// A value of `ty` may stand where `other` is expected: they are equal, `ty` is Never, or a closure
    /// is the function value of its own signature. Nothing else: no type is covariant in another.
    pub fn within(&self, ty: TypeId, other: TypeId) -> bool {
        ty == other
            || self.is_never(ty)
            || matches!((self.get(ty), self.get(other)),
                (Some(Shape::Closure(params, result)), Some(Shape::Callable(wide, wider)))
                    if params == wide && result == wider)
    }

    /// The type both paths' values have where they meet, if one does.
    pub fn join(&mut self, ty: TypeId, other: TypeId) -> Option<TypeId> {
        if self.within(ty, other) {
            Some(other)
        } else if self.within(other, ty) {
            Some(ty)
        } else {
            let wide = self.widen(ty);
            (wide != ty && wide == self.widen(other)).then_some(wide)
        }
    }

    /// Whether the template names a variable the binding leaves free.
    pub fn free(&self, template: TypeId, binding: &Binding) -> bool {
        let mut pending = vec![template];
        let mut seen = std::collections::HashSet::new();
        while let Some(ty) = pending.pop() {
            if self.params(ty) == 0 || !seen.insert(ty) {
                continue;
            }
            match self.shape(ty) {
                Shape::Param(index) if binding.get(*index).is_none() => return true,
                shape => pending.extend(shape.components()),
            }
        }
        false
    }

    /// The template with each variable replaced by its binding; `None` if one is free. Each entry of
    /// the template is visited once, so a table that shares its parts cannot make this costly.
    pub fn instantiate(&mut self, template: TypeId, binding: &Binding) -> Option<TypeId> {
        let mut done = HashMap::new();
        self.instantiate_in(template, binding, &mut done)
    }

    fn instantiate_in(
        &mut self,
        template: TypeId,
        binding: &Binding,
        done: &mut HashMap<TypeId, Option<TypeId>>,
    ) -> Option<TypeId> {
        if self.params(template) == 0 {
            return Some(template);
        }
        if let Some(&known) = done.get(&template) {
            return known;
        }
        let shape = self.shape(template).clone();
        let result = match shape {
            Shape::Param(index) => binding.get(index),
            shape => {
                let parts: Option<Vec<TypeId>> = shape
                    .components()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|part| self.instantiate_in(part, binding, done))
                    .collect();
                parts.map(|parts| self.intern(shape.rebuilt(&parts)))
            }
        };
        done.insert(template, result);
        result
    }

    /// A whole Never argument supplies a binding only after the other arguments have constrained it.
    pub(crate) fn bind_arguments(
        &mut self,
        pairs: impl Iterator<Item = (TypeId, TypeId)> + Clone,
        binding: &mut Binding,
    ) -> bool {
        for (bottom, pass) in [(false, pairs.clone()), (true, pairs)] {
            for (template, actual) in pass {
                if self.is_never(actual) == bottom && !self.bind(template, actual, binding) {
                    return false;
                }
            }
        }
        true
    }

    /// Whole values can widen. A variable inside a constructor must match exactly.
    pub fn bind(&mut self, template: TypeId, actual: TypeId, binding: &mut Binding) -> bool {
        let mut done = std::collections::HashSet::new();
        self.bind_in(template, actual, binding, &mut done, true)
    }

    fn bind_in(
        &mut self,
        template: TypeId,
        actual: TypeId,
        binding: &mut Binding,
        done: &mut std::collections::HashSet<(TypeId, TypeId)>,
        whole: bool,
    ) -> bool {
        if !done.insert((template, actual)) {
            return true;
        }
        let shape = self.shape(template).clone();
        if let Shape::Param(index) = shape {
            let actual = self.widen(actual);
            return binding.set(index, actual, self, whole);
        }
        if self.is_never(actual) {
            return true;
        }
        if self.params(template) == 0 {
            return template == self.widen(actual) || template == actual;
        }
        let actual = self.widen(actual);
        let held = self.shape(actual).clone();
        if !shape.same_constructor(&held) {
            return false;
        }
        let pairs: Vec<(TypeId, TypeId)> = shape.components().zip(held.components()).collect();
        pairs
            .into_iter()
            .all(|(template, actual)| self.bind_in(template, actual, binding, done, false))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Type {
    /// Nothing readable: never written, moved out, consumed or clobbered.
    Void,
    Owned(TypeId),
    /// A value the frame borrows and never releases or moves.
    Lent(TypeId),
}

impl Type {
    pub const fn id(self) -> Option<TypeId> {
        match self {
            Self::Void => None,
            Self::Owned(id) | Self::Lent(id) => Some(id),
        }
    }

    /// The same ownership, holding `id`.
    #[must_use]
    pub const fn with(self, id: TypeId) -> Self {
        match self {
            Self::Lent(_) => Self::Lent(id),
            Self::Void | Self::Owned(_) => Self::Owned(id),
        }
    }
}

/// The types where control arrives other than by falling through: of every register that is not
/// `Void`, or `None` where no path from the entry arrives.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Frame {
    pub pc: u32,
    pub registers: Option<Vec<(Reg, Type)>>,
}

/// What the verifier proves of a body's registers, which the engines read instead of trusting the image.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Typing {
    /// Per register, the one representation it holds wherever it is not `Void`, when it has one.
    pub reps: Vec<Option<Rep>>,
    /// Per register, whether it holds a value and every value it holds is a scalar.
    pub scalar: Vec<bool>,
    /// Per instruction, the type it writes to its result register.
    pub results: Vec<Option<Type>>,
    /// Per instruction, the representation of that type.
    pub result_reps: Vec<Option<Rep>>,
    /// Per instruction, fields already moved from the value written to its result register.
    pub result_holes: BTreeMap<usize, Vec<Vec<u32>>>,
}

impl Typing {
    pub fn kind(&self, reg: Reg) -> Option<ScalarType> {
        self.reps.get(reg as usize).copied().flatten()?.scalar()
    }

    pub fn kinds(&self) -> Vec<Option<ScalarType>> {
        self.reps
            .iter()
            .map(|rep| rep.and_then(Rep::scalar))
            .collect()
    }

    pub fn result(&self, pc: usize) -> Option<Rep> {
        self.result_reps.get(pc).copied().flatten()
    }

    pub fn result_kind(&self, pc: usize) -> Option<ScalarType> {
        self.result(pc)?.scalar()
    }
}
