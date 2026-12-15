use wizir::numeric::{FixedInt, RawFloat, Target};

use crate::interp::value::{checked_float, render_float};

#[derive(Clone, Copy)]
pub(crate) enum Number {
    Integer(FixedInt),
    Float(f64),
    Raw(RawFloat),
}

pub(crate) fn convert(source: Number, to: Target) -> Option<Number> {
    match (source, to) {
        (Number::Float(value), Target::Int(kind)) => {
            FixedInt::from_float(kind, value).map(Number::Integer)
        }
        (Number::Integer(value), Target::Int(kind)) => value.convert(kind).map(Number::Integer),
        (Number::Raw(value), Target::Float) => value.finite().map(Number::Float),
        (Number::Integer(value), Target::Float) => Some(Number::Float(
            checked_float(value.to_f64()).expect("an integer converts to finite Float"),
        )),
        (Number::Float(value), Target::Raw(kind)) => {
            Some(Number::Raw(RawFloat::from_finite(kind, value)))
        }
        (Number::Raw(value), Target::Raw(kind)) => Some(Number::Raw(value.convert(kind))),
        _ => None,
    }
}

pub(crate) fn shown(source: Number) -> String {
    match source {
        Number::Float(value) => format!("Float value {}", render_float(value)),
        Number::Raw(value) => format!("{} value {value}", value.kind().name()),
        Number::Integer(value) => format!("{} value {value}", value.kind().name()),
    }
}
