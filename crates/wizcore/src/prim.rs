use std::cmp::Ordering;
use std::rc::Rc;

use crate::machine::{Driver, HostError, HostErrorKind};
use crate::rule::Rule;
use crate::term::{
    Access, Align, BinOp, Encoding, Endian, Family, Format, IntOp, Mint, Prim, Program, Radix, UnOp,
};
use crate::value::{Capability, Raw, RawWidth, Value, Width, compare, display, domain_name, equal};

/// What a primitive step reaches outside the store: the program it shows values by and the driver, and whether
/// the step made a `[P-DRIVER]` request.
pub(crate) struct Host<'run> {
    program: &'run Program,
    driver: &'run mut dyn Driver,
    stdout: &'run mut Vec<u8>,
    stderr: &'run mut String,
    remembered: &'run mut Vec<String>,
    requested: bool,
}

impl<'run> Host<'run> {
    pub(crate) fn new(
        program: &'run Program,
        driver: &'run mut dyn Driver,
        stdout: &'run mut Vec<u8>,
        stderr: &'run mut String,
        remembered: &'run mut Vec<String>,
    ) -> Self {
        Self {
            program,
            driver,
            stdout,
            stderr,
            remembered,
            requested: false,
        }
    }

    pub(crate) fn requested(&self) -> bool {
        self.requested
    }

    fn driver(&mut self) -> &mut dyn Driver {
        self.requested = true;
        &mut *self.driver
    }
}

/// A primitive's outcome. `inout` holds the new value of each `inout` parameter in order; `rest` holds
/// the argument remainders the call still owns, in parameter order, which its cleanup closes. A failed
/// primitive hands its `inout` arguments back unchanged, first in `rest`.
pub(crate) enum Outcome {
    Done {
        value: Value,
        inout: Vec<Value>,
        rest: Vec<Value>,
    },
    Failed {
        fail: Fail,
        rest: Vec<Value>,
    },
    /// The law gives this step no result: the machine stops on it as a law-text finding.
    Undefined(&'static str),
}

pub(crate) enum Fail {
    Panic(String),
    Exit(u8),
}

pub(crate) fn rule(prim: Prim) -> Rule {
    match prim {
        Prim::Print
        | Prim::Eprint
        | Prim::Write
        | Prim::Exit
        | Prim::Args
        | Prim::EnvVar
        | Prim::FsRead
        | Prim::FsWrite
        | Prim::FsExists
        | Prim::FsList
        | Prim::ReadLine
        | Prim::ReadBytes
        | Prim::WriteBytes
        | Prim::Flush
        | Prim::Monotonic
        | Prim::RandomInt => Rule::PHost,
        Prim::Mint(_)
        | Prim::Through(_)
        | Prim::EnvOnly
        | Prim::EnvGet
        | Prim::EnvNames
        | Prim::Delegate(_)
        | Prim::Receive => Rule::PCap,
        Prim::BytesNew
        | Prim::BytesLen
        | Prim::BytesGet
        | Prim::BytesPush
        | Prim::BytesConcat
        | Prim::ListToBytes
        | Prim::EncodeUtf8
        | Prim::DecodeUtf8
        | Prim::StrByteSlice
        | Prim::Number(..) => Rule::PBytes,
        Prim::SecretWrap
        | Prim::SecretWrapBytes
        | Prim::SecretEqual
        | Prim::SecretExpose
        | Prim::SecretExposeBytes => Rule::PSecret,
        Prim::ChanNew => Rule::RChannel,
        Prim::ChanSend => Rule::RSend,
        Prim::ChanReceive => Rule::RReceive,
        Prim::ChanClose => Rule::RCloseChannel,
        Prim::TaskJoin => Rule::RJoin,
        Prim::TaskCancel => Rule::RCancelTask,
        Prim::FaultKind
        | Prim::FaultMessage
        | Prim::FaultSummary
        | Prim::FaultReport
        | Prim::FaultSite
        | Prim::FaultRestarts
        | Prim::FaultSuppressed
        | Prim::FaultPropagate => Rule::RDomainFail,
        _ => Rule::PPure,
    }
}

fn done(value: Value) -> Outcome {
    Outcome::Done {
        value,
        inout: Vec::new(),
        rest: Vec::new(),
    }
}

fn panic(message: String) -> Outcome {
    Outcome::Failed {
        fail: Fail::Panic(message),
        rest: Vec::new(),
    }
}

fn some(program: &Program, value: Value) -> Value {
    Value::datum(program.option, 0, vec![value])
}

fn option(program: &Program, value: Option<Value>) -> Value {
    match value {
        Some(value) => some(program, value),
        None => Value::datum(program.option, 1, Vec::new()),
    }
}

fn text(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => "",
    }
}

fn int(value: &Value) -> i64 {
    match value {
        Value::Int(value) => *value,
        _ => 0,
    }
}

fn list(value: Value) -> Vec<Value> {
    match value {
        Value::List(items) => Rc::unwrap_or_clone(items),
        _ => Vec::new(),
    }
}

fn octets(value: &Value) -> &[u8] {
    match value {
        Value::Bytes(octets) => octets,
        _ => &[],
    }
}

fn byte(value: &Value) -> Option<u8> {
    match value {
        Value::Fixed(_, octet) => u8::try_from(*octet).ok(),
        _ => None,
    }
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::List(items) => items,
        _ => &[],
    }
}

fn members(value: Value) -> Vec<Value> {
    match value {
        Value::List(items) | Value::Set(items) | Value::Deque(items) | Value::Heap(items) => {
            Rc::unwrap_or_clone(items)
        }
        _ => Vec::new(),
    }
}

fn entries(value: Value) -> Vec<(Value, Value)> {
    match value {
        Value::Map(entries) => Rc::unwrap_or_clone(entries),
        _ => Vec::new(),
    }
}

fn entries_of(value: &Value) -> &[(Value, Value)] {
    match value {
        Value::Map(entries) => entries,
        _ => &[],
    }
}

fn members_of(value: &Value) -> &[Value] {
    match value {
        Value::Set(items) | Value::Deque(items) | Value::Heap(items) => items,
        _ => &[],
    }
}

fn written(value: Value) -> Outcome {
    Outcome::Done {
        value: Value::unit(),
        inout: vec![value],
        rest: Vec::new(),
    }
}

fn answered(value: Value, inout: Value) -> Outcome {
    Outcome::Done {
        value,
        inout: vec![inout],
        rest: Vec::new(),
    }
}

/// `[P-HOST]`: a standard output or error request that fails panics with spec/03's message for its stream, which
/// names no host message, and one that succeeds extends the stream.
fn emitted(delivered: bool, failed: &str, extend: impl FnOnce()) -> Outcome {
    if delivered {
        extend();
        done(Value::unit())
    } else {
        panic(failed.to_string())
    }
}

const STDOUT_FAILED: &str = "write to standard output failed";
const STDIN_FAILED: &str = "read from standard input failed";

/// `[P-HOST]`'s `stdin`: one line's octets lose one CR/LF ending, and are text if they are UTF-8 and a `Utf8Error` otherwise.
fn line(program: &Program, read: Result<Option<Vec<u8>>, HostError>) -> Outcome {
    let mut octets = match read {
        Ok(None) => return done(Value::datum(program.result, 0, vec![option(program, None)])),
        Ok(Some(octets)) => octets,
        Err(_) => return panic(STDIN_FAILED.to_string()),
    };
    if octets.last() == Some(&b'\n') {
        octets.pop();
        if octets.last() == Some(&b'\r') {
            octets.pop();
        }
    }
    done(match String::from_utf8(octets) {
        Ok(text) => Value::datum(
            program.result,
            0,
            vec![option(program, Some(Value::str(&text)))],
        ),
        Err(error) => {
            let at = Value::Int(error.utf8_error().valid_up_to() as i64);
            let error = Value::datum(program.utf8_error, 0, vec![at]);
            Value::datum(program.result, 1, vec![error])
        }
    })
}

