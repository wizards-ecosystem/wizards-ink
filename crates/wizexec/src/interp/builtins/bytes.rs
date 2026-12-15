use crate::interp::value::{Value, WzBytes};
use wizir::builtin::Builtin;
use wizir::bytes::{Encoded, Endian, Operation, decode, encode, width};
use wizir::ids::ModuleId;
use wizir::numeric::{FixedInt, Target};
use wizir::span::Span;

use super::{BuiltinArgs, Host, RawOutcome};

impl BuiltinArgs {
    fn prepare_bytes<E>(
        &mut self,
        additional: usize,
        reserve: impl FnOnce(usize) -> Result<Option<crate::execution::MemoryCharge>, E>,
    ) -> Result<(), E> {
        let Value::Bytes(items) = &mut self.values[0] else {
            unreachable!("a checked Bytes argument")
        };
        items.prepare_write(additional, reserve)
    }
}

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
        let reserve = |bytes| self.reserve(module, span, bytes);
        match kind {
            B::BytesNew => plain(Value::Bytes(WzBytes::try_from_vec(Vec::new(), reserve)?)),
            B::BytesLen => {
                let bytes = args.bytes(0);
                plain(Value::Int(bytes.len() as i64))
            }
            B::BytesGet => {
                let bytes = args.bytes(0);
                let offset = args.int(1);
                let found = usize::try_from(offset)
                    .ok()
                    .and_then(|offset| bytes.as_slice().get(offset).copied());
                plain(self.try_option_value(found.map(Value::byte), reserve)?)
            }
            B::BytesPush => {
                let pushed = args[1].as_byte();
                args.prepare_bytes(1, reserve)?;
                let mut bytes = args.take_first_bytes();
                bytes.extend(&[pushed]);
                Ok((Value::unit(), Some(Value::Bytes(bytes))))
            }
            B::BytesConcat => {
                args.prepare_bytes(args.bytes(1).len(), reserve)?;
                let right = args.pop_bytes();
                let mut left = args.pop_bytes();
                left.extend(right.as_slice());
                plain(Value::Bytes(left))
            }
            B::ListToBytes => {
                let items = args.list(0);
                plain(Value::Bytes(WzBytes::try_from_iter(
                    items.iter().map(|item| item.as_byte()),
                    reserve,
                )?))
            }
            B::BytesNumber(Operation::Read, target, endian) => {
                plain(self.read_number(args, target, endian))
            }
            B::BytesNumber(Operation::Write, target, endian) => {
                self.write_number(args, target, endian, module, span)
            }
            B::BytesNumber(Operation::Push, target, endian) => {
                let encoded = encode(target, endian, bits(&args[1]));
                args.prepare_bytes(encoded.len(), reserve)?;
                let mut bytes = args.take_first_bytes();
                bytes.extend(&encoded);
                Ok((Value::unit(), Some(Value::Bytes(bytes))))
            }
            B::StrEncodeUtf8 => {
                let text = args.text(0);
                plain(Value::Bytes(WzBytes::try_from_slice(
                    text.as_bytes(),
                    reserve,
                )?))
            }
            B::BytesDecodeUtf8 => self.decode_utf8(args, module, span),
            B::FsReadBytes => {
                let path = args.text(0);
                plain(match self.driver().fs_read_bytes(&path.as_ref().into()) {
                    Ok(bytes) => self.ok_value(Value::Bytes(WzBytes::try_from_vec(bytes, |n| {
                        self.reserve(module, span, n)
                    })?)),
                    Err(error) => self.err_value(self.fs_error(&error, path)),
                })
            }
            B::FsWriteBytes => {
                let path = args.text(0);
                let bytes = args.bytes(1);
                plain(
                    match self
                        .driver()
                        .fs_write_bytes(&path.as_ref().into(), bytes.as_slice())
                    {
                        Ok(()) => self.ok_value(Value::unit()),
                        Err(error) => self.err_value(self.fs_error(&error, path)),
                    },
                )
            }
            _ => unreachable!("only a Bytes builtin reaches bytes_builtin"),
        }
    }

    fn read_number(&self, args: &BuiltinArgs, target: Target, endian: Endian) -> Value {
        let bytes = args.bytes(0);
        let offset = args.int(1);
        match window(offset, width(target), bytes.len()) {
            Some(range) => {
                self.some_value(match decode(target, endian, &bytes.as_slice()[range]) {
                    Encoded::Int(value) => Value::integer(value),
                    Encoded::Raw(value) => Value::Raw(value),
                })
            }
            None => self.none_value(),
        }
    }

    fn write_number(
        &self,
        args: &mut BuiltinArgs,
        target: Target,
        endian: Endian,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        let bytes = args.bytes(0);
        let offset = args.int(1);
        let encoded = encode(target, endian, bits(&args[2]));
        let Some(range) = window(offset, encoded.len(), bytes.len()) else {
            let message = format!(
                "write of {} bytes at {offset} is out of bounds (length {})",
                encoded.len(),
                bytes.len()
            );
            return Err(self.panic_at(module, span, message));
        };
        args.prepare_bytes(0, |bytes| self.reserve(module, span, bytes))?;
        let mut bytes = args.take_first_bytes();
        bytes.as_mut_slice()[range].copy_from_slice(&encoded);
        Ok((Value::unit(), Some(Value::Bytes(bytes))))
    }

    fn decode_utf8(&self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let bytes = args.bytes(0);
        let result = match std::str::from_utf8(bytes.as_slice()) {
            Ok(text) => self.ok_value(Value::try_text(text, |n| self.reserve(module, span, n))?),
            Err(error) => {
                let offset = Value::Int(error.valid_up_to() as i64);
                self.err_value(Value::new_struct(self.world().utf8_error, [offset]))
            }
        };
        Ok((result, None))
    }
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

/// The window `[offset, offset + count)`, when `offset` is a position and it fits.
fn window(offset: i64, count: usize, len: usize) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(count)?;
    (end <= len).then_some(start..end)
}
