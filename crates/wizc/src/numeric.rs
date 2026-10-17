//! The fixed-width integer and raw IEEE domains
//! ([ADR-0134](../../../docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md),
//! [ADR-0157](../../../docs/decisions/0157-numeric-domains-preserve-their-values.md)).
//!
//! Every backend computes these domains through this module, so a value, a
//! trap, and a bit pattern mean one thing everywhere.

use std::cmp::Ordering;
use std::fmt;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    U128,
}

impl IntKind {
    pub const ALL: [IntKind; 10] = [
        IntKind::I8,
        IntKind::I16,
        IntKind::I32,
        IntKind::I64,
        IntKind::I128,
        IntKind::U8,
        IntKind::U16,
        IntKind::U32,
        IntKind::U64,
        IntKind::U128,
    ];

    /// The canonical type name; `Int64` is spelled `Int` and `Uint8` keeps its
    /// own name, with `Byte` as its alias.
    pub fn name(self) -> &'static str {
        match self {
            IntKind::I8 => "Int8",
            IntKind::I16 => "Int16",
            IntKind::I32 => "Int32",
            IntKind::I64 => "Int",
            IntKind::I128 => "Int128",
            IntKind::U8 => "Uint8",
            IntKind::U16 => "Uint16",
            IntKind::U32 => "Uint32",
            IntKind::U64 => "Uint64",
            IntKind::U128 => "Uint128",
        }
    }

    /// The type a name denotes, aliases included.
    pub fn named(name: &str) -> Option<IntKind> {
        Some(match name {
            "Int8" => IntKind::I8,
            "Int16" => IntKind::I16,
            "Int32" => IntKind::I32,
            "Int" | "Int64" => IntKind::I64,
            "Int128" => IntKind::I128,
            "Uint8" | "Byte" => IntKind::U8,
            "Uint16" => IntKind::U16,
            "Uint32" => IntKind::U32,
            "Uint64" => IntKind::U64,
            "Uint128" => IntKind::U128,
            _ => return None,
        })
    }

    pub fn bits(self) -> u32 {
        match self {
            IntKind::I8 | IntKind::U8 => 8,
            IntKind::I16 | IntKind::U16 => 16,
            IntKind::I32 | IntKind::U32 => 32,
            IntKind::I64 | IntKind::U64 => 64,
            IntKind::I128 | IntKind::U128 => 128,
        }
    }

    pub fn signed(self) -> bool {
        matches!(
            self,
            IntKind::I8 | IntKind::I16 | IntKind::I32 | IntKind::I64 | IntKind::I128
        )
    }

    fn mask(self) -> u128 {
        u128::MAX >> (128 - self.bits())
    }

    pub fn min(self) -> FixedInt {
        if self.signed() {
            FixedInt::wrap(self, 1u128 << (self.bits() - 1))
        } else {
            FixedInt::wrap(self, 0)
        }
    }

    pub fn max(self) -> FixedInt {
        if self.signed() {
            FixedInt::wrap(self, self.mask() >> 1)
        } else {
            FixedInt::wrap(self, self.mask())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum FloatKind {
    F32,
    F64,
}

impl FloatKind {
    pub fn name(self) -> &'static str {
        match self {
            FloatKind::F32 => "Float32",
            FloatKind::F64 => "Float64",
        }
    }

    pub fn named(name: &str) -> Option<FloatKind> {
        match name {
            "Float32" => Some(FloatKind::F32),
            "Float64" => Some(FloatKind::F64),
            _ => None,
        }
    }

    /// The unsigned integer domain that carries its bits.
    pub fn bits_kind(self) -> IntKind {
        match self {
            FloatKind::F32 => IntKind::U32,
            FloatKind::F64 => IntKind::U64,
        }
    }

    /// The signed integer domain whose order is the IEEE total order.
    pub fn key_kind(self) -> IntKind {
        match self {
            FloatKind::F32 => IntKind::I32,
            FloatKind::F64 => IntKind::I64,
        }
    }

    /// The positive quiet NaN an arithmetic NaN becomes.
    pub fn canonical_nan(self) -> u64 {
        match self {
            FloatKind::F32 => 0x7fc0_0000,
            FloatKind::F64 => 0x7ff8_0000_0000_0000,
        }
    }
}

/// A domain an instruction computes in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum NumKind {
    Int(IntKind),
    Raw(FloatKind),
}

