use wasmtime::component::Val;

use crate::check::types::EnumId;
use crate::interp::value::{Heap, Value, WzBytes, WzList};
use crate::numeric::{FixedInt, FloatKind, IntKind, RawFloat};

use super::resources::Resources;
use crate::foreign::declaration::Wit;

/// The enums `Option` and `Result` are, which a value of either carries.
#[derive(Clone, Copy, Debug)]
pub struct Enums {
    pub option: EnumId,
    pub result: EnumId,
}

#[derive(Debug)]
pub struct Crossing<'crossing> {
    pub enums: Enums,
    pub instance: u64,
    pub resources: &'crossing mut Resources,
}

fn mismatch(wit: &Wit, value: &Value) -> String {
    format!("a {value:?} does not cross as {wit:?}")
}

pub fn lower(cx: &mut Crossing<'_>, wit: &Wit, value: &Value) -> Result<Val, String> {
    Ok(match (wit, value) {
        (Wit::Bool, Value::Bool(flag)) => Val::Bool(*flag),
        (Wit::Int(kind), value) => {
            let number = value.as_integer().ok_or_else(|| mismatch(wit, value))?;
            if number.kind() != *kind {
                return Err(mismatch(wit, value));
            }
            match kind {
                IntKind::I8 => Val::S8(number.word() as i8),
                IntKind::I16 => Val::S16(number.word() as i16),
                IntKind::I32 => Val::S32(number.word() as i32),
                IntKind::I64 => Val::S64(number.word()),
                IntKind::U8 => Val::U8(number.word() as u8),
                IntKind::U16 => Val::U16(number.word() as u16),
                IntKind::U32 => Val::U32(number.word() as u32),
                IntKind::U64 => Val::U64(number.word() as u64),
                IntKind::I128 | IntKind::U128 => return Err(mismatch(wit, value)),
            }
        }
        (Wit::F32, Value::Raw(raw)) if raw.kind() == FloatKind::F32 => {
            Val::Float32(f32::from_bits(raw.bits() as u32))
        }
        (Wit::F64, Value::Raw(raw)) if raw.kind() == FloatKind::F64 => {
            Val::Float64(f64::from_bits(raw.bits()))
        }
        (Wit::Float, Value::Float(number)) => Val::Float64(*number),
        (Wit::Text, Value::Str(text)) => Val::String(text.as_str().to_string()),
        (Wit::Bytes, Value::Bytes(bytes)) => {
            Val::List(bytes.as_slice().iter().map(|byte| Val::U8(*byte)).collect())
        }
        (Wit::List(item), Value::List(items)) => Val::List(
            items
                .as_slice()
                .iter()
                .map(|value| lower(cx, item, value))
                .collect::<Result<_, _>>()?,
        ),
        (
            Wit::Option(item),
            Value::Enum {
                id,
                variant,
                payload,
            },
        ) if *id == cx.enums.option => Val::Option(match (variant, payload.first()) {
            (0, Some(inner)) => Some(Box::new(lower(cx, item, inner)?)),
            (1, _) => None,
            _ => return Err(mismatch(wit, value)),
        }),
        (
            Wit::Result(ok, err),
            Value::Enum {
                id,
                variant,
                payload,
            },
        ) if *id == cx.enums.result => {
            let (side, wit) = if *variant == 0 {
                (true, ok)
            } else {
                (false, err)
            };
            let carried = match (&**wit, payload.first()) {
                (Wit::Unit, _) => None,
                (wit, Some(inner)) => Some(Box::new(lower(cx, wit, inner)?)),
                (_, None) => return Err(mismatch(wit, value)),
            };
            Val::Result(if side { Ok(carried) } else { Err(carried) })
        }
        (Wit::Tuple(items), Value::Tuple(fields)) if items.len() == fields.len() => Val::Tuple(
            items
                .iter()
                .zip(fields.iter())
                .map(|(wit, value)| lower(cx, wit, value))
                .collect::<Result<_, _>>()?,
        ),
        (Wit::Own(_), value) => Val::Resource(cx.resources.take(handle(wit, value)?, cx.instance)?),
        (Wit::Borrow(_), value) => {
            Val::Resource(cx.resources.lend(handle(wit, value)?, cx.instance)?)
        }
        _ => return Err(mismatch(wit, value)),
    })
}

