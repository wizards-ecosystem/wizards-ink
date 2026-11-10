//! The fixed-width integer and raw IEEE domains, which every backend computes through this module
//! ([ADR-0134], [ADR-0157]).

use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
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
    pub const ALL: [Self; 10] = [
        Self::I8,
        Self::I16,
        Self::I32,
        Self::I64,
        Self::I128,
        Self::U8,
        Self::U16,
        Self::U32,
        Self::U64,
        Self::U128,
    ];

    /// The canonical type name: `Int64` is `Int`, and `Uint8` keeps its name beside the alias `Byte`.
    pub fn name(self) -> &'static str {
        match self {
            Self::I8 => "Int8",
            Self::I16 => "Int16",
            Self::I32 => "Int32",
            Self::I64 => "Int",
            Self::I128 => "Int128",
            Self::U8 => "Uint8",
            Self::U16 => "Uint16",
            Self::U32 => "Uint32",
            Self::U64 => "Uint64",
            Self::U128 => "Uint128",
        }
    }

    /// The type a name denotes, aliases included.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "Int8" => Self::I8,
            "Int16" => Self::I16,
            "Int32" => Self::I32,
            "Int" | "Int64" => Self::I64,
            "Int128" => Self::I128,
            "Uint8" | "Byte" => Self::U8,
            "Uint16" => Self::U16,
            "Uint32" => Self::U32,
            "Uint64" => Self::U64,
            "Uint128" => Self::U128,
            _ => return None,
        })
    }

    pub fn bits(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::I64 | Self::U64 => 64,
            Self::I128 | Self::U128 => 128,
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::I128
        )
    }

    pub fn min(self) -> FixedInt {
        if self.is_signed() {
            FixedInt::wrap(self, 1u128 << (self.bits() - 1))
        } else {
            FixedInt::wrap(self, 0)
        }
    }

    pub fn max(self) -> FixedInt {
        if self.is_signed() {
            FixedInt::wrap(self, self.mask() >> 1)
        } else {
            FixedInt::wrap(self, self.mask())
        }
    }

    fn mask(self) -> u128 {
        u128::MAX >> (128 - self.bits())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum FloatKind {
    F32,
    F64,
}

impl FloatKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "Float32",
            Self::F64 => "Float64",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        match name {
            "Float32" => Some(Self::F32),
            "Float64" => Some(Self::F64),
            _ => None,
        }
    }

    /// The unsigned integer domain that carries its bits.
    pub fn bits_kind(self) -> IntKind {
        match self {
            Self::F32 => IntKind::U32,
            Self::F64 => IntKind::U64,
        }
    }

    /// The signed integer domain whose order is the IEEE total order.
    pub fn key_kind(self) -> IntKind {
        match self {
            Self::F32 => IntKind::I32,
            Self::F64 => IntKind::I64,
        }
    }

    /// The positive quiet NaN an arithmetic NaN becomes.
    pub fn canonical_nan(self) -> u64 {
        match self {
            Self::F32 => 0x7fc0_0000,
            Self::F64 => 0x7ff8_0000_0000_0000,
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
            Self::Add => "+",
            Self::Sub | Self::Neg => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::BitNot => "~",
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
            Self::Int(kind) => kind.name(),
            Self::Float => "Float",
            Self::Raw(kind) => kind.name(),
        }
    }

    /// The `checked_` partner of the trapping conversion `T(x)`.
    pub fn checked_name(self) -> &'static str {
        match self {
            Self::Int(IntKind::I8) => "checked_int8",
            Self::Int(IntKind::I16) => "checked_int16",
            Self::Int(IntKind::I32) => "checked_int32",
            Self::Int(IntKind::I64) => "checked_int",
            Self::Int(IntKind::I128) => "checked_int128",
            Self::Int(IntKind::U8) => "checked_uint8",
            Self::Int(IntKind::U16) => "checked_uint16",
            Self::Int(IntKind::U32) => "checked_uint32",
            Self::Int(IntKind::U64) => "checked_uint64",
            Self::Int(IntKind::U128) => "checked_uint128",
            Self::Float => "checked_float",
            Self::Raw(_) => unreachable!("a conversion into a raw float always answers"),
        }
    }
}

/// How an integer operation answers when the exact result is outside its domain.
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
    Pow,
}