/// The operations the arithmetic and bit operators denote.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum NumOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Neg,
    BitNot,
}

impl NumOp {
    pub fn spelling(self) -> &'static str {
        match self {
            NumOp::Add => "+",
            NumOp::Sub => "-",
            NumOp::Mul => "*",
            NumOp::Div => "/",
            NumOp::Rem => "%",
            NumOp::BitAnd => "&",
            NumOp::BitOr => "|",
            NumOp::BitXor => "^",
            NumOp::Shl => "<<",
            NumOp::Shr => ">>",
            NumOp::Neg => "-",
            NumOp::BitNot => "~",
        }
    }
}

/// The domain a conversion produces.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Target {
    Int(IntKind),
    /// Finite `Float`.
    Float,
    Raw(FloatKind),
}

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Target::Int(kind) => kind.name(),
            Target::Float => "Float",
            Target::Raw(kind) => kind.name(),
        }
    }

    /// The `checked_` partner of the trapping conversion `T(x)`.
    pub fn checked_name(self) -> &'static str {
        match self {
            Target::Int(IntKind::I8) => "checked_int8",
            Target::Int(IntKind::I16) => "checked_int16",
            Target::Int(IntKind::I32) => "checked_int32",
            Target::Int(IntKind::I64) => "checked_int",
            Target::Int(IntKind::I128) => "checked_int128",
            Target::Int(IntKind::U8) => "checked_uint8",
            Target::Int(IntKind::U16) => "checked_uint16",
            Target::Int(IntKind::U32) => "checked_uint32",
            Target::Int(IntKind::U64) => "checked_uint64",
            Target::Int(IntKind::U128) => "checked_uint128",
            Target::Float => "checked_float",
            Target::Raw(_) => unreachable!("a conversion into a raw float always answers"),
        }
    }
}

/// How an integer operation answers when the exact result is outside its
/// domain: no answer, the result modulo the width, or the nearer bound.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    Checked,
    Wrapping,
    Saturating,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum IntOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    Abs,
    Shl,
    Shr,
}