/// `byte_slice(range)` of spec/08 in UTF-8 bytes: outside the text it panics as a slice does, and a bound inside a
/// character panics with spec/03's `byte_slice` message.
fn byte_slice(whole: &str, range: &Value) -> Outcome {
    let Value::Datum(range) = range else {
        return Outcome::Undefined("a byte slice by something other than a range");
    };
    let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
        (&range.fields[0], &range.fields[1], &range.fields[2])
    else {
        return Outcome::Undefined("a byte slice by a malformed range");
    };
    match selection(*start, *end, *inclusive, whole.len()) {
        Some((from, to)) => match whole.get(from..to) {
            Some(part) => done(Value::str(part)),
            None => panic(format!(
                "byte_slice {} splits a character",
                shown_range(*start, *end, *inclusive)
            )),
        },
        None => panic(slice_outside(*start, *end, *inclusive, whole.len())),
    }
}

/// `[P-HOST]`'s filesystem result: `NotFound`, `PermissionDenied` and `Unsupported` carry the requested path,
/// `Other` carries `"{path}: {host-message}"`.
fn fs_result(program: &Program, path: &str, reply: Result<Value, HostError>) -> Outcome {
    match reply {
        Ok(value) => done(Value::datum(program.result, 0, vec![value])),
        Err(error) => {
            let (variant, payload) = match error.kind {
                HostErrorKind::NotFound => ("NotFound", path.to_string()),
                HostErrorKind::PermissionDenied => ("PermissionDenied", path.to_string()),
                HostErrorKind::Unsupported => ("Unsupported", path.to_string()),
                HostErrorKind::Other => ("Other", format!("{path}: {}", error.message)),
            };
            let Some(ctor) = program.data[program.fs_error as usize]
                .ctors
                .iter()
                .position(|ctor| &*ctor.name == variant)
            else {
                return panic(format!("the program's fs.Error has no variant {variant}"));
            };
            let error = Value::datum(program.fs_error, ctor as u32, vec![Value::str(&payload)]);
            done(Value::datum(program.result, 1, vec![error]))
        }
    }
}

/// The constructor index and payload of an `Option` or `Result` value.
fn variant(value: Value) -> (u32, Option<Value>) {
    match value {
        Value::Datum(datum) => {
            let datum = Rc::unwrap_or_clone(datum);
            (datum.ctor, datum.fields.into_iter().next())
        }
        _ => (u32::MAX, None),
    }
}