fn handle(wit: &Wit, value: &Value) -> Result<u64, String> {
    match value {
        Value::Int(handle) => u64::try_from(*handle).map_err(|_| mismatch(wit, value)),
        _ => Err(mismatch(wit, value)),
    }
}

pub fn lift(cx: &mut Crossing<'_>, wit: &Wit, val: &Val) -> Result<Value, String> {
    let wrong = || format!("a {val:?} does not cross as {wit:?}");
    Ok(match (wit, val) {
        (Wit::Unit, _) => Value::unit(),
        (Wit::Bool, Val::Bool(flag)) => Value::Bool(*flag),
        (Wit::Int(IntKind::I8), Val::S8(number)) => whole(IntKind::I8, i64::from(*number)),
        (Wit::Int(IntKind::I16), Val::S16(number)) => whole(IntKind::I16, i64::from(*number)),
        (Wit::Int(IntKind::I32), Val::S32(number)) => whole(IntKind::I32, i64::from(*number)),
        (Wit::Int(IntKind::I64), Val::S64(number)) => whole(IntKind::I64, *number),
        (Wit::Int(IntKind::U8), Val::U8(number)) => whole(IntKind::U8, i64::from(*number)),
        (Wit::Int(IntKind::U16), Val::U16(number)) => whole(IntKind::U16, i64::from(*number)),
        (Wit::Int(IntKind::U32), Val::U32(number)) => whole(IntKind::U32, i64::from(*number)),
        (Wit::Int(IntKind::U64), Val::U64(number)) => {
            Value::integer(FixedInt::wrap(IntKind::U64, u128::from(*number)))
        }
        (Wit::F32, Val::Float32(number)) => Value::Raw(RawFloat::from_f32(*number)),
        (Wit::F64, Val::Float64(number)) => Value::Raw(RawFloat::from_f64(*number)),
        (Wit::Float, Val::Float64(number)) if number.is_finite() => Value::Float(*number),
        (Wit::Text, Val::String(text)) => Value::str(text),
        (Wit::Bytes, Val::List(items)) => {
            let bytes = items
                .iter()
                .map(|item| match item {
                    Val::U8(byte) => Ok(*byte),
                    _ => Err(wrong()),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Value::Bytes(WzBytes::new(bytes))
        }
        (Wit::List(item), Val::List(items)) => Value::List(WzList::new(
            items
                .iter()
                .map(|val| lift(cx, item, val))
                .collect::<Result<_, _>>()?,
        )),
        (Wit::Option(item), Val::Option(inner)) => Value::Enum {
            id: cx.enums.option,
            variant: u32::from(inner.is_none()),
            payload: Heap::new(match inner {
                Some(inner) => vec![lift(cx, item, inner)?],
                None => Vec::new(),
            }),
        },
        (Wit::Result(ok, err), Val::Result(side)) => {
            let (variant, wit, carried) = match side {
                Ok(carried) => (0, ok, carried),
                Err(carried) => (1, err, carried),
            };
            let payload = match (&**wit, carried) {
                (Wit::Unit, None) => Value::unit(),
                (wit, Some(inner)) => lift(cx, wit, inner)?,
                _ => return Err(wrong()),
            };
            Value::Enum {
                id: cx.enums.result,
                variant,
                payload: Heap::new(vec![payload]),
            }
        }
        (Wit::Tuple(items), Val::Tuple(vals)) if items.len() == vals.len() => {
            Value::Tuple(Heap::new(
                items
                    .iter()
                    .zip(vals)
                    .map(|(wit, val)| lift(cx, wit, val))
                    .collect::<Result<_, _>>()?,
            ))
        }
        (Wit::Own(_), Val::Resource(resource)) => {
            Value::Int(cx.resources.insert(cx.instance, *resource) as i64)
        }
        _ => return Err(wrong()),
    })
}

fn whole(kind: IntKind, number: i64) -> Value {
    Value::integer(FixedInt::from_word(kind, number))
}