impl IntOp {
    /// The function name in a family, such as `wrapping_add`.
    pub fn name(self, family: Family) -> &'static str {
        match (family, self) {
            (Family::Checked, IntOp::Add) => "checked_add",
            (Family::Checked, IntOp::Sub) => "checked_sub",
            (Family::Checked, IntOp::Mul) => "checked_mul",
            (Family::Checked, IntOp::Div) => "checked_div",
            (Family::Checked, IntOp::Rem) => "checked_rem",
            (Family::Checked, IntOp::Neg) => "checked_neg",
            (Family::Checked, IntOp::Abs) => "checked_abs",
            (Family::Checked, IntOp::Shl) => "checked_shl",
            (Family::Checked, IntOp::Shr) => "checked_shr",
            (Family::Wrapping, IntOp::Add) => "wrapping_add",
            (Family::Wrapping, IntOp::Sub) => "wrapping_sub",
            (Family::Wrapping, IntOp::Mul) => "wrapping_mul",
            (Family::Wrapping, IntOp::Div) => "wrapping_div",
            (Family::Wrapping, IntOp::Neg) => "wrapping_neg",
            (Family::Wrapping, IntOp::Abs) => "wrapping_abs",
            (Family::Saturating, IntOp::Add) => "saturating_add",
            (Family::Saturating, IntOp::Sub) => "saturating_sub",
            (Family::Saturating, IntOp::Mul) => "saturating_mul",
            (Family::Saturating, IntOp::Div) => "saturating_div",
            (Family::Saturating, IntOp::Neg) => "saturating_neg",
            (Family::Saturating, IntOp::Abs) => "saturating_abs",
            (Family::Wrapping | Family::Saturating, IntOp::Rem | IntOp::Shl | IntOp::Shr) => {
                unreachable!("a remainder or shift cannot overflow its domain")
            }
        }
    }

    /// Whether the operation exists in the family at that domain: wrapping
    /// and saturating forms exist only where the operation can overflow.
    pub fn exists(self, family: Family, kind: IntKind) -> bool {
        match self {
            IntOp::Add | IntOp::Sub | IntOp::Mul => true,
            IntOp::Rem | IntOp::Shl | IntOp::Shr => family == Family::Checked,
            IntOp::Div => family == Family::Checked || kind.signed(),
            IntOp::Neg | IntOp::Abs => kind.signed(),
        }
    }

    pub fn unary(self) -> bool {
        matches!(self, IntOp::Neg | IntOp::Abs)
    }

    /// The operation's answer, or `Ok(None)` when it has none; `Err` names a
    /// failure every family shares, such as a zero divisor.
    pub fn apply(
        self,
        family: Family,
        left: FixedInt,
        right: Option<FixedInt>,
        count: Option<i64>,
    ) -> Result<Option<FixedInt>, IntFault> {
        let right = || right.expect("a binary operation's right operand");
        Ok(match (family, self) {
            (Family::Checked, IntOp::Add) => left.checked_add(right()),
            (Family::Checked, IntOp::Sub) => left.checked_sub(right()),
            (Family::Checked, IntOp::Mul) => left.checked_mul(right()),
            (Family::Checked, IntOp::Div) => left.divide(right()).ok(),
            (Family::Checked, IntOp::Rem) => left.remainder(right()).ok(),
            (Family::Checked, IntOp::Neg) => left.checked_neg(),
            (Family::Checked, IntOp::Abs) => left.checked_abs(),
            (Family::Checked, IntOp::Shl) => left.shift_left(count.expect("a shift count")),
            (Family::Checked, IntOp::Shr) => left.shift_right(count.expect("a shift count")),
            (Family::Wrapping, IntOp::Add) => Some(left.wrapping_add(right())),
            (Family::Wrapping, IntOp::Sub) => Some(left.wrapping_sub(right())),
            (Family::Wrapping, IntOp::Mul) => Some(left.wrapping_mul(right())),
            (Family::Wrapping, IntOp::Div) => Some(left.wrapping_div(right())?),
            (Family::Wrapping, IntOp::Neg) => Some(left.wrapping_neg()),
            (Family::Wrapping, IntOp::Abs) => Some(left.wrapping_abs()),
            (Family::Saturating, IntOp::Add) => Some(left.saturating_add(right())),
            (Family::Saturating, IntOp::Sub) => Some(left.saturating_sub(right())),
            (Family::Saturating, IntOp::Mul) => Some(left.saturating_mul(right())),
            (Family::Saturating, IntOp::Div) => Some(left.saturating_div(right())?),
            (Family::Saturating, IntOp::Neg) => Some(left.saturating_neg()),
            (Family::Saturating, IntOp::Abs) => Some(left.saturating_abs()),
            (Family::Wrapping | Family::Saturating, IntOp::Rem | IntOp::Shl | IntOp::Shr) => {
                unreachable!("a remainder or shift cannot overflow its domain")
            }
        })
    }
}

/// An integer literal's exact value, before context selects its domain.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Exact {
    negative: bool,
    magnitude: u128,
}

impl Exact {
    pub fn new(negative: bool, magnitude: u128) -> Exact {
        Exact {
            negative: negative && magnitude != 0,
            magnitude,
        }
    }

    pub fn from_i64(value: i64) -> Exact {
        Exact::new(value < 0, u128::from(value.unsigned_abs()))
    }

    /// Reads decimal digits, or hexadecimal after `0x` and binary after
    /// `0b`, with `_` separators.
    pub fn parse(text: &str) -> Result<Exact, LiteralFault> {
        let (radix, digits) = match text.get(..2) {
            Some("0x") => (16, &text[2..]),
            Some("0b") => (2, &text[2..]),
            _ => (10, text),
        };
        let mut magnitude: Option<u128> = Some(0);
        let mut any = false;
        for c in digits.chars() {
            if c == '_' {
                continue;
            }
            let digit = c.to_digit(radix).ok_or(LiteralFault::Malformed)?;
            magnitude = magnitude
                .and_then(|value| value.checked_mul(u128::from(radix)))
                .and_then(|value| value.checked_add(u128::from(digit)));
            any = true;
        }
        if !any {
            return Err(LiteralFault::Malformed);
        }
        magnitude
            .map(|magnitude| Exact::new(false, magnitude))
            .ok_or(LiteralFault::TooLarge)
    }

    pub fn succ(self) -> Option<Exact> {
        if self.negative {
            Some(Exact::new(true, self.magnitude - 1))
        } else {
            self.magnitude
                .checked_add(1)
                .map(|magnitude| Exact::new(false, magnitude))
        }
    }

    pub fn pred(self) -> Option<Exact> {
        if self.negative {
            self.magnitude
                .checked_add(1)
                .map(|magnitude| Exact::new(true, magnitude))
        } else if self.magnitude == 0 {
            Some(Exact::new(true, 1))
        } else {
            Some(Exact::new(false, self.magnitude - 1))
        }
    }