/// `[P-PURE]` and `[P-HOST]`: one primitive step on argument values in parameter order.
#[expect(clippy::too_many_lines, reason = "one arm per primitive")]
pub(crate) fn apply(host: &mut Host<'_>, prim: Prim, args: Vec<Value>) -> Outcome {
    let program = host.program;
    let mut args = args.into_iter();
    let mut next = || args.next().unwrap_or(Value::Hole);
    match prim {
        Prim::Print => {
            let line = format!("{}\n", text(&next()));
            emitted(
                host.driver().stdout(line.as_bytes()).is_ok(),
                STDOUT_FAILED,
                || {
                    host.stdout.extend_from_slice(line.as_bytes());
                },
            )
        }
        Prim::Write => {
            let value = next();
            let octets = text(&value).as_bytes();
            emitted(host.driver().stdout(octets).is_ok(), STDOUT_FAILED, || {
                host.stdout.extend_from_slice(octets);
            })
        }
        Prim::Eprint => {
            let value = next();
            let shown = text(&value);
            emitted(
                host.driver().stderr(shown).is_ok(),
                "write to standard error failed",
                || host.stderr.push_str(shown),
            )
        }
        Prim::Panic => panic(text(&next()).to_string()),
        Prim::Exit => {
            let code = int(&next());
            match u8::try_from(code) {
                Ok(code) => {
                    host.driver().exit(code);
                    Outcome::Failed {
                        fail: Fail::Exit(code),
                        rest: Vec::new(),
                    }
                }
                Err(_) => panic(format!("invalid exit code {code}")),
            }
        }
        Prim::Args => done(Value::List(Rc::new(
            host.driver()
                .args()
                .iter()
                .map(|arg| Value::str(arg))
                .collect(),
        ))),
        Prim::EnvVar => {
            let name = next();
            let found = host
                .driver()
                .env_var(text(&name))
                .map(|found| Value::str(&found));
            done(option(program, found))
        }
        Prim::FsRead => {
            let path = next();
            let path = text(&path);
            let reply = host.driver().fs_read(path).map(|read| Value::str(&read));
            fs_result(program, path, reply)
        }
        Prim::FsWrite => {
            let (path, written) = (next(), next());
            let path = text(&path);
            let reply = host
                .driver()
                .fs_write(path, text(&written))
                .map(|()| Value::unit());
            fs_result(program, path, reply)
        }
        Prim::FsExists => done(Value::Bool(host.driver().fs_exists(text(&next())))),
        Prim::FsList => {
            let path = next();
            let path = text(&path);
            let reply = host.driver().fs_list(path).map(|mut names| {
                names.sort();
                Value::List(Rc::new(names.iter().map(|name| Value::str(name)).collect()))
            });
            fs_result(program, path, reply)
        }

        Prim::Show(format) => done(Value::str(&show(program, &next(), format))),
        Prim::Concat => {
            let mut joined = String::new();
            for part in args {
                joined.push_str(text(&part));
            }
            done(Value::str(&joined))
        }
        Prim::Integer(family, op) => {
            let left = next();
            let right = next();
            family_op(program, family, op, &left, &right)
        }
        Prim::Convert(target, checked) => {
            let source = next();
            if let Value::Float(float) = source {
                let truncated = float.trunc();
                let inside = truncated >= lowest(target) as f64
                    && truncated < highest(target) as f64 + 1.0
                    && fits(target, truncated as i128);
                return match (inside, checked) {
                    (true, false) => done(Value::of_integer(target, truncated as i128)),
                    (true, true) => {
                        done(some(program, Value::of_integer(target, truncated as i128)))
                    }
                    (false, true) => done(option(program, None)),
                    (false, false) => panic(format!(
                        "Float value {float:?} does not fit in {}",
                        domain_name(target)
                    )),
                };
            }
            let Some((width, value)) = source.integer() else {
                return panic("a conversion of no integer".to_string());
            };
            if fits(target, value) {
                let converted = Value::of_integer(target, value);
                done(if checked {
                    some(program, converted)
                } else {
                    converted
                })
            } else if checked {
                done(option(program, None))
            } else {
                panic(format!(
                    "{} value {value} does not fit in {}",
                    domain_name(width),
                    domain_name(target)
                ))
            }
        }
        Prim::ToFloat(checked) => match next() {
            Value::Raw(raw) => {
                let value = raw.value();
                match (value.is_finite(), checked) {
                    (true, false) => done(Value::Float(value)),
                    (true, true) => done(some(program, Value::Float(value))),
                    (false, true) => done(option(program, None)),
                    (false, false) => {
                        let mut shown = String::new();
                        crate::value::debug(program, &Value::Raw(raw), &mut shown);
                        panic(format!(
                            "{} value {shown} does not fit in Float",
                            raw_name(raw.width())
                        ))
                    }
                }
            }
            other => match other.integer() {
                Some((_, value)) => done(Value::Float(value as f64)),
                None => panic("a conversion of no integer".to_string()),
            },
        },
        Prim::ToRaw(width) => match next() {
            Value::Float(value) => done(Value::Raw(Raw::of(width, value))),
            Value::Raw(raw) => done(Value::Raw(Raw::of(width, raw.value()))),
            _ => Outcome::Undefined("a raw conversion of no float"),
        },
        Prim::ToBits => match next() {
            Value::Raw(Raw::F32(bits)) => done(Value::Fixed(Width::U32, i128::from(bits))),
            Value::Raw(Raw::F64(bits)) => done(Value::Fixed(Width::U64, i128::from(bits))),
            _ => Outcome::Undefined("to_bits of no raw float"),
        },
        Prim::FromBits => match next() {
            Value::Fixed(Width::U32, bits) => done(Value::Raw(Raw::F32(bits as u32))),
            Value::Fixed(Width::U64, bits) => done(Value::Raw(Raw::F64(bits as u64))),
            _ => Outcome::Undefined("from_bits of no Uint32 or Uint64"),
        },
        Prim::TotalKey => match next() {
            Value::Raw(Raw::F32(bits)) => {
                let key = bits as i32;
                let key = if key < 0 { key ^ i32::MAX } else { key };
                done(Value::Fixed(Width::I32, i128::from(key)))
            }
            Value::Raw(Raw::F64(bits)) => {
                let key = bits as i64;
                done(Value::Int(if key < 0 { key ^ i64::MAX } else { key }))
            }
            _ => Outcome::Undefined("total_key of no raw float"),
        },
        Prim::CheckedFloat(op) => {
            let (Value::Float(a), Value::Float(b)) = (next(), next()) else {
                return Outcome::Undefined("a checked Float operation on no Float");
            };
            let answer = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div if b != 0.0 => a / b,
                BinOp::Rem if b != 0.0 => a % b,
                _ => f64::NAN,
            };
            done(option(
                program,
                answer.is_finite().then_some(Value::Float(answer)),
            ))
        }
        Prim::CheckedSqrt => {
            let Value::Float(value) = next() else {
                return Outcome::Undefined("a square root of no Float");
            };
            let root = value.sqrt();
            done(option(
                program,
                root.is_finite().then_some(Value::Float(root)),
            ))
        }
        Prim::ParseFloat | Prim::ParseFloat32 => {
            let whole = next();
            let parsed = if prim == Prim::ParseFloat {
                text(&whole)
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .map(Value::Float)
            } else {
                text(&whole)
                    .parse::<f32>()
                    .ok()
                    .map(|value| Value::Raw(Raw::F32(value.to_bits())))
            };
            done(match parsed {
                Some(value) => Value::datum(program.result, 0, vec![value]),
                None => Value::datum(
                    program.result,
                    1,
                    vec![Value::datum(program.parse_error, 0, vec![whole])],
                ),
            })
        }
        Prim::Number(access, encoding, endian) => {
            let data = next();
            let length = octets(&data).len();
            let size = encoded_width(encoding);
            match access {
                Access::Read => {
                    let at = int(&next());
                    let found = window(at, size, length)
                        .map(|(from, to)| decoded(encoding, endian, &octets(&data)[from..to]));
                    done(option(program, found))
                }
                Access::Write => {
                    let at = int(&next());
                    let Some(encoded) = encoded(encoding, endian, &next()) else {
                        return Outcome::Undefined("a write of a value of no number domain");
                    };
                    let Some((from, to)) = window(at, size, length) else {
                        return Outcome::Failed {
                            fail: Fail::Panic(format!(
                                "write of {size} bytes at {at} is out of bounds (length {length})"
                            )),
                            rest: vec![data],
                        };
                    };
                    let mut octets = octets(&data).to_vec();
                    octets[from..to].copy_from_slice(&encoded);
                    written(Value::Bytes(Rc::new(octets)))
                }
                Access::Push => {
                    let Some(encoded) = encoded(encoding, endian, &next()) else {
                        return Outcome::Undefined("a push of a value of no number domain");
                    };
                    let mut octets = octets(&data).to_vec();
                    octets.extend_from_slice(&encoded);
                    written(Value::Bytes(Rc::new(octets)))
                }
            }
        }
        Prim::Sqrt => {
            let Value::Float(float) = next() else {
                return panic("a square root of no Float".to_string());
            };
            let root = float.sqrt();
            if root.is_finite() {
                done(Value::Float(root))
            } else {
                panic(format!("sqrt has no real result for {float:?}"))
            }
        }
        Prim::Abs => {
            let source = next();
            if let Value::Float(float) = source {
                return done(Value::Float(float.abs()));
            }
            let Some((width, value)) = source.integer() else {
                return panic("an absolute value of no integer".to_string());
            };
            match value.checked_abs().filter(|value| fits(width, *value)) {
                Some(value) => done(Value::of_integer(width, value)),
                None => panic(format!("{} overflow in `abs`", domain_name(width))),
            }
        }
        Prim::Min | Prim::Max => {
            let (left, right) = (next(), next());
            let order = compare(program, &left, &right);
            let first = match order {
                Ordering::Greater => prim == Prim::Max,
                Ordering::Less => prim == Prim::Min,
                Ordering::Equal => true,
            };
            done(if first { left } else { right })
        }
        Prim::CountOnes => {
            let Some((width, value)) = next().integer() else {
                return panic("a count of no integer".to_string());
            };
            done(Value::Int(i64::from(pattern(width, value).count_ones())))
        }
        Prim::ListNew => done(Value::List(Rc::new(Vec::new()))),
        Prim::ListPush => {
            let mut items = list(next());
            items.push(next());
            Outcome::Done {
                value: Value::unit(),
                inout: vec![Value::List(Rc::new(items))],
                rest: Vec::new(),
            }
        }
        Prim::ListPop => {
            let mut items = list(next());
            let popped = items.pop();
            Outcome::Done {
                value: option(program, popped),
                inout: vec![Value::List(Rc::new(items))],
                rest: Vec::new(),
            }
        }
        Prim::ListLen => done(Value::Int(items(&next()).len() as i64)),
        Prim::ListContains => {
            let (xs, wanted) = (next(), next());
            done(Value::Bool(
                items(&xs).iter().any(|item| equal(item, &wanted)),
            ))
        }
        Prim::ListSwap => {
            let xs = next();
            let (first, second) = (int(&next()), int(&next()));
            let len = items(&xs).len();
            let valid = |at: i64| usize::try_from(at).ok().filter(|at| *at < len);
            match (valid(first), valid(second)) {
                (Some(left), Some(right)) => {
                    let mut items = list(xs);
                    items.swap(left, right);
                    Outcome::Done {
                        value: Value::unit(),
                        inout: vec![Value::List(Rc::new(items))],
                        rest: Vec::new(),
                    }
                }
                _ => Outcome::Failed {
                    fail: Fail::Panic(format!(
                        "swap({first}, {second}) is out of bounds (length {len})"
                    )),
                    rest: vec![xs],
                },
            }
        }
        Prim::ListSort => {
            let mut items = list(next());
            items.sort_by(|left, right| compare(program, left, right));
            Outcome::Done {
                value: Value::unit(),
                inout: vec![Value::List(Rc::new(items))],
                rest: Vec::new(),
            }
        }
        Prim::ListSorted => {
            let mut items = list(next());
            items.sort_by(|left, right| compare(program, left, right));
            done(Value::List(Rc::new(items)))
        }
        Prim::ReadLine => line(program, host.driver().stdin_line()),
        Prim::WriteBytes => {
            let value = next();
            let written = octets(&value);
            emitted(host.driver().stdout(written).is_ok(), STDOUT_FAILED, || {
                host.stdout.extend_from_slice(written);
            })
        }
        Prim::Flush => emitted(host.driver().flush().is_ok(), STDOUT_FAILED, || {}),
        Prim::Monotonic => done(Value::Int(host.driver().monotonic())),
        Prim::RandomInt => {
            let (low, high) = (int(&next()), int(&next()));
            if low > high {
                return panic(format!(
                    "random.int({low}, {high}) has its low bound above its high bound"
                ));
            }
            let span = i128::from(high) - i128::from(low) + 1;
            let drawn = i128::from(low) + i128::from(host.driver().entropy()) % span;
            done(Value::Int(drawn as i64))
        }
        Prim::Mint(mint) => match (mint, next()) {
            (Mint::Vars, Value::Capability(Capability::Root(effects))) => {
                let seen = if effects.iter().any(|effect| effect == "env") {
                    None
                } else {
                    Some(Rc::default())
                };
                done(Value::Capability(Capability::Vars(seen)))
            }
            (Mint::Console, Value::Capability(Capability::Root(_))) => {
                done(Value::Capability(Capability::Console))
            }
            (Mint::Clock, Value::Capability(Capability::Root(_))) => {
                done(Value::Capability(Capability::Clock))
            }
            (Mint::Source, Value::Capability(Capability::Root(_))) => {
                done(Value::Capability(Capability::Source))
            }
            _ => Outcome::Undefined("a capability narrowed from no root"),
        },
        Prim::EnvOnly => {
            let Value::Capability(Capability::Vars(seen)) = next() else {
                return Outcome::Undefined("env.only of no env.Vars");
            };
            let asked = list(next());
            let kept = asked
                .iter()
                .map(text)
                .filter(|name| seen.as_ref().is_none_or(|seen| seen.contains(*name)))
                .map(str::to_string)
                .collect();
            done(Value::Capability(Capability::Vars(Some(Rc::new(kept)))))
        }
        Prim::EnvGet => {
            let Value::Capability(Capability::Vars(seen)) = next() else {
                return Outcome::Undefined("env.get of no env.Vars");
            };
            let value = next();
            let name = text(&value);
            let found = if seen.is_none_or(|seen| seen.contains(name)) {
                host.driver().env_var(name).map(|found| Value::str(&found))
            } else {
                None
            };
            done(option(program, found))
        }
        Prim::EnvNames => {
            let Value::Capability(Capability::Vars(seen)) = next() else {
                return Outcome::Undefined("env.names of no env.Vars");
            };
            let admits = |name: &str| seen.as_ref().is_none_or(|seen| seen.contains(name));
            let mut names = host.driver().env_names(&admits);
            names.sort();
            done(Value::List(Rc::new(
                names.iter().map(|name| Value::str(name)).collect(),
            )))
        }
        Prim::SecretWrap => {
            let wrapped = next();
            remember(host.remembered, text(&wrapped));
            done(Value::Secret(Rc::new(text(&wrapped).as_bytes().to_vec())))
        }
        Prim::SecretWrapBytes => done(Value::Secret(Rc::new(octets(&next()).to_vec()))),
        Prim::SecretEqual => {
            let (left, right) = (next(), next());
            done(Value::Bool(sealed(&left) == sealed(&right)))
        }
        Prim::SecretExpose => {
            let secret = next();
            done(match std::str::from_utf8(sealed(&secret)) {
                Ok(exposed) => {
                    remember(host.remembered, exposed);
                    Value::datum(program.result, 0, vec![Value::str(exposed)])
                }
                Err(error) => {
                    let at = Value::Int(error.valid_up_to() as i64);
                    let error = Value::datum(program.utf8_error, 0, vec![at]);
                    Value::datum(program.result, 1, vec![error])
                }
            })
        }
        Prim::SecretExposeBytes => done(Value::Bytes(Rc::new(sealed(&next()).to_vec()))),
        Prim::Delegate(delegated) => done(Value::datum(delegated, 0, vec![next()])),
        Prim::Receive => match next() {
            Value::Datum(datum) => match Rc::unwrap_or_clone(datum).fields.into_iter().next() {
                Some(held) => done(held),
                None => Outcome::Undefined("receive of an empty Delegated"),
            },
            _ => Outcome::Undefined("receive of no Delegated"),
        },
        Prim::Through(call) => {
            let holds = matches!(
                (call.holder(), next()),
                (Mint::Console, Value::Capability(Capability::Console))
                    | (Mint::Clock, Value::Capability(Capability::Clock))
                    | (Mint::Source, Value::Capability(Capability::Source))
            );
            if holds {
                apply(host, call.ambient(), args.collect())
            } else {
                Outcome::Undefined("a call through a capability that does not hold its effect")
            }
        }
        Prim::BytesNew => done(Value::Bytes(Rc::new(Vec::new()))),
        Prim::ReadBytes => {
            let count = int(&next());
            let Ok(count) = usize::try_from(count) else {
                return panic(format!("read_bytes count {count} is negative"));
            };
            match host.driver().stdin_read(count) {
                Ok(read) => done(option(
                    program,
                    read.map(|octets| Value::Bytes(Rc::new(octets))),
                )),
                Err(_) => panic(STDIN_FAILED.to_string()),
            }
        }
        Prim::BytesLen => done(Value::Int(octets(&next()).len() as i64)),
        Prim::BytesGet => {
            let (data, at) = (next(), int(&next()));
            let found = usize::try_from(at)
                .ok()
                .and_then(|at| octets(&data).get(at))
                .map(|octet| Value::Fixed(Width::U8, i128::from(*octet)));
            done(option(program, found))
        }
        Prim::BytesPush => {
            let (data, octet) = (next(), next());
            let Some(octet) = byte(&octet) else {
                return Outcome::Undefined("a push of no octet");
            };
            let mut data = octets(&data).to_vec();
            data.push(octet);
            written(Value::Bytes(Rc::new(data)))
        }
        Prim::BytesConcat => {
            let (left, right) = (next(), next());
            let mut joined = octets(&left).to_vec();
            joined.extend_from_slice(octets(&right));
            done(Value::Bytes(Rc::new(joined)))
        }
        Prim::ListToBytes => {
            let xs = next();
            let Some(data) = items(&xs).iter().map(byte).collect::<Option<Vec<u8>>>() else {
                return Outcome::Undefined("a list of something other than octets");
            };
            done(Value::Bytes(Rc::new(data)))
        }
        Prim::EncodeUtf8 => done(Value::Bytes(Rc::new(text(&next()).as_bytes().to_vec()))),
        Prim::DecodeUtf8 => {
            let data = next();
            done(match std::str::from_utf8(octets(&data)) {
                Ok(decoded) => Value::datum(program.result, 0, vec![Value::str(decoded)]),
                Err(error) => {
                    let at = Value::Int(error.valid_up_to() as i64);
                    let error = Value::datum(program.utf8_error, 0, vec![at]);
                    Value::datum(program.result, 1, vec![error])
                }
            })
        }
        Prim::ListSlice => {
            let (xs, window) = (next(), next());
            let Value::Datum(window) = window else {
                return Outcome::Undefined("a slice by something other than a range");
            };
            let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                (&window.fields[0], &window.fields[1], &window.fields[2])
            else {
                return Outcome::Undefined("a slice by a malformed range");
            };
            if let Value::Bytes(data) = &xs {
                return match selection(*start, *end, *inclusive, data.len()) {
                    Some((from, to)) => done(Value::Bytes(Rc::new(data[from..to].to_vec()))),
                    None => panic(slice_outside(*start, *end, *inclusive, data.len())),
                };
            }
            let items = items(&xs);
            match selection(*start, *end, *inclusive, items.len()) {
                Some((from, to)) => done(Value::List(Rc::new(items[from..to].to_vec()))),
                None => panic(slice_outside(*start, *end, *inclusive, items.len())),
            }
        }
        Prim::ListGet => {
            let (xs, at) = (next(), int(&next()));
            let found = usize::try_from(at)
                .ok()
                .and_then(|at| items(&xs).get(at).cloned());
            done(option(program, found))
        }
        Prim::ListJoin => {
            let (xs, separator) = (next(), next());
            let parts: Vec<&str> = items(&xs).iter().map(text).collect();
            done(Value::str(&parts.join(text(&separator))))
        }
        Prim::ListConcat => {
            let mut left = list(next());
            left.extend(list(next()));
            done(Value::List(Rc::new(left)))
        }
        Prim::ListIndexOf => {
            let (xs, wanted) = (next(), next());
            let found = items(&xs).iter().position(|item| equal(item, &wanted));
            done(option(program, found.map(|at| Value::Int(at as i64))))
        }
        Prim::ListMin | Prim::ListMax => {
            let xs = next();
            let wanted = if prim == Prim::ListMin {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            let found = items(&xs)
                .iter()
                .fold(None::<&Value>, |best, item| match best {
                    Some(best) if compare(program, item, best) != wanted => Some(best),
                    _ => Some(item),
                });
            done(option(program, found.cloned()))
        }
        Prim::ListInsertionPoint => {
            let (xs, wanted) = (next(), next());
            let items = items(&xs);
            let (mut low, mut high) = (0, items.len());
            while low < high {
                let middle = low + (high - low) / 2;
                if compare(program, &items[middle], &wanted) == Ordering::Less {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            done(Value::Int(low as i64))
        }
        Prim::MapNew => done(Value::Map(Rc::new(Vec::new()))),
        Prim::MapLen => done(Value::Int(entries_of(&next()).len() as i64)),
        Prim::MapContainsKey => {
            let (map, key) = (next(), next());
            done(Value::Bool(
                entries_of(&map)
                    .iter()
                    .any(|(stored, _)| equal(stored, &key)),
            ))
        }
        Prim::MapRemove => {
            let (map, key) = (next(), next());
            let mut entries = entries(map);
            let removed = entries
                .iter()
                .position(|(stored, _)| equal(stored, &key))
                .map(|at| entries.remove(at).1);
            answered(option(program, removed), Value::Map(Rc::new(entries)))
        }
        Prim::MapKeys => done(Value::List(Rc::new(
            entries_of(&next())
                .iter()
                .map(|(key, _)| key.clone())
                .collect(),
        ))),
        Prim::MapValues => done(Value::List(Rc::new(
            entries_of(&next())
                .iter()
                .map(|(_, item)| item.clone())
                .collect(),
        ))),
        Prim::MapFirst => {
            let found = entries_of(&next())
                .first()
                .map(|(key, item)| Value::Tuple(Rc::new(vec![key.clone(), item.clone()])));
            done(option(program, found))
        }
        Prim::SetNew => done(Value::Set(Rc::new(Vec::new()))),
        Prim::SetAdd => {
            let (set, member) = (next(), next());
            let mut members = members(set);
            if !members.iter().any(|stored| equal(stored, &member)) {
                members.push(member);
            }
            written(Value::Set(Rc::new(members)))
        }
        Prim::SetRemove => {
            let (set, member) = (next(), next());
            let mut members = members(set);
            let found = members.iter().position(|stored| equal(stored, &member));
            if let Some(at) = found {
                members.remove(at);
            }
            answered(Value::Bool(found.is_some()), Value::Set(Rc::new(members)))
        }
        Prim::SetLen | Prim::DequeLen | Prim::HeapLen => {
            done(Value::Int(members_of(&next()).len() as i64))
        }
        Prim::SetContains => {
            let (set, member) = (next(), next());
            done(Value::Bool(
                members_of(&set).iter().any(|stored| equal(stored, &member)),
            ))
        }
        Prim::SetUnion | Prim::SetIntersect | Prim::SetDifference => {
            let (left, right) = (next(), next());
            let (left, right) = (members_of(&left), members_of(&right));
            let inside = |member: &Value| right.iter().any(|other| equal(member, other));
            let mut result: Vec<Value> = match prim {
                Prim::SetUnion => left.to_vec(),
                Prim::SetIntersect => left
                    .iter()
                    .filter(|member| inside(member))
                    .cloned()
                    .collect(),
                _ => left
                    .iter()
                    .filter(|member| !inside(member))
                    .cloned()
                    .collect(),
            };
            if prim == Prim::SetUnion {
                for member in right {
                    if !result.iter().any(|stored| equal(stored, member)) {
                        result.push(member.clone());
                    }
                }
            }
            done(Value::Set(Rc::new(result)))
        }
        Prim::DequeNew => done(Value::Deque(Rc::new(Vec::new()))),
        Prim::DequePushFront | Prim::DequePushBack => {
            let mut items = members(next());
            let item = next();
            if prim == Prim::DequePushFront {
                items.insert(0, item);
            } else {
                items.push(item);
            }
            written(Value::Deque(Rc::new(items)))
        }
        Prim::DequePopFront | Prim::DequePopBack => {
            let mut items = members(next());
            let popped = if prim == Prim::DequePopFront {
                (!items.is_empty()).then(|| items.remove(0))
            } else {
                items.pop()
            };
            answered(option(program, popped), Value::Deque(Rc::new(items)))
        }
        Prim::DequeFront | Prim::DequeBack => {
            let deque = next();
            let items = members_of(&deque);
            let found = if prim == Prim::DequeFront {
                items.first()
            } else {
                items.last()
            };
            done(option(program, found.cloned()))
        }
        Prim::HeapNew => done(Value::Heap(Rc::new(Vec::new()))),
        Prim::HeapPush => {
            let mut items = members(next());
            let item = next();
            let at = items.partition_point(|stored| compare(program, stored, &item).is_le());
            items.insert(at, item);
            written(Value::Heap(Rc::new(items)))
        }
        Prim::HeapPop => {
            let mut items = members(next());
            let popped = (!items.is_empty()).then(|| items.remove(0));
            answered(option(program, popped), Value::Heap(Rc::new(items)))
        }
        Prim::HeapPeek => done(option(program, members_of(&next()).first().cloned())),
        Prim::StrSlice => {
            let (whole, range) = (next(), next());
            slice(text(&whole), &range)
        }
        Prim::StrByteSlice => {
            let (whole, range) = (next(), next());
            byte_slice(text(&whole), &range)
        }
        Prim::StrCodePoint => {
            let whole = next();
            let mut characters = text(&whole).chars();
            match (characters.next(), characters.next()) {
                (Some(character), None) => done(Value::Int(i64::from(u32::from(character)))),
                _ => panic(format!(
                    "code_point expects one character, found {}",
                    text(&whole).chars().count()
                )),
            }
        }
        Prim::StrParseInt => {
            let whole = next();
            done(match parse_integer(text(&whole)) {
                Some(number) => Value::datum(program.result, 0, vec![Value::Int(number)]),
                None => Value::datum(
                    program.result,
                    1,
                    vec![Value::datum(program.parse_error, 0, vec![whole])],
                ),
            })
        }
        Prim::StrLen => done(Value::Int(text(&next()).chars().count() as i64)),
        Prim::StrByteCount => done(Value::Int(text(&next()).len() as i64)),
        Prim::StrChars => done(Value::List(Rc::new(
            text(&next())
                .chars()
                .map(|character| Value::str(character.encode_utf8(&mut [0; 4])))
                .collect(),
        ))),
        Prim::StrLines => done(Value::List(Rc::new(
            text(&next()).lines().map(Value::str).collect(),
        ))),
        Prim::StrSplit => {
            let (whole, separator) = (next(), next());
            if text(&separator).is_empty() {
                return panic("split separator must not be empty".to_string());
            }
            done(Value::List(Rc::new(
                text(&whole)
                    .split(text(&separator))
                    .map(Value::str)
                    .collect(),
            )))
        }
        Prim::StrTrim => done(Value::str(text(&next()).trim())),
        Prim::StrContains | Prim::StrStartsWith | Prim::StrEndsWith => {
            let (whole, part) = (next(), next());
            let (whole, part) = (text(&whole), text(&part));
            done(Value::Bool(match prim {
                Prim::StrContains => whole.contains(part),
                Prim::StrStartsWith => whole.starts_with(part),
                _ => whole.ends_with(part),
            }))
        }
        Prim::StrReplace => {
            let (whole, from, to) = (next(), next(), next());
            done(Value::str(&text(&whole).replace(text(&from), text(&to))))
        }
        Prim::StrToUpper => done(Value::str(&text(&next()).to_uppercase())),
        Prim::StrToLower => done(Value::str(&text(&next()).to_lowercase())),
        Prim::StrRepeat => {
            let (whole, count) = (next(), int(&next()));
            let Ok(times) = usize::try_from(count) else {
                return panic(format!("repeat count {count} is negative"));
            };
            match text(&whole).len().checked_mul(times) {
                Some(length) if isize::try_from(length).is_ok() => {
                    done(Value::str(&text(&whole).repeat(times)))
                }
                _ => panic("repeat result is too large".to_string()),
            }
        }
        Prim::StrIsAsciiDigit
        | Prim::StrIsAsciiAlpha
        | Prim::StrIsAsciiAlphanumeric
        | Prim::StrIsAsciiSpace
        | Prim::StrIsAlpha
        | Prim::StrIsSpace => {
            let whole = next();
            let holds = |character: char| match prim {
                Prim::StrIsAsciiDigit => character.is_ascii_digit(),
                Prim::StrIsAsciiAlpha => character.is_ascii_alphabetic(),
                Prim::StrIsAsciiAlphanumeric => character.is_ascii_alphanumeric(),
                Prim::StrIsAlpha => character.is_alphabetic(),
                Prim::StrIsSpace => character.is_whitespace(),
                _ => matches!(character, ' ' | '\t' | '\n' | '\r'),
            };
            let whole = text(&whole);
            done(Value::Bool(!whole.is_empty() && whole.chars().all(holds)))
        }
        Prim::IntCharacter => {
            let found = u32::try_from(int(&next()))
                .ok()
                .and_then(char::from_u32)
                .map(|character| Value::str(character.encode_utf8(&mut [0; 4])));
            done(option(program, found))
        }
        Prim::OptUnwrap => match variant(next()) {
            (0, Some(payload)) => done(payload),
            _ => panic("unwrap on None".to_string()),
        },
        Prim::ResUnwrap => {
            let whole = next();
            if let Value::Datum(datum) = &whole
                && datum.ctor == 1
            {
                let mut shown = String::new();
                crate::value::debug(program, &datum.fields[0], &mut shown);
                return Outcome::Failed {
                    fail: Fail::Panic(format!("unwrap on Err({shown})")),
                    rest: vec![whole],
                };
            }
            match variant(whole) {
                (_, Some(payload)) => done(payload),
                (_, None) => panic("unwrap of a malformed result".to_string()),
            }
        }
        Prim::ResUnwrapOr => {
            let (whole, fallback) = (next(), next());
            let keep = matches!(&whole, Value::Datum(datum) if datum.ctor == 0);
            if keep {
                let (_, payload) = variant(whole);
                Outcome::Done {
                    value: payload.unwrap_or(Value::Hole),
                    inout: Vec::new(),
                    rest: vec![fallback],
                }
            } else {
                Outcome::Done {
                    value: fallback,
                    inout: Vec::new(),
                    rest: vec![whole],
                }
            }
        }
        Prim::OptIsSome | Prim::ResIsOk => done(Value::Bool(
            matches!(&next(), Value::Datum(datum) if datum.ctor == 0),
        )),
        Prim::OptIsNone | Prim::ResIsErr => done(Value::Bool(
            matches!(&next(), Value::Datum(datum) if datum.ctor == 1),
        )),
        Prim::ChanNew
        | Prim::ChanSend
        | Prim::ChanReceive
        | Prim::ChanClose
        | Prim::TaskJoin
        | Prim::TaskCancel
        | Prim::FaultKind
        | Prim::FaultMessage
        | Prim::FaultSummary
        | Prim::FaultReport
        | Prim::FaultSite
        | Prim::FaultRestarts
        | Prim::FaultSuppressed
        | Prim::FaultPropagate => unreachable!("the machine runs the concurrency primitives"),
    }
}

fn sealed(value: &Value) -> &[u8] {
    match value {
        Value::Secret(octets) => octets,
        _ => &[],
    }
}

/// `[P-SECRET]`'s remembered texts: at most 1,024 distinct ones of at least 12 octets, the oldest forgotten first.
fn remember(remembered: &mut Vec<String>, text: &str) {
    if text.len() < 12 || remembered.iter().any(|known| known == text) {
        return;
    }
    if remembered.len() == 1024 {
        remembered.remove(0);
    }
    remembered.push(text.to_string());
}

/// A panic message with each remembered secret text replaced by `<redacted>`, the longest first.
pub(crate) fn redacted(remembered: &[String], message: String) -> String {
    let mut longest: Vec<&String> = remembered.iter().collect();
    longest.sort_by_key(|known| std::cmp::Reverse(known.len()));
    longest.into_iter().fold(message, |message, known| {
        message.replace(known.as_str(), "<redacted>")
    })
}

fn raw_name(width: RawWidth) -> &'static str {
    match width {
        RawWidth::F32 => "Float32",
        RawWidth::F64 => "Float64",
    }
}

fn encoded_width(encoding: Encoding) -> usize {
    match encoding {
        Encoding::Int(width) => bits(width) as usize / 8,
        Encoding::Raw(RawWidth::F32) => 4,
        Encoding::Raw(RawWidth::F64) => 8,
    }
}

/// The octets from `at` that a number of `size` octets takes, when they lie inside `length`.
fn window(at: i64, size: usize, length: usize) -> Option<(usize, usize)> {
    let from = usize::try_from(at).ok()?;
    let to = from.checked_add(size)?;
    (to <= length).then_some((from, to))
}

/// `[P-BYTES]`: a value's two's-complement pattern or IEEE bits as octets in byte order `endian`.
fn encoded(encoding: Encoding, endian: Endian, value: &Value) -> Option<Vec<u8>> {
    let raw = match (encoding, value) {
        (Encoding::Int(width), value) => pattern(width, value.integer()?.1),
        (Encoding::Raw(_), Value::Raw(Raw::F32(bits))) => u128::from(*bits),
        (Encoding::Raw(_), Value::Raw(Raw::F64(bits))) => u128::from(*bits),
        _ => return None,
    };
    let mut octets: Vec<u8> = raw.to_le_bytes()[..encoded_width(encoding)].to_vec();
    if endian == Endian::Big {
        octets.reverse();
    }
    Some(octets)
}

fn decoded(encoding: Encoding, endian: Endian, octets: &[u8]) -> Value {
    let mut little = [0u8; 16];
    little[..octets.len()].copy_from_slice(octets);
    if endian == Endian::Big {
        little[..octets.len()].reverse();
    }
    let raw = u128::from_le_bytes(little);
    match encoding {
        Encoding::Int(width) => Value::of_integer(width, from_pattern(width, raw)),
        Encoding::Raw(RawWidth::F32) => Value::Raw(Raw::F32(raw as u32)),
        Encoding::Raw(RawWidth::F64) => Value::Raw(Raw::F64(raw as u64)),
    }
}

fn fits(width: Option<Width>, value: i128) -> bool {
    match width {
        None => i64::try_from(value).is_ok(),
        Some(width) => width.min() <= value && value <= width.max(),
    }
}

fn bits(width: Option<Width>) -> u32 {
    width.map_or(64, Width::bits)
}

fn signed(width: Option<Width>) -> bool {
    width.is_none_or(Width::signed)
}

fn lowest(width: Option<Width>) -> i128 {
    width.map_or(i128::from(i64::MIN), Width::min)
}

fn highest(width: Option<Width>) -> i128 {
    width.map_or(i128::from(i64::MAX), Width::max)
}

/// The two's-complement pattern of a value in its width.
fn pattern(width: Option<Width>, value: i128) -> u128 {
    let bits = bits(width);
    let raw = value as u128;
    if bits == 128 {
        raw
    } else {
        raw & ((1u128 << bits) - 1)
    }
}

/// The value whose pattern is the low bits of `raw`.
fn from_pattern(width: Option<Width>, raw: u128) -> i128 {
    let bits = bits(width);
    if bits == 128 {
        return raw as i128;
    }
    let masked = raw & ((1u128 << bits) - 1);
    if signed(width) && (masked >> (bits - 1)) & 1 == 1 {
        masked as i128 - (1i128 << bits)
    } else {
        masked as i128
    }
}

fn exact(op: IntOp, left: i128, right: i128) -> Option<i128> {
    match op {
        IntOp::Add => left.checked_add(right),
        IntOp::Sub => left.checked_sub(right),
        IntOp::Mul => left.checked_mul(right),
        IntOp::Div => left.checked_div(right),
        IntOp::Rem => left.checked_rem(right).or(Some(0)),
        IntOp::Neg => left.checked_neg(),
        IntOp::Abs => left.checked_abs(),
        IntOp::Shl | IntOp::Shr | IntOp::Pow => None,
    }
}

fn wrapped(width: Option<Width>, op: IntOp, left: i128, right: i128) -> i128 {
    let (a, b) = (left as u128, right as u128);
    let raw = match op {
        IntOp::Add => a.wrapping_add(b),
        IntOp::Sub => a.wrapping_sub(b),
        IntOp::Mul => a.wrapping_mul(b),
        IntOp::Neg => 0u128.wrapping_sub(a),
        IntOp::Abs if left < 0 => 0u128.wrapping_sub(a),
        IntOp::Div => match left.checked_div(right) {
            Some(quotient) => quotient as u128,
            None => a,
        },
        _ => a,
    };
    from_pattern(width, raw)
}

fn saturated(width: Option<Width>, op: IntOp, left: i128, right: i128) -> i128 {
    let (low, high) = (lowest(width), highest(width));
    if let Some(value) = exact(op, left, right) {
        return value.clamp(low, high);
    }
    let up = match op {
        IntOp::Add => left > 0,
        IntOp::Sub => right < 0,
        IntOp::Mul => (left < 0) == (right < 0),
        _ => true,
    };
    if up { high } else { low }
}

fn power(width: Option<Width>, base: i128, exponent: i128) -> Option<i128> {
    let mut product: i128 = 1;
    for _ in 0..exponent {
        product = product
            .checked_mul(base)
            .filter(|value| fits(width, *value))?;
    }
    Some(product)
}

fn shifted(width: Option<Width>, op: IntOp, value: i128, count: i64) -> Option<i128> {
    let count = u32::try_from(count)
        .ok()
        .filter(|count| *count < bits(width))?;
    Some(match op {
        IntOp::Shl => from_pattern(width, pattern(width, value) << count),
        _ if signed(width) => value >> count,
        _ => (pattern(width, value) >> count) as i128,
    })
}

/// A `checked_`, `wrapping_` or `saturating_` operation at its argument's domain.
fn family_op(program: &Program, family: Family, op: IntOp, left: &Value, right: &Value) -> Outcome {
    let Some((width, a)) = left.integer() else {
        return panic("an integer operation on no integer".to_string());
    };
    let b = right.integer().map_or(0, |(_, value)| value);
    let zero = matches!(op, IntOp::Div | IntOp::Rem) && b == 0;
    let answer = match op {
        IntOp::Shl | IntOp::Shr => shifted(width, op, a, int(right)),
        IntOp::Pow => match family {
            Family::Checked => power(width, a, b),
            Family::Wrapping => {
                let mut product = 1;
                for _ in 0..b {
                    product = wrapped(width, IntOp::Mul, product, a);
                }
                Some(product)
            }
            Family::Saturating => Some(power(width, a, b).unwrap_or(if a < 0 && b % 2 == 1 {
                lowest(width)
            } else {
                highest(width)
            })),
        },
        _ if zero => None,
        _ => match family {
            Family::Checked => exact(op, a, b).filter(|value| fits(width, *value)),
            Family::Wrapping => Some(wrapped(width, op, a, b)),
            Family::Saturating => Some(saturated(width, op, a, b)),
        },
    };
    match (family, answer) {
        (Family::Checked, answer) => done(option(
            program,
            answer.map(|value| Value::of_integer(width, value)),
        )),
        (_, Some(value)) => done(Value::of_integer(width, value)),
        (_, None) => panic("division by zero".to_string()),
    }
}

/// `-`, `!` and `~`.
pub(crate) fn unary(op: UnOp, value: &Value) -> Result<Value, String> {
    match (op, value) {
        (UnOp::Not, Value::Bool(value)) => Ok(Value::Bool(!value)),
        (UnOp::Neg, Value::Float(value)) => Ok(Value::Float(-value)),
        (UnOp::Neg, Value::Raw(raw)) => Ok(Value::Raw(Raw::of(raw.width(), -raw.value()))),
        (UnOp::Neg, value) => {
            let (width, value) = value.integer().ok_or("a negation of no integer")?;
            value
                .checked_neg()
                .filter(|value| fits(width, *value))
                .map(|value| Value::of_integer(width, value))
                .ok_or_else(|| format!("{} overflow in negation", domain_name(width)))
        }
        (UnOp::BitNot, value) => {
            let (width, value) = value.integer().ok_or("a complement of no integer")?;
            Ok(Value::of_integer(
                width,
                if signed(width) {
                    !value
                } else {
                    highest(width) - value
                },
            ))
        }
        (UnOp::Not, _) => Err("a negation of no Bool".to_string()),
    }
}

/// The ordinary binary operators: trapping arithmetic, bits, structural equality and order.
pub(crate) fn binary(
    program: &Program,
    op: BinOp,
    left: &Value,
    right: &Value,
) -> Result<Value, String> {
    let order = || compare(program, left, right);
    Ok(match op {
        BinOp::Eq => Value::Bool(equal(left, right)),
        BinOp::Ne => Value::Bool(!equal(left, right)),
        BinOp::Lt => Value::Bool(order().is_lt()),
        BinOp::Le => Value::Bool(order().is_le()),
        BinOp::Gt => Value::Bool(order().is_gt()),
        BinOp::Ge => Value::Bool(order().is_ge()),
        _ if matches!(left, Value::Float(_)) => float_binary(op, left, right)?,
        _ if matches!(left, Value::Raw(_)) => raw_binary(op, left, right)?,
        _ => {
            let (width, a) = left.integer().ok_or("arithmetic on no integer")?;
            let b = right.integer().map_or(0, |(_, value)| value);
            let overflow = || format!("{} overflow in `{}`", domain_name(width), op.spelling());
            let value = match op {
                BinOp::Add => exact(IntOp::Add, a, b),
                BinOp::Sub => exact(IntOp::Sub, a, b),
                BinOp::Mul => exact(IntOp::Mul, a, b),
                BinOp::Div if b == 0 => return Err("division by zero".to_string()),
                BinOp::Div => exact(IntOp::Div, a, b),
                BinOp::Rem if b == 0 => return Err("modulo by zero".to_string()),
                BinOp::Rem => exact(IntOp::Rem, a, b),
                BinOp::BitAnd => Some(a & b),
                BinOp::BitOr => Some(a | b),
                BinOp::BitXor => Some(a ^ b),
                _ => {
                    let count = int(right);
                    let shift = if op == BinOp::Shl {
                        IntOp::Shl
                    } else {
                        IntOp::Shr
                    };
                    let shown = shifted(width, shift, a, count).ok_or_else(|| {
                        format!("shift count {count} is outside 0..{}", bits(width) - 1)
                    })?;
                    return Ok(Value::of_integer(width, shown));
                }
            };
            Value::of_integer(
                width,
                value
                    .filter(|value| fits(width, *value))
                    .ok_or_else(overflow)?,
            )
        }
    })
}

/// `Float` arithmetic: a zero divisor and a result that is not finite panic, and nothing non-finite is made.
fn float_binary(op: BinOp, left: &Value, right: &Value) -> Result<Value, String> {
    let (Value::Float(a), Value::Float(b)) = (left, right) else {
        return Err("Float arithmetic on no Float".to_string());
    };
    let (a, b) = (*a, *b);
    if b == 0.0 {
        match op {
            BinOp::Div => return Err("division by zero".to_string()),
            BinOp::Rem => return Err("modulo by zero".to_string()),
            _ => {}
        }
    }
    let value = match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => a / b,
        BinOp::Rem => a % b,
        _ => return Err("a bit operator on a Float".to_string()),
    };
    if value.is_finite() {
        Ok(Value::Float(value))
    } else {
        Err(format!("Float overflow in `{}`", op.spelling()))
    }
}