impl IntOp {
    /// The function name in a family, such as `wrapping_add`.
    pub fn name(self, family: Family) -> &'static str {
        match (family, self) {
            (Family::Checked, Self::Add) => "checked_add",
            (Family::Checked, Self::Sub) => "checked_sub",
            (Family::Checked, Self::Mul) => "checked_mul",
            (Family::Checked, Self::Div) => "checked_div",
            (Family::Checked, Self::Rem) => "checked_rem",
            (Family::Checked, Self::Neg) => "checked_neg",
            (Family::Checked, Self::Abs) => "checked_abs",
            (Family::Checked, Self::Shl) => "checked_shl",
            (Family::Checked, Self::Shr) => "checked_shr",
            (Family::Checked, Self::Pow) => "checked_pow",
            (Family::Wrapping, Self::Add) => "wrapping_add",
            (Family::Wrapping, Self::Sub) => "wrapping_sub",
            (Family::Wrapping, Self::Mul) => "wrapping_mul",
            (Family::Wrapping, Self::Div) => "wrapping_div",
            (Family::Wrapping, Self::Neg) => "wrapping_neg",
            (Family::Wrapping, Self::Abs) => "wrapping_abs",
            (Family::Wrapping, Self::Pow) => "wrapping_pow",
            (Family::Saturating, Self::Add) => "saturating_add",
            (Family::Saturating, Self::Sub) => "saturating_sub",
            (Family::Saturating, Self::Mul) => "saturating_mul",
            (Family::Saturating, Self::Div) => "saturating_div",
            (Family::Saturating, Self::Neg) => "saturating_neg",
            (Family::Saturating, Self::Abs) => "saturating_abs",
            (Family::Saturating, Self::Pow) => "saturating_pow",
            (Family::Wrapping | Family::Saturating, Self::Rem | Self::Shl | Self::Shr) => {
                unreachable!("a remainder or shift cannot overflow its domain")
            }
        }
    }

    /// Whether the operation exists in the family at that domain: wrapping and saturating need overflow.
    pub fn exists(self, family: Family, kind: IntKind) -> bool {
        match self {
            Self::Add | Self::Sub | Self::Mul => true,
            Self::Rem | Self::Shl | Self::Shr => family == Family::Checked,
            Self::Div => family == Family::Checked || kind.is_signed(),
            Self::Neg | Self::Abs => kind.is_signed(),
            Self::Pow => kind == IntKind::I64,
        }
    }

    /// The operation's answer, or `Ok(None)` when it has none; `Err` is a wrapping or saturating division by zero.
    pub fn apply(
        self,
        family: Family,
        left: FixedInt,
        right: Option<FixedInt>,
        count: Option<i64>,
    ) -> Result<Option<FixedInt>, IntFault> {
        let right = || right.expect("a binary operation's right operand");
        let exponent = || u64::try_from(count.expect("an exponent")).expect("a checked exponent");
        Ok(match (family, self) {
            (Family::Checked, Self::Add) => left.checked_add(right()),
            (Family::Checked, Self::Sub) => left.checked_sub(right()),
            (Family::Checked, Self::Mul) => left.checked_mul(right()),
            (Family::Checked, Self::Div) => left.divide(right()).ok(),
            (Family::Checked, Self::Rem) => left.remainder(right()).ok(),
            (Family::Checked, Self::Neg) => left.checked_neg(),
            (Family::Checked, Self::Abs) => left.checked_abs(),
            (Family::Checked, Self::Shl) => left.shift_left(count.expect("a shift count")),
            (Family::Checked, Self::Shr) => left.shift_right(count.expect("a shift count")),
            (Family::Checked, Self::Pow) => left.checked_pow(exponent()),
            (Family::Wrapping, Self::Add) => Some(left.wrapping_add(right())),
            (Family::Wrapping, Self::Sub) => Some(left.wrapping_sub(right())),
            (Family::Wrapping, Self::Mul) => Some(left.wrapping_mul(right())),
            (Family::Wrapping, Self::Div) => Some(left.wrapping_div(right())?),
            (Family::Wrapping, Self::Neg) => Some(left.wrapping_neg()),
            (Family::Wrapping, Self::Abs) => Some(left.wrapping_abs()),
            (Family::Wrapping, Self::Pow) => Some(left.wrapping_pow(exponent())),
            (Family::Saturating, Self::Add) => Some(left.saturating_add(right())),
            (Family::Saturating, Self::Sub) => Some(left.saturating_sub(right())),
            (Family::Saturating, Self::Mul) => Some(left.saturating_mul(right())),
            (Family::Saturating, Self::Div) => Some(left.saturating_div(right())?),
            (Family::Saturating, Self::Neg) => Some(left.saturating_neg()),
            (Family::Saturating, Self::Abs) => Some(left.saturating_abs()),
            (Family::Saturating, Self::Pow) => Some(left.saturating_pow(exponent())),
            (Family::Wrapping | Family::Saturating, Self::Rem | Self::Shl | Self::Shr) => {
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
    pub fn new(negative: bool, magnitude: u128) -> Self {
        Self {
            negative: negative && magnitude != 0,
            magnitude,
        }
    }

    pub fn from_i64(value: i64) -> Self {
        Self::new(value < 0, u128::from(value.unsigned_abs()))
    }

    /// Decimal digits, or hexadecimal after `0x` and binary after `0b`, with `_` separators.
    pub fn parse(text: &str) -> Result<Self, LiteralError> {
        let (radix, digits) = match text.get(..2) {
            Some("0x") => (16, &text[2..]),
            Some("0b") => (2, &text[2..]),
            _ => (10, text),
        };
        let mut magnitude: Option<u128> = Some(0);
        let mut any = false;
        for character in digits.chars() {
            if character == '_' {
                continue;
            }
            let digit = character.to_digit(radix).ok_or(LiteralError::Malformed)?;
            magnitude = magnitude
                .and_then(|value| value.checked_mul(u128::from(radix)))
                .and_then(|value| value.checked_add(u128::from(digit)));
            any = true;
        }
        if !any {
            return Err(LiteralError::Malformed);
        }
        magnitude
            .map(|magnitude| Self::new(false, magnitude))
            .ok_or(LiteralError::TooLarge)
    }

    pub fn succ(self) -> Option<Self> {
        if self.negative {
            Some(Self::new(true, self.magnitude - 1))
        } else {
            self.magnitude
                .checked_add(1)
                .map(|magnitude| Self::new(false, magnitude))
        }
    }

    pub fn pred(self) -> Option<Self> {
        if self.negative {
            self.magnitude
                .checked_add(1)
                .map(|magnitude| Self::new(true, magnitude))
        } else if self.magnitude == 0 {
            Some(Self::new(true, 1))
        } else {
            Some(Self::new(false, self.magnitude - 1))
        }
    }

    #[must_use]
    pub fn negated(self) -> Self {
        Self::new(!self.negative, self.magnitude)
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

impl fmt::Display for Exact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            formatter.write_str("-")?;
        }
        write!(formatter, "{}", self.magnitude)
    }
}

impl Ord for Exact {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (false, false) => self.magnitude.cmp(&other.magnitude),
            (true, true) => other.magnitude.cmp(&self.magnitude),
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
        }
    }
}