    pub fn negated(self) -> Exact {
        Exact::new(!self.negative, self.magnitude)
    }

    pub fn is_negative(self) -> bool {
        self.negative
    }

    pub fn magnitude(self) -> u128 {
        self.magnitude
    }

    pub fn as_i64(self) -> Option<i64> {
        FixedInt::from_exact(IntKind::I64, self).map(FixedInt::as_i64)
    }

    pub fn fits(self, kind: IntKind) -> bool {
        FixedInt::from_exact(kind, self).is_some()
    }
}

impl Ord for Exact {
    fn cmp(&self, other: &Exact) -> Ordering {
        match (self.negative, other.negative) {
            (false, false) => self.magnitude.cmp(&other.magnitude),
            (true, true) => other.magnitude.cmp(&self.magnitude),
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
        }
    }
}

impl PartialOrd for Exact {
    fn partial_cmp(&self, other: &Exact) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Exact {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            out.write_str("-")?;
        }
        write!(out, "{}", self.magnitude)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LiteralFault {
    /// The lexer has already reported it.
    Malformed,
    /// No domain holds the magnitude.
    TooLarge,
}

/// Why an integer operation has no answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IntFault {
    Overflow,
    DivideByZero,
}

/// A value of one fixed-width integer domain.
///
/// The bits above the width are always zero, so equal values have equal
/// fields. Two `u64` halves keep the alignment of a machine word.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FixedInt {
    kind: IntKind,
    low: u64,
    high: u64,
}

impl FixedInt {
    /// The value whose two's-complement pattern is the low bits of `raw`.
    pub fn wrap(kind: IntKind, raw: u128) -> FixedInt {
        let raw = raw & kind.mask();
        FixedInt {
            kind,
            low: raw as u64,
            high: (raw >> 64) as u64,
        }
    }

    pub fn from_i64(value: i64) -> FixedInt {
        FixedInt::wrap(IntKind::I64, value as u128)
    }

    pub fn from_exact(kind: IntKind, value: Exact) -> Option<FixedInt> {
        if kind.signed() {
            let limit = 1u128 << (kind.bits() - 1);
            if value.negative {
                (value.magnitude <= limit)
                    .then(|| FixedInt::wrap(kind, value.magnitude.wrapping_neg()))
            } else {
                (value.magnitude < limit).then(|| FixedInt::wrap(kind, value.magnitude))
            }
        } else {
            (!value.negative && value.magnitude <= kind.mask())
                .then(|| FixedInt::wrap(kind, value.magnitude))
        }
    }

    fn from_signed(kind: IntKind, value: i128) -> Option<FixedInt> {
        FixedInt::from_exact(kind, Exact::new(value < 0, value.unsigned_abs()))
    }

    fn from_unsigned(kind: IntKind, value: u128) -> Option<FixedInt> {
        FixedInt::from_exact(kind, Exact::new(false, value))
    }

    pub fn kind(self) -> IntKind {
        self.kind
    }

    /// The two's-complement pattern, zero above the width.
    pub fn bits(self) -> u128 {
        u128::from(self.low) | (u128::from(self.high) << 64)
    }

    /// The set bits of the value's pattern in its own width.
    pub fn count_ones(self) -> u32 {
        self.bits().count_ones()
    }

    fn signed_value(self) -> i128 {
        let shift = 128 - self.kind.bits();
        ((self.bits() << shift) as i128) >> shift
    }

    pub fn exact(self) -> Exact {
        if self.kind.signed() {
            let value = self.signed_value();
            Exact::new(value < 0, value.unsigned_abs())
        } else {
            Exact::new(false, self.bits())
        }
    }

    /// The value as one machine word, sign-extended on a signed domain and
    /// zero-extended on an unsigned one; only domains of at most 64 bits fit.
    pub fn word(self) -> i64 {
        debug_assert!(self.kind.bits() <= 64);
        if self.kind.signed() {
            self.signed_value() as i64
        } else {
            self.low as i64
        }
    }

    pub fn from_word(kind: IntKind, word: i64) -> FixedInt {
        FixedInt::wrap(kind, word as u128)
    }

    /// The value of an `Int`; panics on any other domain.
    pub fn as_i64(self) -> i64 {
        assert_eq!(self.kind, IntKind::I64, "an Int value");
        self.low as i64
    }

