use std::collections::BTreeSet;
use std::rc::Rc;

use wizcomp::Val;
use wizcomp::resources::Resources;
use wizcore::foreign::ComponentError;
use wizcore::value::{Raw, Value, Width};
use wizir::foreign::declaration::Wit;
use wizir::numeric::IntKind;

fn mismatch(ty: &Wit, value: &impl std::fmt::Debug) -> ComponentError {
    ComponentError::Panic(format!(
        "component contract violated: a {value:?} does not cross as {ty:?}"
    ))
}

fn integer(ty: &Wit, value: &Value, kind: IntKind) -> Result<Val, ComponentError> {
    if matches!(kind, IntKind::I128 | IntKind::U128) {
        return Err(ComponentError::Invalid(
            "unsupported component integer width",
        ));
    }
    let number = match (kind, value) {
        (IntKind::I64, Value::Int(number)) => i128::from(*number),
        (IntKind::I8, Value::Fixed(Width::I8, number))
        | (IntKind::I16, Value::Fixed(Width::I16, number))
        | (IntKind::I32, Value::Fixed(Width::I32, number))
        | (IntKind::U8, Value::Fixed(Width::U8, number))
        | (IntKind::U16, Value::Fixed(Width::U16, number))
        | (IntKind::U32, Value::Fixed(Width::U32, number))
        | (IntKind::U64, Value::Fixed(Width::U64, number)) => *number,
        _ => return Err(mismatch(ty, value)),
    };
    let invalid = || mismatch(ty, value);
    match kind {
        IntKind::I8 => i8::try_from(number).map(Val::S8).map_err(|_| invalid()),
        IntKind::I16 => i16::try_from(number).map(Val::S16).map_err(|_| invalid()),
        IntKind::I32 => i32::try_from(number).map(Val::S32).map_err(|_| invalid()),
        IntKind::I64 => i64::try_from(number).map(Val::S64).map_err(|_| invalid()),
        IntKind::U8 => u8::try_from(number).map(Val::U8).map_err(|_| invalid()),
        IntKind::U16 => u16::try_from(number).map(Val::U16).map_err(|_| invalid()),
        IntKind::U32 => u32::try_from(number).map(Val::U32).map_err(|_| invalid()),
        IntKind::U64 => u64::try_from(number).map(Val::U64).map_err(|_| invalid()),
        IntKind::I128 | IntKind::U128 => Err(ComponentError::Invalid(
            "unsupported component integer width",
        )),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Types {
    pub(super) option: u32,
    pub(super) result: u32,
}

impl Types {
    pub(super) fn argument(
        self,
        ty: &Wit,
        value: &Value,
        instance: u64,
        resources: &Resources,
        transfers: &mut BTreeSet<u64>,
    ) -> Result<Val, ComponentError> {
        let handle = match (ty, value) {
            (Wit::Own(_), Value::Datum(wrapper)) if wrapper.fields.len() == 1 => &wrapper.fields[0],
            (Wit::Borrow(_), _) => value,
            _ => return self.lower(ty, value),
        };
        let Value::Int(id) = handle else {
            return Err(mismatch(ty, value));
        };
        let id = u64::try_from(*id).map_err(|_| mismatch(ty, value))?;
        if matches!(ty, Wit::Own(_)) && !transfers.insert(id) {
            return Err(ComponentError::Panic(format!(
                "component contract violated: resource {id} is passed by value twice"
            )));
        }
        resources
            .lend(id, instance)
            .map(Val::Resource)
            .map_err(|message| {
                ComponentError::Panic(format!("component contract violated: {message}"))
            })
    }

    pub(super) fn lower(self, ty: &Wit, value: &Value) -> Result<Val, ComponentError> {
        match (ty, value) {
            (Wit::Unit, Value::Tuple(fields)) if fields.is_empty() => Ok(Val::Tuple(vec![])),
            (Wit::Bool, Value::Bool(flag)) => Ok(Val::Bool(*flag)),
            (Wit::Int(kind), value) => integer(ty, value, *kind),
            (Wit::F32, Value::Raw(Raw::F32(bits))) => Ok(Val::Float32(f32::from_bits(*bits))),
            (Wit::F64, Value::Raw(Raw::F64(bits))) => Ok(Val::Float64(f64::from_bits(*bits))),
            (Wit::Float, Value::Float(number)) if number.is_finite() => Ok(Val::Float64(*number)),
            (Wit::Text, Value::Str(text)) => Ok(Val::String(text.to_string())),
            (Wit::Bytes, Value::Bytes(bytes)) => {
                Ok(Val::List(bytes.iter().copied().map(Val::U8).collect()))
            }
            (Wit::List(item), Value::List(items)) => Ok(Val::List(
                items
                    .iter()
                    .map(|item_value| self.lower(item, item_value))
                    .collect::<Result<_, _>>()?,
            )),
            (Wit::Option(item), Value::Datum(datum)) if datum.data == self.option => {
                match (datum.ctor, datum.fields.as_slice()) {
                    (0, [inner]) => Ok(Val::Option(Some(Box::new(self.lower(item, inner)?)))),
                    (1, []) => Ok(Val::Option(None)),
                    _ => Err(mismatch(ty, value)),
                }
            }
            (Wit::Result(ok, err), Value::Datum(datum)) if datum.data == self.result => {
                let (side, carried) = match (datum.ctor, datum.fields.as_slice()) {
                    (0, [inner]) => (true, (ok.as_ref(), inner)),
                    (1, [inner]) => (false, (err.as_ref(), inner)),
                    _ => return Err(mismatch(ty, value)),
                };
                let payload = if matches!(carried.0, Wit::Unit) {
                    if !matches!(carried.1, Value::Tuple(fields) if fields.is_empty()) {
                        return Err(mismatch(ty, value));
                    }
                    None
                } else {
                    Some(Box::new(self.lower(carried.0, carried.1)?))
                };
                Ok(Val::Result(if side { Ok(payload) } else { Err(payload) }))
            }
            (Wit::Tuple(types), Value::Tuple(fields)) if types.len() == fields.len() => {
                Ok(Val::Tuple(
                    types
                        .iter()
                        .zip(fields.iter())
                        .map(|(item_type, item_value)| self.lower(item_type, item_value))
                        .collect::<Result<_, _>>()?,
                ))
            }
            (Wit::Own(_) | Wit::Borrow(_), _) => Err(ComponentError::Invalid(
                "a resource must be a whole export argument or result",
            )),
            _ => Err(mismatch(ty, value)),
        }
    }

    pub(super) fn lift(self, ty: &Wit, value: Option<Val>) -> Result<Value, ComponentError> {
        let Some(value) = value else {
            return if matches!(ty, Wit::Unit) {
                Ok(Value::unit())
            } else {
                Err(ComponentError::Invalid("component result omitted a value"))
            };
        };
        match (ty, value) {
            (Wit::Unit, Val::Tuple(fields)) if fields.is_empty() => Ok(Value::unit()),
            (Wit::Bool, Val::Bool(flag)) => Ok(Value::Bool(flag)),
            (Wit::Int(IntKind::I8), Val::S8(number)) => {
                Ok(Value::Fixed(Width::I8, i128::from(number)))
            }
            (Wit::Int(IntKind::I16), Val::S16(number)) => {
                Ok(Value::Fixed(Width::I16, i128::from(number)))
            }
            (Wit::Int(IntKind::I32), Val::S32(number)) => {
                Ok(Value::Fixed(Width::I32, i128::from(number)))
            }
            (Wit::Int(IntKind::I64), Val::S64(number)) => Ok(Value::Int(number)),
            (Wit::Int(IntKind::U8), Val::U8(number)) => {
                Ok(Value::Fixed(Width::U8, i128::from(number)))
            }
            (Wit::Int(IntKind::U16), Val::U16(number)) => {
                Ok(Value::Fixed(Width::U16, i128::from(number)))
            }
            (Wit::Int(IntKind::U32), Val::U32(number)) => {
                Ok(Value::Fixed(Width::U32, i128::from(number)))
            }
            (Wit::Int(IntKind::U64), Val::U64(number)) => {
                Ok(Value::Fixed(Width::U64, i128::from(number)))
            }
            (Wit::F32, Val::Float32(number)) => Ok(Value::Raw(Raw::F32(number.to_bits()))),
            (Wit::F64, Val::Float64(number)) => Ok(Value::Raw(Raw::F64(number.to_bits()))),
            (Wit::Float, Val::Float64(number)) if number.is_finite() => Ok(Value::Float(number)),
            (Wit::Text, Val::String(text)) => Ok(Value::str(&text)),
            (Wit::Bytes, Val::List(items)) => {
                let bytes = items
                    .into_iter()
                    .map(|item| match item {
                        Val::U8(byte) => Ok(byte),
                        other => Err(mismatch(ty, &other)),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Value::Bytes(Rc::new(bytes)))
            }
            (Wit::List(item), Val::List(items)) => Ok(Value::List(
                items
                    .into_iter()
                    .map(|item_value| self.lift(item, Some(item_value)))
                    .collect::<Result<_, _>>()?,
            )),
            (Wit::Option(item), Val::Option(inner)) => {
                let (variant, fields) = match inner {
                    Some(inner) => (0, vec![self.lift(item, Some(*inner))?]),
                    None => (1, vec![]),
                };
                Ok(Value::datum(self.option, variant, fields))
            }
            (Wit::Result(ok, err), Val::Result(side)) => {
                let (variant, item, carried) = match side {
                    Ok(carried) => (0, ok.as_ref(), carried),
                    Err(carried) => (1, err.as_ref(), carried),
                };
                let payload = match (item, carried) {
                    (Wit::Unit, None) => Value::unit(),
                    (Wit::Unit, Some(_)) => {
                        return Err(ComponentError::Invalid(
                            "component unit result carried a value",
                        ));
                    }
                    (_, Some(inner)) => self.lift(item, Some(*inner))?,
                    _ => {
                        return Err(ComponentError::Invalid(
                            "component result omitted its payload",
                        ));
                    }
                };
                Ok(Value::datum(self.result, variant, vec![payload]))
            }
            (Wit::Tuple(types), Val::Tuple(fields)) if types.len() == fields.len() => {
                Ok(Value::Tuple(Rc::new(
                    types
                        .iter()
                        .zip(fields)
                        .map(|(item_type, item_value)| self.lift(item_type, Some(item_value)))
                        .collect::<Result<_, _>>()?,
                )))
            }
            (Wit::Own(_) | Wit::Borrow(_), _) => Err(ComponentError::Invalid(
                "a resource must be a whole export argument or result",
            )),
            (ty, value) => Err(mismatch(ty, &value)),
        }
    }
}
