//! One binding call between Wizzy values and the shape table: the argument checks, the C form of each argument and the Wizzy form of the result ([ADR-0195]).

use std::ffi::CString;

use super::shapes::{Arg, Class, Returns as Reach, Value as Word, call};
use crate::foreign::binding::{Callback, Cross, Function, Returns, Scalar};
use crate::interp::value::{Heap, Value, WzBytes};
use crate::numeric::{FixedInt, FloatKind, RawFloat};

#[derive(Debug)]
pub struct Prepared<'function> {
    function: &'function Function,
    args: Vec<Arg>,
    texts: Vec<CString>,
    regions: Vec<Box<[u8]>>,
    writable: Vec<usize>,
    capacity: Option<usize>,
    callback: Option<(usize, Value)>,
}

/// The address of a text or region already in its final place in `Prepared`, so no later move retags it.
fn pointer(address: *const u8) -> Arg {
    Arg::I(address.expose_provenance() as u64)
}

pub fn prepare<'function>(
    function: &'function Function,
    values: &[Value],
) -> Result<Prepared<'function>, String> {
    if values.len() != function.params.len() {
        return Err(format!(
            "`{}` takes {} arguments, not {}",
            function.name,
            function.params.len(),
            values.len()
        ));
    }
    let mut prepared = Prepared {
        function,
        args: Vec::new(),
        texts: Vec::new(),
        regions: Vec::new(),
        writable: Vec::new(),
        capacity: None,
        callback: None,
    };
    for (index, (cross, value)) in function.params.iter().zip(values).enumerate() {
        let at =
            |message: String| format!("argument {} of `{}`: {message}", index + 1, function.name);
        match (cross, value) {
            (Cross::Scalar(scalar), value) => {
                prepared.args.push(argument(*scalar, value).map_err(at)?);
            }
            (Cross::Text, Value::Str(text)) => {
                let text = CString::new(text.as_str()).map_err(|error| {
                    at(format!(
                        "the String has a NUL at byte {}",
                        error.nul_position()
                    ))
                })?;
                prepared.texts.push(text);
                let text = prepared.texts.last().expect("the text was just stored");
                prepared.args.push(pointer(text.as_ptr().cast()));
            }
            (Cross::View { writable }, Value::Bytes(bytes)) => {
                if *writable {
                    prepared.capacity.get_or_insert(bytes.len());
                    prepared.writable.push(prepared.regions.len());
                }
                prepared.regions.push(bytes.as_slice().into());
                let copy = prepared
                    .regions
                    .last_mut()
                    .expect("the copy was just stored");
                prepared.args.push(pointer(copy.as_mut_ptr()));
                prepared.args.push(Arg::I(copy.len() as u64));
            }
            (Cross::Handle, Value::Int(handle)) if *handle > 0 => {
                prepared.args.push(Arg::I(*handle as u64));
            }
            (Cross::Handle, Value::Int(_)) => {
                return Err(at("the handle is null or closed".to_string()));
            }
            (Cross::Callback(_), Value::Struct { fields, .. })
                if matches!(fields.first(), Some(Value::Fn(_) | Value::Closure(_))) =>
            {
                prepared.callback = Some((prepared.args.len(), fields[0].clone()));
                prepared.args.extend([Arg::I(0), Arg::I(0)]);
            }
            (_, other) => return Err(at(format!("{other:?} is not the declared {cross:?}"))),
        }
    }
    Ok(prepared)
}

