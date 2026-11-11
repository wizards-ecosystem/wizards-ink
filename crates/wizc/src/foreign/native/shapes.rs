use std::mem;

pub const MAX_ARGUMENTS: usize = 8;
pub const MAX_FLOATS: usize = 2;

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
    const CLASS: Returns;
    fn wrap(self) -> Value;
    fn from_value(value: Value) -> Self;
}

impl Ret for () {
    const CLASS: Returns = Returns::Void;

    fn wrap(self) -> Value {
        Value::Void
    }

    fn from_value(_: Value) -> Self {}
}

impl Ret for u64 {
    const CLASS: Returns = Returns::I;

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
    const CLASS: Returns = Returns::F32;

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
    const CLASS: Returns = Returns::F64;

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

pub fn in_table(args: &[Class]) -> bool {
    args.len() <= MAX_ARGUMENTS
        && args.iter().filter(|class| **class != Class::I).count() <= MAX_FLOATS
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn weigh(values: &[f64]) -> f64 {
        values
            .iter()
            .enumerate()
            .map(|(at, value)| value * (at + 1) as f64 * 10.0)
            .sum()
    }

    macro_rules! weighed {
        ($($p:ident: $t:ident = $v:expr),*) => {{
            extern "C" fn callee($($p: $t),*) -> f64 {
                weigh(&[$($p as f64),*])
            }
            let args = [$(<$t as Lane>::arg($v as $t)),*];
            // SAFETY: `callee` has exactly the declared parameter classes and returns f64.
            let value = unsafe { call(callee as *const (), &args, Returns::F64) };
            assert_eq!(value.unwrap(), Value::F64(weigh(&[$($v as f64),*])));
        }};
    }

    #[test]
    fn every_arity_delivers_each_argument_in_position() {
        weighed!();
        weighed!(a: u64 = 7);
        weighed!(a: f32 = 3, b: u64 = 5);
        weighed!(a: u64 = 2, b: f64 = 4, c: u64 = 6);
        weighed!(a: f32 = 1, b: u64 = 2, c: f64 = 3, d: u64 = 4);
        weighed!(a: u64 = 1, b: u64 = 2, c: f32 = 3, d: u64 = 4, e: u64 = 5);
        weighed!(a: f64 = 1, b: u64 = 2, c: u64 = 3, d: u64 = 4, e: u64 = 5, f: f32 = 6);
        weighed!(a: u64 = 1, b: u64 = 2, c: f32 = 3, d: u64 = 4, e: u64 = 5, f: f64 = 6, g: u64 = 7);
        weighed!(a: u64 = 1, b: u64 = 2, c: u64 = 3, d: u64 = 4, e: u64 = 5, f: u64 = 6, g: u64 = 7, h: u64 = 8);
        weighed!(a: f64 = 1, b: u64 = 2, c: u64 = 3, d: u64 = 4, e: u64 = 5, f: u64 = 6, g: u64 = 7, h: f32 = 8);
        weighed!(a: f32 = 1, b: u64 = 2, c: u64 = 3, d: u64 = 4, e: u64 = 5, f: u64 = 6, g: u64 = 7, h: f64 = 8);
        weighed!(a: u64 = 1, b: u64 = 2, c: u64 = 3, d: u64 = 4, e: u64 = 5, f: u64 = 6, g: f64 = 7, h: f64 = 8);
        weighed!(a: f32 = 1, b: f32 = 2);
        weighed!(a: f64 = 1, b: f64 = 2);
    }

    #[test]
    fn integer_returns_come_back_as_the_full_register() {
        extern "C" fn mix(a: u64, b: u64) -> u64 {
            a ^ b
        }
        let args = [Arg::I(u64::MAX - 1), Arg::I(1 << 63)];
        // SAFETY: `mix` is (u64, u64) -> u64.
        let value = unsafe { call(mix as *const (), &args, Returns::I) };
        assert_eq!(value.unwrap(), Value::I((u64::MAX - 1) ^ (1 << 63)));
    }

    #[test]
    fn float_and_void_returns() {
        static SEEN: AtomicU64 = AtomicU64::new(0);
        extern "C" fn half(a: f32, n: u64) -> f32 {
            a / n as f32
        }
        extern "C" fn record(a: u64, b: f64) {
            SEEN.store(a + b as u64, Ordering::Relaxed);
        }
        // SAFETY: `half` is (f32, u64) -> f32.
        let value = unsafe { call(half as *const (), &[Arg::F32(9.0), Arg::I(2)], Returns::F32) };
        assert_eq!(value.unwrap(), Value::F32(4.5));
        // SAFETY: `record` is (u64, f64) -> ().
        let value = unsafe {
            call(
                record as *const (),
                &[Arg::I(40), Arg::F64(2.0)],
                Returns::Void,
            )
        };
        assert_eq!(value.unwrap(), Value::Void);
        assert_eq!(SEEN.load(Ordering::Relaxed), 42);
    }

    #[test]
    fn shapes_beyond_the_table_are_refused() {
        let nine = [Arg::I(0); 9];
        let floats = [Arg::F64(0.0), Arg::I(0), Arg::F32(0.0), Arg::F64(0.0)];
        // SAFETY: refused shapes never reach the pointer.
        assert!(unsafe { call(std::ptr::null(), &nine, Returns::I) }.is_err());
        // SAFETY: refused shapes never reach the pointer.
        assert!(unsafe { call(std::ptr::null(), &floats, Returns::I) }.is_err());
    }

    #[test]
    fn the_table_holds_417_argument_shapes() {
        let mut level = vec![Vec::new()];
        let mut shapes = 0;
        for _ in 0..=MAX_ARGUMENTS {
            shapes += level.len();
            level = level
                .iter()
                .flat_map(|shape: &Vec<Class>| {
                    [Class::I, Class::F32, Class::F64]
                        .map(|class| [shape.as_slice(), &[class]].concat())
                })
                .filter(|shape| in_table(shape))
                .collect();
        }
        assert_eq!(shapes, 417);
    }
}