    pub fn is_negative(self) -> bool {
        self.exact().negative
    }

    fn signed_pair(self, other: FixedInt) -> (i128, i128) {
        debug_assert_eq!(self.kind, other.kind);
        (self.signed_value(), other.signed_value())
    }

    fn unsigned_pair(self, other: FixedInt) -> (u128, u128) {
        debug_assert_eq!(self.kind, other.kind);
        (self.bits(), other.bits())
    }

    fn exact_binary(
        self,
        other: FixedInt,
        signed: fn(i128, i128) -> Option<i128>,
        unsigned: fn(u128, u128) -> Option<u128>,
    ) -> Option<FixedInt> {
        let kind = self.kind;
        if kind.signed() {
            let (a, b) = self.signed_pair(other);
            signed(a, b).and_then(|value| FixedInt::from_signed(kind, value))
        } else {
            let (a, b) = self.unsigned_pair(other);
            unsigned(a, b).and_then(|value| FixedInt::from_unsigned(kind, value))
        }
    }

    pub fn checked_add(self, other: FixedInt) -> Option<FixedInt> {
        self.exact_binary(other, i128::checked_add, u128::checked_add)
    }

    pub fn checked_sub(self, other: FixedInt) -> Option<FixedInt> {
        self.exact_binary(other, i128::checked_sub, u128::checked_sub)
    }

    pub fn checked_mul(self, other: FixedInt) -> Option<FixedInt> {
        self.exact_binary(other, i128::checked_mul, u128::checked_mul)
    }

    pub fn divide(self, other: FixedInt) -> Result<FixedInt, IntFault> {
        if other.bits() == 0 {
            return Err(IntFault::DivideByZero);
        }
        self.exact_binary(other, i128::checked_div, u128::checked_div)
            .ok_or(IntFault::Overflow)
    }

    /// `MIN % -1` is 0, which every domain holds, so only a zero divisor fails.
    pub fn remainder(self, other: FixedInt) -> Result<FixedInt, IntFault> {
        if other.bits() == 0 {
            return Err(IntFault::DivideByZero);
        }
        Ok(if self.kind.signed() {
            let (a, b) = self.signed_pair(other);
            FixedInt::wrap(self.kind, a.wrapping_rem(b) as u128)
        } else {
            let (a, b) = self.unsigned_pair(other);
            FixedInt::wrap(self.kind, a % b)
        })
    }

    pub fn checked_neg(self) -> Option<FixedInt> {
        FixedInt::from_exact(self.kind, self.exact().negated())
    }

    pub fn checked_abs(self) -> Option<FixedInt> {
        FixedInt::from_exact(self.kind, Exact::new(false, self.exact().magnitude))
    }