/// spec/03's raw arithmetic: IEEE 754 in the operands' own width, with no panic. A `Float32` operation is
/// computed in binary64 and rounded once more, which is exact: 53 >= 2 * 24 + 2 bits (Figueroa, 1995).
fn raw_binary(op: BinOp, left: &Value, right: &Value) -> Result<Value, String> {
    let (Value::Raw(a), Value::Raw(b)) = (left, right) else {
        return Err("raw arithmetic on no raw float".to_string());
    };
    let (x, y) = (a.value(), b.value());
    let value = match op {
        BinOp::Add => x + y,
        BinOp::Sub => x - y,
        BinOp::Mul => x * y,
        BinOp::Div => x / y,
        BinOp::Rem => x % y,
        _ => return Err("a bit operator on a raw float".to_string()),
    };
    Ok(Value::Raw(Raw::of(a.width(), value)))
}

/// A hole's text under its format spec: numbers right-aligned by default, everything else left.
fn show(program: &Program, value: &Value, format: Format) -> String {
    let (core, negative, numeric) = match value.integer() {
        None if matches!(value, Value::Float(_)) => {
            let Value::Float(float) = value else {
                unreachable!("a Float")
            };
            let magnitude = float.abs();
            let digits = match format.precision {
                Some(precision) => format!("{magnitude:.*}", precision as usize),
                None => format!("{magnitude:?}"),
            };
            (digits, float.is_sign_negative(), true)
        }
        Some((_, number)) => {
            let magnitude = number.unsigned_abs();
            let digits = match format.radix {
                Some(Radix::HexLower) => format!("{magnitude:x}"),
                Some(Radix::HexUpper) => format!("{magnitude:X}"),
                Some(Radix::Binary) => format!("{magnitude:b}"),
                None => magnitude.to_string(),
            };
            (digits, number < 0, true)
        }
        None => (
            display(program, value),
            false,
            matches!(value, Value::Raw(_)),
        ),
    };
    let core = if format.comma && numeric {
        grouped(&core)
    } else {
        core
    };
    let sign = if negative {
        "-"
    } else if format.plus && numeric {
        "+"
    } else {
        ""
    };
    let width = format.width.unwrap_or(0) as usize;
    let length = sign.chars().count() + core.chars().count();
    if format.zero && numeric && width > length {
        return format!("{sign}{}{core}", "0".repeat(width - length));
    }
    let text = format!("{sign}{core}");
    if width <= length {
        return text;
    }
    let pad = width - length;
    let align = format
        .align
        .unwrap_or(if numeric { Align::Right } else { Align::Left });
    match align {
        Align::Left => format!("{text}{}", " ".repeat(pad)),
        Align::Right => format!("{}{text}", " ".repeat(pad)),
        Align::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
    }
}

