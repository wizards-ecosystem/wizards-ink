use crate::check::types::ModuleId;
use crate::check::world::{CapOp, SECRETS_SOURCE};
use crate::interp::value::{Heap, Value, WzBytes, ZeroedBytes, compare_secrets};
use crate::span::Span;

use super::{BuiltinArgs, Host, RawOutcome};

const MAX_DRAW: i64 = 1 << 20;
const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn contents(value: &Value) -> &[u8] {
    let Value::Secret(secret) = value else {
        unreachable!("a checked Secret argument")
    };
    secret.as_slice()
}

/// RFC 4648 section 5 without padding.
fn base64_url(bytes: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (index, byte)| {
            word | u32::from(*byte) << (16 - 8 * index)
        });
        for sextet in 0..=chunk.len() {
            text.push(URL_SAFE[(word >> (18 - 6 * sextet) & 0x3f) as usize]);
        }
    }
    text
}

impl dyn Host + '_ {
    pub(super) fn secrets_builtin(
        &mut self,
        op: CapOp,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        use CapOp as C;
        let plain = |value: Value| Ok((value, None));
        match op {
            C::SecretsSource => {
                self.minted_from_root("secrets.Source", "secrets", None, "secrets.source");
                plain(Value::Struct {
                    id: SECRETS_SOURCE,
                    fields: Heap::new(Vec::new()),
                })
            }
            C::SecretToken { source } => {
                let drawn = self.draw(args.int(usize::from(source)), "token", module, span)?;
                plain(Value::secret(base64_url(drawn.as_slice())))
            }
            C::SecretBytes { source } => {
                let drawn = self.draw(args.int(usize::from(source)), "bytes", module, span)?;
                plain(Value::secret(drawn.as_slice().to_vec()))
            }
            C::SecretInt { source } => {
                let first = usize::from(source);
                self.secret_between(args.int(first), args.int(first + 1), module, span)
            }
            C::SecretWrap => {
                let text = args.text(0).as_str();
                self.capability_state().remember_text(text);
                plain(Value::secret(text.as_bytes().to_vec()))
            }
            C::SecretWrapBytes => plain(Value::secret(args.bytes(0).as_slice().to_vec())),
            C::SecretEqual => plain(Value::Bool(
                compare_secrets(contents(&args[0]), contents(&args[1])).0,
            )),
            C::SecretExpose => match std::str::from_utf8(contents(&args[0])) {
                Ok(text) => {
                    self.capability_state().remember_text(text);
                    plain(self.ok_value(Value::str(text)))
                }
                Err(error) => plain(self.err_value(Value::Struct {
                    id: self.world().utf8_error,
                    fields: Heap::new(vec![Value::Int(error.valid_up_to() as i64)]),
                })),
            },
            C::SecretExposeBytes => plain(Value::Bytes(WzBytes::new(contents(&args[0]).to_vec()))),
            _ => unreachable!("a secrets operation"),
        }
    }

    fn draw(
        &mut self,
        count: i64,
        what: &str,
        module: ModuleId,
        span: Span,
    ) -> Result<ZeroedBytes, Box<crate::interp::Panic>> {
        if !(0..=MAX_DRAW).contains(&count) {
            return Err(self.panic_at(
                module,
                span,
                format!("secrets.{what} needs 0 <= bytes <= {MAX_DRAW}, got {count}"),
            ));
        }
        match self.driver().secret_bytes(count as usize) {
            Ok(bytes) => Ok(ZeroedBytes::new(bytes)),
            Err(error) => Err(self.panic_at(
                module,
                span,
                format!("secrets.{what} could not draw from the host: {error}"),
            )),
        }
    }

    /// Rejection sampling over whole 64-bit draws, so no residue of the range is likelier than another.
    fn secret_between(&mut self, low: i64, high: i64, module: ModuleId, span: Span) -> RawOutcome {
        if low > high {
            return Err(self.panic_at(
                module,
                span,
                format!("secrets.int needs low <= high, got {low} and {high}"),
            ));
        }
        let width = (i128::from(high) - i128::from(low) + 1) as u128;
        let space = 1u128 << 64;
        let accepted = space - space % width;
        loop {
            let drawn = self.draw(8, "int", module, span)?;
            let word = u128::from(u64::from_le_bytes(
                drawn.as_slice().try_into().expect("eight bytes were drawn"),
            ));
            if word < accepted {
                let value = i128::from(low) + (word % width) as i128;
                return Ok((Value::Int(value as i64), None));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::base64_url;

    #[test]
    fn base64_url_matches_rfc_4648_without_padding() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg"),
            (b"fooba", "Zm9vYmE"),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xff], "-_8"),
        ] {
            assert_eq!(base64_url(bytes), text.as_bytes());
        }
    }
}
