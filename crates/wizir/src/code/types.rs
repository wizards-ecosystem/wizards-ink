//! What a register holds at an instruction: a type from the program's table, the representation the
//! engines distinguish it by, and whether its frame owns it ([ADR-0228], [ADR-0236] item 2).

use std::collections::{HashMap, HashSet};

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
    /// A value of some kind, which only an operand that reads no more than that may take.
    Any,
}

impl Rep {
    pub const fn of_number(kind: NumKind) -> Self {
        match kind {
            NumKind::Int(IntKind::I64) => Self::Int,
            NumKind::Int(kind) => Self::Fixed(kind),
            NumKind::Raw(kind) => Self::Raw(kind),
        }
    }

    /// A value of the struct `id`: the prelude's `Fault` and `Secret` are values of their own kind.
    pub fn of_struct(id: StructId) -> Self {
        if id == FAULT {
            Self::Fault
        } else if id == SECRET {
            Self::Secret
        } else {
            Self::Struct(id)
        }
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

    /// A struct, an enum or a non-empty tuple: a value held in a block.
    pub const fn is_block(self) -> bool {
        matches!(self, Self::Struct(_) | Self::Enum(_) | Self::Tuple(1..))
    }
}

/// An entry of the program's type table.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TypeId(pub u32);

/// What one entry of the type table is, its components named by their entries.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    /// A value of some type: what a type variable of an erased instance holds.
    Any,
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
    /// At least one element.
    Tuple(Vec<TypeId>),
    /// A declaration at its type arguments; its fields are the declaration's field types instantiated.
    Struct(StructId, Vec<TypeId>),
    Enum(EnumId, Vec<TypeId>),
    /// A closure value: its parameters and result.
    Closure(Vec<TypeId>, TypeId),
    /// A function value of any callable kind.
    Callable(Vec<TypeId>, TypeId),
    Task(TypeId),
    Chan(TypeId),
    /// A declaration's type parameter, only inside its field and payload types.
    Param(u32),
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
            Self::Tuple(parts) | Self::Struct(_, parts) | Self::Enum(_, parts) => {
                (None, parts, None)
            }
            Self::Closure(params, result) | Self::Callable(params, result) => {
                (None, params, Some(*result))
            }
            _ => (None, &[], None),
        };
        single.into_iter().chain(many.iter().copied()).chain(last)
    }

    /// The same shape with each component mapped.
    #[must_use]
    pub fn map(&self, mut each: impl FnMut(TypeId) -> TypeId) -> Self {
        let mut all = |parts: &[TypeId]| parts.iter().map(|&part| each(part)).collect::<Vec<_>>();
        match self {
            Self::List(element) => Self::List(all(&[*element])[0]),
            Self::Set(element) => Self::Set(all(&[*element])[0]),
            Self::Deque(element) => Self::Deque(all(&[*element])[0]),
            Self::Heap(element) => Self::Heap(all(&[*element])[0]),
            Self::Task(element) => Self::Task(all(&[*element])[0]),
            Self::Chan(element) => Self::Chan(all(&[*element])[0]),
            Self::Map(key, value) => {
                let pair = all(&[*key, *value]);
                Self::Map(pair[0], pair[1])
            }
            Self::Tuple(parts) => Self::Tuple(all(parts)),
            Self::Struct(id, args) => Self::Struct(*id, all(args)),
            Self::Enum(id, args) => Self::Enum(*id, all(args)),
            Self::Closure(params, result) => {
                let params = all(params);
                Self::Closure(params, all(&[*result])[0])
            }
            Self::Callable(params, result) => {
                let params = all(params);
                Self::Callable(params, all(&[*result])[0])
            }
            shape => shape.clone(),
        }
    }

    pub fn rep(&self) -> Rep {
        match self {
            Self::Any | Self::Param(_) => Rep::Any,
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

/// The program's type table: each shape once, so two types are equal exactly when their ids are.
#[derive(Clone, Default, Debug)]
pub struct Types {
    shapes: Vec<Shape>,
    index: HashMap<Shape, TypeId>,
    /// Per entry, one past the highest `Param` in it, or zero.
    params: Vec<u32>,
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
        self.params.push(params);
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

    /// Whether a declaration's type parameter occurs in it, so no register can hold it.
    pub fn is_open(&self, id: TypeId) -> bool {
        self.params
            .get(id.0 as usize)
            .is_none_or(|&params| params > 0)
    }

    /// One past the highest type parameter it names, or zero.
    pub fn params(&self, id: TypeId) -> u32 {
        self.params.get(id.0 as usize).copied().unwrap_or(u32::MAX)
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

    pub fn any(&mut self) -> TypeId {
        self.intern(Shape::Any)
    }

    /// `ty` holds no more than `other` says: they are equal, `other` is Any, a closure is a function
    /// value, or one shape whose components are each within the other's, as erasure leaves them.
    pub fn le(&self, ty: TypeId, other: TypeId) -> bool {
        ty == other
            || matches!(self.get(other), Some(Shape::Any))
            || (self.comparable(ty, other) && self.le_within(ty, other, &mut HashSet::new()))
    }

    /// Each pair of entries is compared once, so a table that shares its parts cannot make it costly.
    fn le_within(&self, ty: TypeId, other: TypeId, proven: &mut HashSet<(TypeId, TypeId)>) -> bool {
        if ty == other
            || matches!(self.get(other), Some(Shape::Any))
            || proven.contains(&(ty, other))
        {
            return true;
        }
        if !self.comparable(ty, other) {
            return false;
        }
        let (shape, wider) = (self.shape(ty), self.shape(other));
        let (narrow, wide): (Vec<_>, Vec<_>) =
            (shape.components().collect(), wider.components().collect());
        let within = narrow.len() == wide.len()
            && narrow
                .iter()
                .zip(&wide)
                .all(|(&a, &b)| self.le_within(a, b, proven));
        if within {
            proven.insert((ty, other));
        }
        within
    }

    /// Two different entries one can be within by their components: one constructor, with parts.
    fn comparable(&self, ty: TypeId, other: TypeId) -> bool {
        match (self.get(ty), self.get(other)) {
            (Some(Shape::Closure(..)), Some(Shape::Callable(..) | Shape::Closure(..)))
            | (Some(Shape::Callable(..)), Some(Shape::Callable(..))) => true,
            (Some(Shape::Struct(id, _)), Some(Shape::Struct(wide, _))) => id == wide,
            (Some(Shape::Enum(id, _)), Some(Shape::Enum(wide, _))) => id == wide,
            (Some(shape), Some(wider)) => {
                std::mem::discriminant(shape) == std::mem::discriminant(wider)
                    && shape.components().next().is_some()
            }
            _ => false,
        }
    }

    /// The least type both are within, as a frame meets them: the wider one, or Any.
    pub fn join(&mut self, ty: TypeId, other: TypeId) -> TypeId {
        if self.le(ty, other) {
            other
        } else if self.le(other, ty) {
            ty
        } else {
            self.any()
        }
    }

    /// The template `ty` with each `Param(i)` replaced by `args[i]`, or Any past them.
    pub fn instantiate(&mut self, ty: TypeId, args: &[TypeId]) -> TypeId {
        if !self.is_open(ty) {
            return ty;
        }
        let shape = self.shape(ty).clone();
        if let Shape::Param(index) = shape {
            return match args.get(index as usize) {
                Some(&arg) => arg,
                None => self.any(),
            };
        }
        let shape = shape.map(|part| self.instantiate(part, args));
        self.intern(shape)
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
    /// Per instruction, whether no path from the entry reaches it: what follows a frame that says so.
    pub unreachable: Vec<bool>,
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
