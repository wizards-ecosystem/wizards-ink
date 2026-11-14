use std::mem;

use crate::foreign::contract::MAX_ARGUMENTS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    I,
    F32,
    F64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Arg {
    I(u64),
    F32(f32),
    F64(f64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Returns {
    Void,
    I,
    F32,
    F64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Value {
    Void,
    I(u64),
    F32(f32),
    F64(f64),
}

#[derive(Debug)]
pub struct Outside;

impl Arg {
    pub fn class(self) -> Class {
        match self {
            Self::I(_) => Class::I,
            Self::F32(_) => Class::F32,
            Self::F64(_) => Class::F64,
        }
    }

    fn bits(self) -> u64 {
        match self {
            Self::I(value) => value,
            Self::F32(value) => u64::from(value.to_bits()),
            Self::F64(value) => value.to_bits(),
        }
    }
}

pub(super) trait Lane: Sized {
    fn from_bits(bits: u64) -> Self;
    fn arg(self) -> Arg;
}

impl Lane for u64 {
    fn from_bits(bits: u64) -> Self {
        bits
    }

    fn arg(self) -> Arg {
        Arg::I(self)
    }
}

impl Lane for f32 {
    fn from_bits(bits: u64) -> Self {
        Self::from_bits(bits as u32)
    }

    fn arg(self) -> Arg {
        Arg::F32(self)
    }
}

impl Lane for f64 {
    fn from_bits(bits: u64) -> Self {
        Self::from_bits(bits)
    }

    fn arg(self) -> Arg {
        Arg::F64(self)
    }
}

pub(super) trait Ret: Sized {
    fn wrap(self) -> Value;
    fn from_value(value: Value) -> Self;
}

impl Ret for () {
    fn wrap(self) -> Value {
        Value::Void
    }

    fn from_value(_: Value) -> Self {}
}

impl Ret for u64 {
    fn wrap(self) -> Value {
        Value::I(self)
    }

    fn from_value(value: Value) -> Self {
        match value {
            Value::I(value) => value,
            _ => 0,
        }
    }
}

impl Ret for f32 {
    fn wrap(self) -> Value {
        Value::F32(self)
    }

    fn from_value(value: Value) -> Self {
        match value {
            Value::F32(value) => value,
            _ => 0.0,
        }
    }
}

impl Ret for f64 {
    fn wrap(self) -> Value {
        Value::F64(self)
    }

    fn from_value(value: Value) -> Self {
        match value {
            Value::F64(value) => value,
            _ => 0.0,
        }
    }
}

// `$at(k)` names the class at slot k; `[f f]` is the float budget; `$leaf!($r, [{type slot name}...])` expands once per shape.
macro_rules! walk {
    ($leaf:ident, $out:expr, $r:ty, $at:ident, [], $budget:tt, $shape:tt) => {
        $leaf!($r, $shape)
    };
    (
        $leaf:ident, $out:expr, $r:ty, $at:ident,
        [($k:tt $p:ident) $($rest:tt)*], [$($budget:tt)*], [$($shape:tt)*]
    ) => {
        match $at($k) {
            None => $leaf!($r, [$($shape)*]),
            Some(Class::I) => $crate::foreign::native::shapes::walk!(
                $leaf, $out, $r, $at, [$($rest)*], [$($budget)*], [$($shape)* {u64 $k $p}]
            ),
            Some(Class::F32) => $crate::foreign::native::shapes::walk!(
                @float $leaf, $out, $r, $at, [$($rest)*], [$($budget)*], [$($shape)*], f32 $k $p
            ),
            Some(Class::F64) => $crate::foreign::native::shapes::walk!(
                @float $leaf, $out, $r, $at, [$($rest)*], [$($budget)*], [$($shape)*], f64 $k $p
            ),
        }
    };
    (@float $leaf:ident, $out:expr, $r:ty, $at:ident, $rest:tt, [], $shape:tt, $t:ident $k:tt $p:ident) => {
        $out
    };
    (
        @float $leaf:ident, $out:expr, $r:ty, $at:ident, $rest:tt, [$spent:tt $($budget:tt)*],
        [$($shape:tt)*], $t:ident $k:tt $p:ident
    ) => {
        $crate::foreign::native::shapes::walk!(
            $leaf, $out, $r, $at, $rest, [$($budget)*], [$($shape)* {$t $k $p}]
        )
    };
}

macro_rules! table {
    ($leaf:ident, $out:expr, $returns:expr, $at:ident, $slots:tt) => {
        match $returns {
            Returns::Void => $crate::foreign::native::shapes::walk!($leaf, $out, (), $at, $slots, [f f], []),
            Returns::I => $crate::foreign::native::shapes::walk!($leaf, $out, u64, $at, $slots, [f f], []),
            Returns::F32 => $crate::foreign::native::shapes::walk!($leaf, $out, f32, $at, $slots, [f f], []),
            Returns::F64 => $crate::foreign::native::shapes::walk!($leaf, $out, f64, $at, $slots, [f f], []),
        }
    };
}

pub(super) use {table, walk};

/// # Safety
/// `code` is a function pointer whose C signature is exactly `args`' classes and `returns`.
pub unsafe fn call(code: *const (), args: &[Arg], returns: Returns) -> Result<Value, Outside> {
    if args.len() > MAX_ARGUMENTS {
        return Err(Outside);
    }
    let mut bits = [0; MAX_ARGUMENTS];
    for (slot, arg) in bits.iter_mut().zip(args) {
        *slot = arg.bits();
    }
    let at = |position: usize| args.get(position).map(|arg| arg.class());
    macro_rules! invoke {
        ($r:ty, [$({$t:ident $k:tt $p:ident})*]) => {{
            // SAFETY: the caller guarantees `code` has this exact shape.
            let function = unsafe { mem::transmute::<*const (), extern "C" fn($($t),*) -> $r>(code) };
            Ok(Ret::wrap(function($(<$t as Lane>::from_bits(bits[$k])),*)))
        }};
    }
    table!(invoke, Err(Outside), returns, at, [(0 p0) (1 p1) (2 p2) (3 p3) (4 p4) (5 p5) (6 p6) (7 p7)])
}