    pub fn wrapping_add(self, other: FixedInt) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits().wrapping_add(other.bits()))
    }

    pub fn wrapping_sub(self, other: FixedInt) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits().wrapping_sub(other.bits()))
    }

    pub fn wrapping_mul(self, other: FixedInt) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits().wrapping_mul(other.bits()))
    }

    pub fn wrapping_neg(self) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits().wrapping_neg())
    }

    pub fn wrapping_abs(self) -> FixedInt {
        if self.is_negative() {
            self.wrapping_neg()
        } else {
            self
        }
    }

    pub fn wrapping_div(self, other: FixedInt) -> Result<FixedInt, IntFault> {
        match self.divide(other) {
            Err(IntFault::Overflow) => Ok(self.kind.min()),
            answer => answer,
        }
    }

    fn saturated(self, high: bool) -> FixedInt {
        if high {
            self.kind.max()
        } else {
            self.kind.min()
        }
    }

    pub fn saturating_add(self, other: FixedInt) -> FixedInt {
        self.checked_add(other)
            .unwrap_or_else(|| self.saturated(!other.is_negative()))
    }

    pub fn saturating_sub(self, other: FixedInt) -> FixedInt {
        self.checked_sub(other)
            .unwrap_or_else(|| self.saturated(other.is_negative()))
    }

    pub fn saturating_mul(self, other: FixedInt) -> FixedInt {
        self.checked_mul(other)
            .unwrap_or_else(|| self.saturated(self.is_negative() == other.is_negative()))
    }

    pub fn saturating_neg(self) -> FixedInt {
        self.checked_neg().unwrap_or_else(|| self.kind.max())
    }

    pub fn saturating_abs(self) -> FixedInt {
        self.checked_abs().unwrap_or_else(|| self.kind.max())
    }

    pub fn saturating_div(self, other: FixedInt) -> Result<FixedInt, IntFault> {
        match self.divide(other) {
            Err(IntFault::Overflow) => Ok(self.kind.max()),
            answer => answer,
        }
    }

    fn shift_count(self, count: i64) -> Option<u32> {
        u32::try_from(count)
            .ok()
            .filter(|count| *count < self.kind.bits())
    }

    /// Bits shifted past the width are discarded; a count outside the width
    /// has no answer ([ADR-0073]).
    pub fn shift_left(self, count: i64) -> Option<FixedInt> {
        let count = self.shift_count(count)?;
        Some(FixedInt::wrap(self.kind, self.bits() << count))
    }

    /// Arithmetic on a signed domain, logical on an unsigned one.
    pub fn shift_right(self, count: i64) -> Option<FixedInt> {
        let count = self.shift_count(count)?;
        Some(if self.kind.signed() {
            FixedInt::wrap(self.kind, (self.signed_value() >> count) as u128)
        } else {
            FixedInt::wrap(self.kind, self.bits() >> count)
        })
    }

    pub fn bit_and(self, other: FixedInt) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits() & other.bits())
    }

    pub fn bit_or(self, other: FixedInt) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits() | other.bits())
    }

    pub fn bit_xor(self, other: FixedInt) -> FixedInt {
        FixedInt::wrap(self.kind, self.bits() ^ other.bits())
    }

    pub fn bit_not(self) -> FixedInt {
        FixedInt::wrap(self.kind, !self.bits())
    }

    pub fn convert(self, to: IntKind) -> Option<FixedInt> {
        FixedInt::from_exact(to, self.exact())
    }

    /// The nearest binary64 value, ties to even.
    pub fn to_f64(self) -> f64 {
        if self.kind.signed() {
            self.signed_value() as f64
        } else {
            self.bits() as f64
        }
    }

    /// Truncates toward zero; `None` for a non-finite value or one the domain
    /// cannot hold.
    pub fn from_float(kind: IntKind, value: f64) -> Option<FixedInt> {
        let truncated = value.trunc();
        if !truncated.is_finite() {
            return None;
        }
        let limit = 2f64.powi(kind.bits() as i32 - i32::from(kind.signed()));
        let floor = if kind.signed() { -limit } else { 0.0 };
        if truncated < floor || truncated >= limit {
            return None;
        }
        let exact = Exact::new(truncated < 0.0, truncated.abs() as u128);
        FixedInt::from_exact(kind, exact)
    }

    /// The order of values within one domain.
    pub fn compare(self, other: FixedInt) -> Ordering {
        debug_assert_eq!(self.kind, other.kind);
        if self.kind.signed() {
            self.signed_value().cmp(&other.signed_value())
        } else {
            self.bits().cmp(&other.bits())
        }
    }
}

impl fmt::Display for FixedInt {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.exact().fmt(out)
    }
}

/// The message a trapping integer operation panics with.
pub fn overflow_message(kind: IntKind, operation: &str) -> String {
    format!("{} overflow in {operation}", kind.name())
}

pub fn shift_message(kind: IntKind, count: i64) -> String {
    format!("shift count {count} is outside 0..{}", kind.bits() - 1)
}

