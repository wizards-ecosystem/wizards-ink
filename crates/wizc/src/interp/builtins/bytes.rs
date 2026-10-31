use crate::bytes::{Encoded, Operation, decode, encode, width};
use crate::check::types::ModuleId;
use crate::check::world::Builtin;
use crate::interp::value::{Heap, Value, WzBytes};
use crate::numeric::FixedInt;
use crate::span::Span;

use super::{BuiltinArgs, Host, RawOutcome};

impl dyn Host + '_ {
    pub(super) fn bytes_builtin(
        &mut self,
        kind: Builtin,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        use Builtin as B;

        let plain = |value: Value| Ok((value, None));
        match kind {
            B::BytesNew => plain(Value::Bytes(WzBytes::new(Vec::new()))),
            B::BytesLen => {
                let Value::Bytes(bytes) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(bytes.len() as i64))
            }
            B::BytesGet => {
                let (Value::Bytes(bytes), Value::Int(at)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let found = usize::try_from(*at)
                    .ok()
                    .and_then(|at| bytes.as_slice().get(at).copied());
                plain(match found {
                    Some(found) => self.some_value(Value::byte(found)),
                    None => self.builtin_none(),
                })
            }
            B::BytesPush => {
                let pushed = args[1].as_byte();
                let Value::Bytes(mut bytes) = args.swap_remove(0) else {
                    unreachable!()
                };
                bytes.extend(&[pushed]);
                Ok((Value::unit(), Some(Value::Bytes(bytes))))
            }
            B::BytesConcat => {
                let Value::Bytes(right) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let Value::Bytes(mut left) = args.pop().expect("arg") else {
                    unreachable!()
                };
                left.extend(right.as_slice());
                plain(Value::Bytes(left))
            }
            B::ListToBytes => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Bytes(WzBytes::new(
                    items.iter().map(Value::as_byte).collect(),
                )))
            }
            B::BytesNumber(Operation::Read, target, endian) => {
                let (Value::Bytes(bytes), Value::Int(at)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(match window(*at, width(target), bytes.len()) {
                    Some(range) => {
                        self.some_value(match decode(target, endian, &bytes.as_slice()[range]) {
                            Encoded::Int(value) => Value::integer(value),
                            Encoded::Raw(value) => Value::Raw(value),
                        })
                    }
                    None => self.builtin_none(),
                })
            }
            B::BytesNumber(Operation::Write, target, endian) => {
                let (Value::Bytes(bytes), Value::Int(at)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let encoded = encode(target, endian, bits(&args[2]));
                let Some(range) = window(*at, encoded.len(), bytes.len()) else {
                    let message = format!(
                        "write of {} bytes at {at} is out of bounds (length {})",
                        encoded.len(),
                        bytes.len()
                    );
                    return Err(self.panic_at(module, span, message));
                };
                let Value::Bytes(mut bytes) = args.swap_remove(0) else {
                    unreachable!()
                };
                bytes.as_mut_slice()[range].copy_from_slice(&encoded);
                Ok((Value::unit(), Some(Value::Bytes(bytes))))
            }
            B::BytesNumber(Operation::Push, target, endian) => {
                let encoded = encode(target, endian, bits(&args[1]));
                let Value::Bytes(mut bytes) = args.swap_remove(0) else {
                    unreachable!()
                };
                bytes.extend(&encoded);
                Ok((Value::unit(), Some(Value::Bytes(bytes))))
            }
            B::StrEncodeUtf8 => {
                let Value::Str(text) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Bytes(WzBytes::new(text.as_bytes().to_vec())))
            }
            B::BytesDecodeUtf8 => {
                let Value::Bytes(bytes) = &args[0] else {
                    unreachable!()
                };
                plain(match std::str::from_utf8(bytes.as_slice()) {
                    Ok(text) => self.ok_value(Value::str(text)),
                    Err(error) => {
                        let at = Value::Int(error.valid_up_to() as i64);
                        self.err_value(Value::Struct {
                            id: self.world().utf8_error,
                            fields: Heap::new(vec![at]),
                        })
                    }
                })
            }
            B::FsReadBytes => {
                let Value::Str(path) = &args[0] else {
                    unreachable!()
                };
                plain(match self.driver().fs_read_bytes(path.as_ref()) {
                    Ok(bytes) => self.ok_value(Value::Bytes(WzBytes::new(bytes))),
                    Err(error) => self.err_value(self.fs_error(&error, path)),
                })
            }
            B::FsWriteBytes => {
                let (Value::Str(path), Value::Bytes(bytes)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(
                    match self
                        .driver()
                        .fs_write_bytes(path.as_ref(), bytes.as_slice())
                    {
                        Ok(()) => self.ok_value(Value::unit()),
                        Err(error) => self.err_value(self.fs_error(&error, path)),
                    },
                )
            }
            _ => unreachable!("only a Bytes builtin reaches bytes_builtin"),
        }
    }
}

/// The window `[at, at + count)`, when `at` is a position and it fits.
fn window(at: i64, count: usize, len: usize) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(at).ok()?;
    let end = start.checked_add(count)?;
    (end <= len).then_some(start..end)
}

/// The two's-complement or IEEE pattern of an encoded number.
fn bits(value: &Value) -> u128 {
    match value {
        Value::Int(value) => FixedInt::from_i64(*value).bits(),
        Value::Fixed(value) => value.bits(),
        Value::Raw(value) => u128::from(value.bits()),
        _ => unreachable!("an encoded number survived checking"),
    }
}
