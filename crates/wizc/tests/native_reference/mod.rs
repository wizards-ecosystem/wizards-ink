pub(super) const INTS: [i64; 7] = [i64::MIN, -2, -1, 0, 1, 2, i64::MAX];
pub(super) const FLOATS: [f64; 11] = [
    -f64::MAX,
    -1.0,
    -f64::MIN_POSITIVE,
    -f64::from_bits(1),
    -0.0,
    0.0,
    f64::from_bits(1),
    f64::MIN_POSITIVE,
    0.5,
    1.0,
    f64::MAX,
];

pub(super) type Answer = Result<Value, Trap>;

#[derive(Clone, Copy, Debug)]
pub(super) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Binary {
    pub(super) const ALL: [Self; 11] = [
        Self::Add,
        Self::Sub,
        Self::Mul,
        Self::Div,
        Self::Rem,
        Self::Eq,
        Self::Ne,
        Self::Lt,
        Self::Le,
        Self::Gt,
        Self::Ge,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Rem => "rem",
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Le => "le",
            Self::Gt => "gt",
            Self::Ge => "ge",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Value {
    Int(i64),
    Float(u64),
    Bool(bool),
    Unit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Trap {
    Add,
    Sub,
    Mul,
    DivZero,
    DivOverflow,
    RemZero,
    Neg,
    FloatAdd,
    FloatSub,
    FloatMul,
    FloatDiv,
}

fn compare(op: Binary, order: std::cmp::Ordering) -> Value {
    use std::cmp::Ordering::*;
    Value::Bool(match op {
        Binary::Eq => order == Equal,
        Binary::Ne => order != Equal,
        Binary::Lt => order == Less,
        Binary::Le => order != Greater,
        Binary::Gt => order == Greater,
        Binary::Ge => order != Less,
        _ => unreachable!(),
    })
}

pub(super) fn integer(op: Binary, a: i64, b: i64) -> Answer {
    let (result, failure) = match op {
        Binary::Add => (i128::from(a) + i128::from(b), Trap::Add),
        Binary::Sub => (i128::from(a) - i128::from(b), Trap::Sub),
        Binary::Mul => (i128::from(a) * i128::from(b), Trap::Mul),
        Binary::Div => {
            if b == 0 {
                return Err(Trap::DivZero);
            }
            (i128::from(a) / i128::from(b), Trap::DivOverflow)
        }
        Binary::Rem => {
            if b == 0 {
                return Err(Trap::RemZero);
            }
            (i128::from(a) % i128::from(b), Trap::RemZero)
        }
        _ => return Ok(compare(op, a.cmp(&b))),
    };
    i64::try_from(result).map(Value::Int).map_err(|_| failure)
}

pub(super) fn integer_neg(a: i64) -> Answer {
    i64::try_from(-i128::from(a))
        .map(Value::Int)
        .map_err(|_| Trap::Neg)
}

pub(super) fn float(op: Binary, a: f64, b: f64) -> Answer {
    assert!(a.is_finite() && b.is_finite());
    let (result, failure) = match op {
        Binary::Add => (a + b, Trap::FloatAdd),
        Binary::Sub => (a - b, Trap::FloatSub),
        Binary::Mul => (a * b, Trap::FloatMul),
        Binary::Div => {
            if b == 0.0 {
                return Err(Trap::DivZero);
            }
            (a / b, Trap::FloatDiv)
        }
        Binary::Rem => {
            if b == 0.0 {
                return Err(Trap::RemZero);
            }
            (a % b, Trap::RemZero)
        }
        _ => return Ok(compare(op, a.partial_cmp(&b).unwrap())),
    };
    if result.is_finite() {
        Ok(Value::Float(result.to_bits()))
    } else {
        Err(failure)
    }
}

pub(super) fn sum(limit: i64, break_continue: bool) -> Value {
    let sum = (0..limit)
        .take_while(|&index| !break_continue || index < 5)
        .filter(|&index| !break_continue || index != 2)
        .sum();
    Value::Int(sum)
}

#[test]
fn independent_arithmetic_controls_pin_overflow_remainder_and_signed_zero() {
    assert_eq!(integer(Binary::Add, i64::MAX, 1), Err(Trap::Add));
    assert_eq!(integer(Binary::Div, i64::MIN, -1), Err(Trap::DivOverflow));
    assert_eq!(integer(Binary::Rem, i64::MIN, -1), Ok(Value::Int(0)));
    assert_eq!(integer(Binary::Div, -7, 2), Ok(Value::Int(-3)));
    assert_eq!(integer(Binary::Rem, -7, 2), Ok(Value::Int(-1)));
    assert_eq!(integer_neg(i64::MIN), Err(Trap::Neg));
    assert_eq!(float(Binary::Div, 1.0, -0.0), Err(Trap::DivZero));
    assert_eq!(
        float(Binary::Mul, -0.0, 1.0),
        Ok(Value::Float((-0.0f64).to_bits()))
    );
    assert_eq!(float(Binary::Eq, -0.0, 0.0), Ok(Value::Bool(true)));
    assert_eq!(float(Binary::Add, f64::MAX, f64::MAX), Err(Trap::FloatAdd));
    assert_eq!(sum(7, false), Value::Int(21));
    assert_eq!(sum(7, true), Value::Int(8));
}
