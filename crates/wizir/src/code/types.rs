//! What a register holds at an instruction: a representation the engines distinguish, and whether
//! its frame owns it ([ADR-0228]).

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
    Lease,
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

    pub fn le(self, other: Self) -> bool {
        self == other || other == Self::Any || (self == Self::Closure && other == Self::Callable)
    }

    #[must_use]
    pub fn join(self, other: Self) -> Self {
        if self.le(other) {
            other
        } else if other.le(self) {
            self
        } else if self.le(Self::Callable) && other.le(Self::Callable) {
            Self::Callable
        } else {
            Self::Any
        }
    }
}

impl From<ScalarType> for Rep {
    fn from(scalar: ScalarType) -> Self {
        match scalar {
            ScalarType::Int => Self::Int,
            ScalarType::Float => Self::Float,
            ScalarType::Fixed(kind) => Self::Fixed(kind),
            ScalarType::Raw(kind) => Self::Raw(kind),
            ScalarType::Bool => Self::Bool,
            ScalarType::Unit => Self::Unit,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Type {
    /// Nothing readable: never written, moved out, consumed or clobbered.
    Void,
    Owned(Rep),
    /// A value the frame borrows and never releases or moves.
    Lent(Rep),
}

impl Type {
    pub const fn rep(self) -> Option<Rep> {
        match self {
            Self::Void => None,
            Self::Owned(rep) | Self::Lent(rep) => Some(rep),
        }
    }

    pub fn le(self, other: Self) -> bool {
        match (self, other) {
            (_, Self::Void) => true,
            (Self::Owned(rep), Self::Owned(other)) | (Self::Lent(rep), Self::Lent(other)) => {
                rep.le(other)
            }
            _ => false,
        }
    }

    #[must_use]
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Owned(rep), Self::Owned(other)) => Self::Owned(rep.join(other)),
            (Self::Lent(rep), Self::Lent(other)) => Self::Lent(rep.join(other)),
            _ => Self::Void,
        }
    }

    /// The same ownership, holding `rep`.
    #[must_use]
    pub const fn with(self, rep: Rep) -> Self {
        match self {
            Self::Lent(_) => Self::Lent(rep),
            Self::Void | Self::Owned(_) => Self::Owned(rep),
        }
    }
}

/// The type of every register that is not `Void` where control arrives other than by falling through.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Frame {
    pub pc: u32,
    pub registers: Vec<(Reg, Type)>,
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
        self.results.get(pc).copied().flatten()?.rep()
    }

    pub fn result_kind(&self, pc: usize) -> Option<ScalarType> {
        self.result(pc)?.scalar()
    }
}