impl Prepared<'_> {
    pub fn callable(&self) -> Option<&Value> {
        self.callback.as_ref().map(|(_, callable)| callable)
    }

    /// Calls `code`, with the callback's thunk and context filled in when there is one.
    ///
    /// # Safety
    /// `code` is a function pointer whose C signature is the one this call's function declares.
    pub unsafe fn invoke(
        &mut self,
        code: *const (),
        thunk: Option<(usize, usize)>,
    ) -> Result<Word, String> {
        if let (Some((at, _)), Some((thunk, context))) = (&self.callback, thunk) {
            self.args[*at] = Arg::I(thunk as u64);
            self.args[*at + 1] = Arg::I(context as u64);
        }
        // SAFETY: the caller guarantees the signature, and the classes and return class come from the same contract.
        unsafe { call(code, &self.args, reach(&self.function.returns)) }
            .map_err(|_| format!("`{}` is outside the shape table", self.function.name))
    }

    pub fn finish(self, word: Word) -> Result<Value, String> {
        let bits = match word {
            Word::I(bits) => bits,
            Word::F32(value) => u64::from(value.to_bits()),
            Word::F64(value) => value.to_bits(),
            Word::Void => 0,
        };
        let name = &self.function.name;
        let result = match &self.function.returns {
            Returns::Value(None) => Value::unit(),
            Returns::Value(Some(scalar)) => {
                result(*scalar, word).map_err(|error| format!("result of `{name}`: {error}"))?
            }
            Returns::Status => Value::Int(i64::from(bits as i32)),
            Returns::SizeOrError => {
                let size = bits as i64;
                if let Some(capacity) = self
                    .capacity
                    .filter(|capacity| size >= 0 && size as u64 > *capacity as u64)
                {
                    return Err(format!(
                        "`{name}` reports {size} bytes in a region of {capacity}"
                    ));
                }
                Value::Int(size)
            }
            Returns::Handle if bits == 0 => return Err(format!("`{name}` returned a null handle")),
            Returns::Handle | Returns::NullableHandle => Value::Int(bits as i64),
        };
        if self.writable.is_empty() {
            return Ok(result);
        }
        let mut regions: Vec<Option<Box<[u8]>>> = self.regions.into_iter().map(Some).collect();
        let mut fields = vec![result];
        for at in self.writable {
            let region = regions[at].take().expect("each region is written once");
            fields.push(Value::Bytes(WzBytes::new(region.into_vec())));
        }
        Ok(Value::Tuple(Heap::new(fields)))
    }
}

fn argument(scalar: Scalar, value: &Value) -> Result<Arg, String> {
    Ok(match (scalar, value) {
        (Scalar::Bool, Value::Bool(flag)) => Arg::I(u64::from(*flag)),
        (Scalar::Int(kind), value) => {
            let number = value.as_integer().filter(|number| number.kind() == kind);
            Arg::I(
                number
                    .ok_or_else(|| format!("{value:?} is not an {}", kind.name()))?
                    .word() as u64,
            )
        }
        (Scalar::Float, Value::Float(number)) => Arg::F64(*number),
        (Scalar::F32, Value::Raw(raw)) if raw.kind() == FloatKind::F32 => {
            Arg::F32(f32::from_bits(raw.bits() as u32))
        }
        (Scalar::F64, Value::Raw(raw)) if raw.kind() == FloatKind::F64 => {
            Arg::F64(f64::from_bits(raw.bits()))
        }
        (_, value) => return Err(format!("{value:?} is not the declared {scalar:?}")),
    })
}

fn result(scalar: Scalar, word: Word) -> Result<Value, String> {
    Ok(match (scalar, word) {
        (Scalar::Bool, Word::I(bits)) => Value::Bool(bits & 0xff != 0),
        (Scalar::Int(kind), Word::I(bits)) => {
            Value::integer(FixedInt::wrap(kind, u128::from(bits)))
        }
        (Scalar::Float, Word::F64(number)) if number.is_finite() => Value::Float(number),
        (Scalar::Float, Word::F64(_)) => return Err("a Float is finite".to_string()),
        (Scalar::F32, Word::F32(number)) => Value::Raw(RawFloat::from_f32(number)),
        (Scalar::F64, Word::F64(number)) => Value::Raw(RawFloat::from_f64(number)),
        (scalar, word) => return Err(format!("{word:?} is not the declared {scalar:?}")),
    })
}

fn class(scalar: Scalar) -> Class {
    match scalar {
        Scalar::Bool | Scalar::Int(_) => Class::I,
        Scalar::F32 => Class::F32,
        Scalar::Float | Scalar::F64 => Class::F64,
    }
}