impl PartialOrd for Exact {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LiteralError {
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

/// A value of one fixed-width integer domain, zero above the width so equal values have equal fields.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FixedInt {
    kind: IntKind,
    // Two `u64` halves keep the alignment of a machine word.
    low: u64,
    high: u64,
}

impl FixedInt {
    /// The value whose two's-complement pattern is the low bits of `raw`.
    pub fn wrap(kind: IntKind, raw: u128) -> Self {
        let raw = raw & kind.mask();
        Self {
            kind,
            low: raw as u64,
            high: (raw >> 64) as u64,
        }
    }

    pub fn from_i64(value: i64) -> Self {
        Self::wrap(IntKind::I64, value as u128)
    }

    pub fn from_exact(kind: IntKind, value: Exact) -> Option<Self> {
        if kind.is_signed() {
            let limit = 1u128 << (kind.bits() - 1);
            if value.negative {
                (value.magnitude <= limit).then(|| Self::wrap(kind, value.magnitude.wrapping_neg()))
            } else {
                (value.magnitude < limit).then(|| Self::wrap(kind, value.magnitude))
            }
        } else {
            (!value.negative && value.magnitude <= kind.mask())
                .then(|| Self::wrap(kind, value.magnitude))
        }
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

    pub fn exact(self) -> Exact {
        if self.kind.is_signed() {
            let value = self.signed_value();
            Exact::new(value < 0, value.unsigned_abs())
        } else {
            Exact::new(false, self.bits())
        }
    }

    /// The value as one machine word, extended by its domain's sign; only widths up to 64 bits fit.
    pub fn word(self) -> i64 {
        debug_assert!(self.kind.bits() <= 64);
        if self.kind.is_signed() {
            self.signed_value() as i64
        } else {
            self.low as i64
        }
    }

    pub fn from_word(kind: IntKind, word: i64) -> Self {
        Self::wrap(kind, word as u128)
    }

    /// The value of an `Int`; panics on any other domain.
    pub fn as_i64(self) -> i64 {
        assert_eq!(self.kind, IntKind::I64, "an Int value");
        self.low as i64
    }

    pub fn is_negative(self) -> bool {
        self.exact().negative
    }

    pub fn checked_pow(self, exponent: u64) -> Option<Self> {
        self.power(exponent, Self::checked_mul)
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.exact_binary(other, i128::checked_add, u128::checked_add)
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.exact_binary(other, i128::checked_sub, u128::checked_sub)
    }

    pub fn checked_mul(self, other: Self) -> Option<Self> {
        self.exact_binary(other, i128::checked_mul, u128::checked_mul)
    }

    pub fn divide(self, other: Self) -> Result<Self, IntFault> {
        if other.bits() == 0 {
            return Err(IntFault::DivideByZero);
        }
        self.exact_binary(other, i128::checked_div, u128::checked_div)
            .ok_or(IntFault::Overflow)
    }

    /// `MIN % -1` is 0, which every domain holds, so only a zero divisor fails.
    pub fn remainder(self, other: Self) -> Result<Self, IntFault> {
        if other.bits() == 0 {
            return Err(IntFault::DivideByZero);
        }
        Ok(if self.kind.is_signed() {
            let (left, right) = self.signed_pair(other);
            Self::wrap(self.kind, left.wrapping_rem(right) as u128)
        } else {
            let (left, right) = self.unsigned_pair(other);
            Self::wrap(self.kind, left % right)
        })
    }

    pub fn checked_neg(self) -> Option<Self> {
        Self::from_exact(self.kind, self.exact().negated())
    }

    pub fn checked_abs(self) -> Option<Self> {
        Self::from_exact(self.kind, Exact::new(false, self.exact().magnitude))
    }

    #[must_use]
    pub fn wrapping_add(self, other: Self) -> Self {
        Self::wrap(self.kind, self.bits().wrapping_add(other.bits()))
    }

    #[must_use]
    pub fn wrapping_sub(self, other: Self) -> Self {
        Self::wrap(self.kind, self.bits().wrapping_sub(other.bits()))
    }

    #[must_use]
    pub fn wrapping_mul(self, other: Self) -> Self {
        Self::wrap(self.kind, self.bits().wrapping_mul(other.bits()))
    }

    #[must_use]
    pub fn wrapping_pow(self, exponent: u64) -> Self {
        self.power(exponent, |a, b| Some(a.wrapping_mul(b)))
            .expect("wrapping multiplication always answers")
    }

    #[must_use]
    pub fn wrapping_neg(self) -> Self {
        Self::wrap(self.kind, self.bits().wrapping_neg())
    }

    #[must_use]
    pub fn wrapping_abs(self) -> Self {
        if self.is_negative() {
            self.wrapping_neg()
        } else {
            self
        }
    }

    pub fn wrapping_div(self, other: Self) -> Result<Self, IntFault> {
        match self.divide(other) {
            Err(IntFault::Overflow) => Ok(self.kind.min()),
            answer => answer,
        }
    }

    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        self.checked_add(other)
            .unwrap_or_else(|| self.saturated(!other.is_negative()))
    }