fn grouped(digits: &str) -> String {
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// One optional sign, then decimal digits, read in `Int`.
fn parse_integer(text: &str) -> Option<i64> {
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut value: i64 = 0;
    for digit in digits.bytes() {
        let digit = i64::from(digit - b'0');
        value = value.checked_mul(10)?;
        value = if negative {
            value.checked_sub(digit)?
        } else {
            value.checked_add(digit)?
        };
    }
    Some(value)
}

/// spec/03's slice panic, the length counted in the slice's own units.
pub(crate) fn slice_outside(start: i64, end: i64, inclusive: bool, length: usize) -> String {
    format!(
        "slice {} is out of bounds (length {length})",
        shown_range(start, end, inclusive)
    )
}

fn shown_range(start: i64, end: i64, inclusive: bool) -> String {
    let operator = if inclusive { "..=" } else { ".." };
    format!("{start}{operator}{end}")
}

/// The range a slice takes, as the first index and the one past its last; `None` when its bounds do not lie in
/// `0..=length` or cross.
fn selection(start: i64, end: i64, inclusive: bool, length: usize) -> Option<(usize, usize)> {
    let past = i128::from(end) + i128::from(inclusive);
    match (usize::try_from(start), usize::try_from(past)) {
        (Ok(from), Ok(to)) if from <= to && to <= length => Some((from, to)),
        _ => None,
    }
}

/// `text[range]` in characters: a range whose bounds lie in `0..=n` and do not cross.
fn slice(whole: &str, range: &Value) -> Outcome {
    let Value::Datum(range) = range else {
        return Outcome::Undefined("a slice by something other than a range");
    };
    let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
        (&range.fields[0], &range.fields[1], &range.fields[2])
    else {
        return Outcome::Undefined("a slice by a malformed range");
    };
    let count = whole.chars().count();
    match selection(*start, *end, *inclusive, count) {
        Some((from, to)) => done(Value::str(
            &whole.chars().skip(from).take(to - from).collect::<String>(),
        )),
        None => panic(slice_outside(*start, *end, *inclusive, count)),
    }
}