fn reach(returns: &Returns) -> Reach {
    match returns {
        Returns::Value(None) => Reach::Void,
        Returns::Value(Some(scalar)) => scalar_reach(Some(*scalar)),
        _ => Reach::I,
    }
}

fn scalar_reach(scalar: Option<Scalar>) -> Reach {
    match scalar.map(class) {
        None => Reach::Void,
        Some(Class::I) => Reach::I,
        Some(Class::F32) => Reach::F32,
        Some(Class::F64) => Reach::F64,
    }
}

/// The C class of each argument a call makes, in order.
pub fn argument_classes(function: &Function) -> Vec<Class> {
    function
        .params
        .iter()
        .flat_map(|cross| match cross {
            Cross::Scalar(scalar) => vec![class(*scalar)],
            Cross::View { .. } | Cross::Callback(_) => vec![Class::I, Class::I],
            Cross::Text | Cross::Handle => vec![Class::I],
        })
        .collect()
}

pub fn callback_classes(callback: &Callback) -> Vec<Class> {
    callback
        .params
        .iter()
        .map(|scalar| class(*scalar))
        .collect()
}

pub fn callback_reach(callback: &Callback) -> Reach {
    scalar_reach(callback.result)
}

/// What the thunk returns while the callback is failed or refused: the contract's `abort` in the callback's result class.
pub fn callback_abort(callback: &Callback) -> Word {
    match callback.result.map(class) {
        None => Word::Void,
        Some(Class::I) => Word::I(callback.abort as u64),
        Some(Class::F32) => Word::F32(callback.abort as f32),
        Some(Class::F64) => Word::F64(callback.abort as f64),
    }
}

pub fn callback_values(callback: &Callback, args: &[Arg]) -> Result<Vec<Value>, String> {
    callback
        .params
        .iter()
        .zip(args)
        .map(|(scalar, arg)| match (scalar, arg) {
            (Scalar::Bool, Arg::I(bits)) => Ok(Value::Bool(bits & 0xff != 0)),
            (Scalar::Int(kind), Arg::I(bits)) => {
                Ok(Value::integer(FixedInt::wrap(*kind, u128::from(*bits))))
            }
            (Scalar::Float, Arg::F64(number)) if number.is_finite() => Ok(Value::Float(*number)),
            (Scalar::Float, Arg::F64(_)) => {
                Err("the callback was passed a Float that is not finite".to_string())
            }
            (Scalar::F32, Arg::F32(number)) => Ok(Value::Raw(RawFloat::from_f32(*number))),
            (Scalar::F64, Arg::F64(number)) => Ok(Value::Raw(RawFloat::from_f64(*number))),
            (scalar, arg) => Err(format!("the callback was passed {arg:?} for a {scalar:?}")),
        })
        .collect()
}

pub fn callback_word(callback: &Callback, value: &Value) -> Result<Word, String> {
    let Some(scalar) = callback.result else {
        return Ok(Word::Void);
    };
    Ok(match (scalar, value) {
        (Scalar::Bool, Value::Bool(flag)) => Word::I(u64::from(*flag)),
        (Scalar::Int(kind), value) => {
            match value.as_integer().filter(|number| number.kind() == kind) {
                Some(number) => Word::I(number.word() as u64),
                None => {
                    return Err(format!(
                        "the callback returned {value:?}, not an {}",
                        kind.name()
                    ));
                }
            }
        }
        (Scalar::Float, Value::Float(number)) => Word::F64(*number),
        (Scalar::F32, Value::Raw(raw)) if raw.kind() == FloatKind::F32 => {
            Word::F32(f32::from_bits(raw.bits() as u32))
        }
        (Scalar::F64, Value::Raw(raw)) if raw.kind() == FloatKind::F64 => {
            Word::F64(f64::from_bits(raw.bits()))
        }
        (scalar, value) => {
            return Err(format!("the callback returned {value:?}, not a {scalar:?}"));
        }
    })
}