    #[must_use]
    pub fn saturating_sub(self, other: Self) -> Self {
        self.checked_sub(other)
            .unwrap_or_else(|| self.saturated(other.is_negative()))
    }

    #[must_use]
    pub fn saturating_mul(self, other: Self) -> Self {
        self.checked_mul(other)
            .unwrap_or_else(|| self.saturated(self.is_negative() == other.is_negative()))
    }

    #[must_use]
    pub fn saturating_pow(self, exponent: u64) -> Self {
        self.checked_pow(exponent)
            .unwrap_or_else(|| self.saturated(!self.is_negative() || exponent.is_multiple_of(2)))
    }

    #[must_use]
    pub fn saturating_neg(self) -> Self {
        self.checked_neg().unwrap_or_else(|| self.kind.max())
    }

    #[must_use]
    pub fn saturating_abs(self) -> Self {
        self.checked_abs().unwrap_or_else(|| self.kind.max())
    }

    pub fn saturating_div(self, other: Self) -> Result<Self, IntFault> {
        match self.divide(other) {
            Err(IntFault::Overflow) => Ok(self.kind.max()),
            answer => answer,
        }
    }

    /// Bits shifted past the width are discarded; a count outside the width has no answer ([ADR-0073]).
    pub fn shift_left(self, count: i64) -> Option<Self> {
        let count = self.shift_count(count)?;
        Some(Self::wrap(self.kind, self.bits() << count))
    }