/// A value of one raw IEEE 754 domain, bit for bit.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RawFloat {
    kind: FloatKind,
    bits: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl RawFloat {
    /// Transport: every bit is kept.
    pub fn from_bits(kind: FloatKind, bits: u64) -> RawFloat {
        let bits = match kind {
            FloatKind::F32 => bits & u64::from(u32::MAX),
            FloatKind::F64 => bits,
        };
        RawFloat { kind, bits }
    }

    pub fn from_f32(value: f32) -> RawFloat {
        RawFloat::from_bits(FloatKind::F32, u64::from(value.to_bits()))
    }

    pub fn from_f64(value: f64) -> RawFloat {
        RawFloat::from_bits(FloatKind::F64, value.to_bits())
    }

    pub fn kind(self) -> FloatKind {
        self.kind
    }

    pub fn bits(self) -> u64 {
        self.bits
    }

    pub fn bits_value(self) -> FixedInt {
        FixedInt::wrap(self.kind.bits_kind(), u128::from(self.bits))
    }

    /// The value, exactly: a binary32 widens to binary64 without rounding.
    pub fn value(self) -> f64 {
        match self.kind {
            FloatKind::F32 => f64::from(self.f32()),
            FloatKind::F64 => f64::from_bits(self.bits),
        }
    }

    fn f32(self) -> f32 {
        f32::from_bits(self.bits as u32)
    }

    /// An arithmetic result: a NaN becomes the canonical quiet NaN.
    fn computed(kind: FloatKind, value: f64) -> RawFloat {
        if value.is_nan() {
            return RawFloat::from_bits(kind, kind.canonical_nan());
        }
        match kind {
            FloatKind::F32 => RawFloat::from_f32(value as f32),
            FloatKind::F64 => RawFloat::from_f64(value),
        }
    }

    fn computed32(value: f32) -> RawFloat {
        if value.is_nan() {
            RawFloat::from_bits(FloatKind::F32, FloatKind::F32.canonical_nan())
        } else {
            RawFloat::from_f32(value)
        }
    }

    pub fn binary(self, op: FloatOp, other: RawFloat) -> RawFloat {
        debug_assert_eq!(self.kind, other.kind);
        match self.kind {
            FloatKind::F32 => {
                let (a, b) = (self.f32(), other.f32());
                RawFloat::computed32(match op {
                    FloatOp::Add => a + b,
                    FloatOp::Sub => a - b,
                    FloatOp::Mul => a * b,
                    FloatOp::Div => a / b,
                    FloatOp::Rem => a % b,
                })
            }
            FloatKind::F64 => {
                let (a, b) = (self.value(), other.value());
                RawFloat::computed(
                    FloatKind::F64,
                    match op {
                        FloatOp::Add => a + b,
                        FloatOp::Sub => a - b,
                        FloatOp::Mul => a * b,
                        FloatOp::Div => a / b,
                        FloatOp::Rem => a % b,
                    },
                )
            }
        }
    }

    /// Negation is arithmetic: a NaN operand gives the canonical NaN.
    pub fn negated(self) -> RawFloat {
        match self.kind {
            FloatKind::F32 => RawFloat::computed32(-self.f32()),
            FloatKind::F64 => RawFloat::computed(FloatKind::F64, -self.value()),
        }
    }

    /// A width change is arithmetic too: binary64 to binary32 rounds to
    /// nearest, and a NaN becomes canonical.
    pub fn convert(self, to: FloatKind) -> RawFloat {
        if self.value().is_nan() {
            return RawFloat::from_bits(to, to.canonical_nan());
        }
        match to {
            FloatKind::F32 => RawFloat::from_f32(self.value() as f32),
            FloatKind::F64 => RawFloat::from_f64(self.value()),
        }
    }

    /// From a finite `Float`: exact into binary64, rounded into binary32.
    pub fn from_finite(kind: FloatKind, value: f64) -> RawFloat {
        debug_assert!(value.is_finite());
        RawFloat::computed(kind, value)
    }

    /// The finite `Float` this value is, if it is one.
    pub fn finite(self) -> Option<f64> {
        let value = self.value();
        value.is_finite().then_some(value)
    }

    /// A signed integer whose order is IEEE 754 `totalOrder`: negative NaNs,
    /// negative infinity, the negative numbers, `-0`, `+0`, the positive
    /// numbers, positive infinity, positive NaNs.
    pub fn total_key(self) -> FixedInt {
        let kind = self.kind.key_kind();
        let width = kind.bits();
        let pattern = FixedInt::wrap(kind, u128::from(self.bits));
        if pattern.is_negative() {
            FixedInt::wrap(kind, pattern.bits() ^ (u128::MAX >> (129 - width)))
        } else {
            pattern
        }
    }
}

/// `Show` for a raw float: a finite value as the shortest decimal that reads
/// back to the same bits in its own width, always with a point or exponent;
/// `inf` and `-inf`; a NaN as `nan(0x...)` with its whole bit pattern.
impl fmt::Display for RawFloat {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.value();
        if value.is_nan() {
            return match self.kind {
                FloatKind::F32 => write!(out, "nan(0x{:08x})", self.bits),
                FloatKind::F64 => write!(out, "nan(0x{:016x})", self.bits),
            };
        }
        if value.is_infinite() {
            return out.write_str(if value < 0.0 { "-inf" } else { "inf" });
        }
        match self.kind {
            FloatKind::F32 => write!(out, "{:?}", self.f32()),
            FloatKind::F64 => write!(out, "{value:?}"),
        }
    }
}