    /// Arithmetic on a signed domain, logical on an unsigned one.
    pub fn shift_right(self, count: i64) -> Option<Self> {
        let count = self.shift_count(count)?;
        Some(if self.kind.is_signed() {
            Self::wrap(self.kind, (self.signed_value() >> count) as u128)
        } else {
            Self::wrap(self.kind, self.bits() >> count)
        })
    }

    #[must_use]
    pub fn bit_and(self, other: Self) -> Self {
        Self::wrap(self.kind, self.bits() & other.bits())
    }

    #[must_use]
    pub fn bit_or(self, other: Self) -> Self {
        Self::wrap(self.kind, self.bits() | other.bits())
    }

    #[must_use]
    pub fn bit_xor(self, other: Self) -> Self {
        Self::wrap(self.kind, self.bits() ^ other.bits())
    }

    #[must_use]
    pub fn bit_not(self) -> Self {
        Self::wrap(self.kind, !self.bits())
    }

    pub fn convert(self, to: IntKind) -> Option<Self> {
        Self::from_exact(to, self.exact())
    }

    /// The nearest binary64 value, ties to even.
    pub fn to_f64(self) -> f64 {
        if self.kind.is_signed() {
            self.signed_value() as f64
        } else {
            self.bits() as f64
        }
    }

    /// The value truncated toward zero; `None` when it is non-finite or the domain cannot hold it.
    pub fn from_float(kind: IntKind, value: f64) -> Option<Self> {
        let truncated = value.trunc();
        if !truncated.is_finite() {
            return None;
        }
        let limit = 2f64.powi(kind.bits() as i32 - i32::from(kind.is_signed()));
        let floor = if kind.is_signed() { -limit } else { 0.0 };
        if truncated < floor || truncated >= limit {
            return None;
        }
        let exact = Exact::new(truncated < 0.0, truncated.abs() as u128);
        Self::from_exact(kind, exact)
    }

    /// The order of values within one domain.
    pub fn compare(self, other: Self) -> Ordering {
        debug_assert_eq!(self.kind, other.kind);
        if self.kind.is_signed() {
            self.signed_value().cmp(&other.signed_value())
        } else {
            self.bits().cmp(&other.bits())
        }
    }

    fn signed_value(self) -> i128 {
        let shift = 128 - self.kind.bits();
        ((self.bits() << shift) as i128) >> shift
    }

    fn exact_binary(
        self,
        other: Self,
        signed: fn(i128, i128) -> Option<i128>,
        unsigned: fn(u128, u128) -> Option<u128>,
    ) -> Option<Self> {
        let kind = self.kind;
        if kind.is_signed() {
            let (left, right) = self.signed_pair(other);
            signed(left, right).and_then(|value| Self::from_signed(kind, value))
        } else {
            let (left, right) = self.unsigned_pair(other);
            unsigned(left, right).and_then(|value| Self::from_unsigned(kind, value))
        }
    }

    fn signed_pair(self, other: Self) -> (i128, i128) {
        debug_assert_eq!(self.kind, other.kind);
        (self.signed_value(), other.signed_value())
    }

    fn unsigned_pair(self, other: Self) -> (u128, u128) {
        debug_assert_eq!(self.kind, other.kind);
        (self.bits(), other.bits())
    }

    fn power(self, exponent: u64, multiply: impl Fn(Self, Self) -> Option<Self>) -> Option<Self> {
        let mut result = Self::wrap(self.kind, 1);
        let (mut factor, mut left) = (self, exponent);
        while left > 0 {
            if left % 2 == 1 {
                result = multiply(result, factor)?;
            }
            left /= 2;
            if left > 0 {
                factor = multiply(factor, factor)?;
            }
        }
        Some(result)
    }

    #[must_use]
    fn saturated(self, high: bool) -> Self {
        if high {
            self.kind.max()
        } else {
            self.kind.min()
        }
    }

    fn shift_count(self, count: i64) -> Option<u32> {
        u32::try_from(count)
            .ok()
            .filter(|count| *count < self.kind.bits())
    }

    fn from_signed(kind: IntKind, value: i128) -> Option<Self> {
        Self::from_exact(kind, Exact::new(value < 0, value.unsigned_abs()))
    }

    fn from_unsigned(kind: IntKind, value: u128) -> Option<Self> {
        Self::from_exact(kind, Exact::new(false, value))
    }
}

impl fmt::Display for FixedInt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.exact().fmt(formatter)
    }
}

/// A value of one raw IEEE 754 domain, bit for bit.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RawFloat {
    kind: FloatKind,
    bits: u64,
}

impl RawFloat {
    /// Transport: every bit is kept.
    pub fn from_bits(kind: FloatKind, bits: u64) -> Self {
        let bits = match kind {
            FloatKind::F32 => bits & u64::from(u32::MAX),
            FloatKind::F64 => bits,
        };
        Self { kind, bits }
    }

    pub fn from_f32(value: f32) -> Self {
        Self::from_bits(FloatKind::F32, u64::from(value.to_bits()))
    }

    pub fn from_f64(value: f64) -> Self {
        Self::from_bits(FloatKind::F64, value.to_bits())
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

    #[must_use]
    pub fn binary(self, op: FloatOp, other: Self) -> Self {
        debug_assert_eq!(self.kind, other.kind);
        match self.kind {
            FloatKind::F32 => {
                let (a, b) = (self.f32(), other.f32());
                Self::computed32(match op {
                    FloatOp::Add => a + b,
                    FloatOp::Sub => a - b,
                    FloatOp::Mul => a * b,
                    FloatOp::Div => a / b,
                    FloatOp::Rem => a % b,
                })
            }
            FloatKind::F64 => {
                let (a, b) = (self.value(), other.value());
                Self::computed(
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
    #[must_use]
    pub fn negated(self) -> Self {
        match self.kind {
            FloatKind::F32 => Self::computed32(-self.f32()),
            FloatKind::F64 => Self::computed(FloatKind::F64, -self.value()),
        }
    }

    /// A width change is arithmetic: binary64 to binary32 rounds to nearest, and a NaN becomes canonical.
    #[must_use]
    pub fn convert(self, to: FloatKind) -> Self {
        if self.value().is_nan() {
            return Self::from_bits(to, to.canonical_nan());
        }
        match to {
            FloatKind::F32 => Self::from_f32(self.value() as f32),
            FloatKind::F64 => Self::from_f64(self.value()),
        }
    }

    /// From a finite `Float`: exact into binary64, rounded into binary32.
    pub fn from_finite(kind: FloatKind, value: f64) -> Self {
        debug_assert!(value.is_finite());
        Self::computed(kind, value)
    }

    /// The finite `Float` this value is, if it is one.
    pub fn finite(self) -> Option<f64> {
        let value = self.value();
        value.is_finite().then_some(value)
    }

    /// A signed integer whose order is IEEE 754 `totalOrder`.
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

    fn f32(self) -> f32 {
        f32::from_bits(self.bits as u32)
    }

    fn computed32(value: f32) -> Self {
        if value.is_nan() {
            Self::from_bits(FloatKind::F32, FloatKind::F32.canonical_nan())
        } else {
            Self::from_f32(value)
        }
    }

    /// An arithmetic result: a NaN becomes the canonical quiet NaN.
    fn computed(kind: FloatKind, value: f64) -> Self {
        if value.is_nan() {
            return Self::from_bits(kind, kind.canonical_nan());
        }
        match kind {
            FloatKind::F32 => Self::from_f32(value as f32),
            FloatKind::F64 => Self::from_f64(value),
        }
    }
}

/// `Show` for a raw float: a finite value is the shortest decimal that reads back to the same bits.
impl fmt::Display for RawFloat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.value();
        if value.is_nan() {
            return match self.kind {
                FloatKind::F32 => write!(formatter, "nan(0x{:08x})", self.bits),
                FloatKind::F64 => write!(formatter, "nan(0x{:016x})", self.bits),
            };
        }
        if value.is_infinite() {
            return formatter.write_str(if value < 0.0 { "-inf" } else { "inf" });
        }
        match self.kind {
            FloatKind::F32 => write!(formatter, "{:?}", self.f32()),
            FloatKind::F64 => write!(formatter, "{value:?}"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// The message a trapping integer operation panics with.
pub fn overflow_message(kind: IntKind, operation: &str) -> String {
    format!("{} overflow in {operation}", kind.name())
}

pub fn shift_message(kind: IntKind, count: i64) -> String {
    format!("shift count {count} is outside 0..{}", kind.bits() - 1)
}

#[cfg(test)]
mod tests;
