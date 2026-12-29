use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::host::{HostOp, Reply};
use crate::machine::{Driver, HostError, HostErrorKind};
use crate::rule::Rule;
use crate::seq::Seq;
use crate::table::Table;
use crate::term::{
    Access, Align, BinOp, Draw, Encoding, Endian, Family, Format, FormatKind, IntOp, Mint, Prim,
    Program, UnOp,
};
use crate::value::{Capability, Raw, RawWidth, Value, Width, compare, display, domain_name, equal};

/// What a primitive step reaches outside the store: the program it shows values by and the driver, and whether
/// the step made a `[P-DRIVER]` request.
pub(crate) struct Host<'run> {
    program: &'run Program,
    driver: &'run mut dyn Driver,
    stdout: &'run mut Vec<u8>,
    stderr: &'run mut String,
    remembered: &'run mut Option<Vec<String>>,
    requested: bool,
}

impl<'run> Host<'run> {
    pub(crate) fn new(
        program: &'run Program,
        driver: &'run mut dyn Driver,
        stdout: &'run mut Vec<u8>,
        stderr: &'run mut String,
        remembered: &'run mut Option<Vec<String>>,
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
    /// Core counts guest memory by an engine's layouts, which this machine has none of.
    Outside(&'static str),
}

/// The most live guest bytes a host may allow (`docs/spec/07-errors.md`).
const GUEST_MEMORY: usize = 1 << 31;

pub(crate) enum Fail {
    Panic(String),
    ComponentTrap(String),
    ComponentFuel(u64),
    Exit(u8),
}

pub(crate) fn rule(prim: Prim) -> Rule {
    match prim {
        Prim::Print
        | Prim::Eprint
        | Prim::Write
        | Prim::Exit
        | Prim::Args
        | Prim::Executable
        | Prim::EnvVar
        | Prim::FsRead
        | Prim::FsWrite
        | Prim::FsReadBytes
        | Prim::FsWriteBytes
        | Prim::FsExists
        | Prim::FsList
        | Prim::FsCanonical(_)
        | Prim::IsTerminal
        | Prim::ReadLine
        | Prim::ReadBytes
        | Prim::ReadUntil
        | Prim::WriteBytes
        | Prim::Flush
        | Prim::Sleep
        | Prim::Monotonic
        | Prim::Now
        | Prim::RandomInt
        | Prim::RandomFloat => Rule::PHost,
        Prim::NativeTwin(_) | Prim::NativeCall => Rule::PNative,
        Prim::Component(..) => Rule::PComponent,
        Prim::Process(_) => Rule::PProcess,
        Prim::Net(_) => Rule::PNet,
        Prim::Mint(_)
        | Prim::Revocable
        | Prim::Revoke
        | Prim::Files(_)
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
        | Prim::SecretExposeBytes
        | Prim::SecretDraw(..) => Rule::PSecret,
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

pub(crate) fn done(value: Value) -> Outcome {
    Outcome::Done {
        value,
        inout: Vec::new(),
        rest: Vec::new(),
    }
}

pub(crate) fn panic(message: String) -> Outcome {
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

fn list(value: Value) -> Seq<Value> {
    match value {
        Value::List(items) | Value::Deque(items) | Value::Heap(items) => items,
        _ => Seq::new(),
    }
}

fn octets(value: &Value) -> &[u8] {
    match value {
        Value::Bytes(octets) => octets,
        _ => &[],
    }
}

/// The octets of a `Bytes` argument the primitive owns, copied only when another value shares them.
fn owned_octets(value: Value) -> Vec<u8> {
    match value {
        Value::Bytes(octets) => Rc::unwrap_or_clone(octets),
        _ => Vec::new(),
    }
}

fn byte(value: &Value) -> Option<u8> {
    match value {
        Value::Fixed(_, octet) => u8::try_from(*octet).ok(),
        _ => None,
    }
}

fn entries(value: Value) -> Table<Value> {
    match value {
        Value::Map(entries) => entries,
        _ => Table::default(),
    }
}

fn members(value: Value) -> Table<()> {
    match value {
        Value::Set(members) => members,
        _ => Table::default(),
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

/// The operation a standard-input read parks on, or the panic of a negative count, which reads nothing.
pub(crate) fn stdin_operation(prim: Prim, arguments: &[Value]) -> Result<HostOp, Outcome> {
    let (until, count) = match (prim, arguments) {
        (Prim::ReadLine, []) => return Ok(HostOp::StdinLine),
        (Prim::ReadBytes, [Value::Int(count)]) => (None, *count),
        (Prim::ReadUntil, [until, Value::Int(count)]) if byte(until).is_some() => {
            (byte(until), *count)
        }
        _ => return Err(Outcome::Undefined("a malformed standard-input read")),
    };
    let Ok(count) = u64::try_from(count) else {
        let call = if until.is_some() {
            "read_until"
        } else {
            "read_bytes"
        };
        return Err(panic(format!("{call} count {count} is negative")));
    };
    Ok(HostOp::StdinRead { count, until })
}

/// `[P-HOST]`'s standard-input reads from their completion. A line loses one CR/LF ending, and is text if it is
/// UTF-8 and a `Utf8Error` otherwise.
pub(crate) fn stdin_read(program: &Program, prim: Prim, reply: std::io::Result<Reply>) -> Outcome {
    let read = match reply {
        Ok(Reply::Stdin { octets, .. }) => octets,
        Ok(_) => return Outcome::Undefined("a standard-input read received another reply"),
        Err(_) => return panic(STDIN_FAILED.to_string()),
    };
    if prim != Prim::ReadLine {
        return done(option(
            program,
            read.map(|octets| Value::Bytes(Rc::new(octets))),
        ));
    }
    let Some(mut octets) = read else {
        return done(Value::datum(program.result, 0, vec![option(program, None)]));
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
pub(crate) fn fs_result(program: &Program, path: &str, reply: Result<Value, HostError>) -> Outcome {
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

/// A file request made with no capability fails as the host error of its kind: a path that left a directory is `PermissionDenied`.
fn ambient_failure(failure: crate::files::Failure) -> HostError {
    use crate::files::Failure;
    let (kind, message) = match failure {
        Failure::Io(error) => return error,
        Failure::Escape(message) => (HostErrorKind::PermissionDenied, message),
        Failure::Unsupported(what) => (HostErrorKind::Unsupported, what),
        Failure::Changed(message) | Failure::Unsynced(message) => (HostErrorKind::Other, message),
    };
    HostError { kind, message }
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
        Prim::NativeTwin(module) => {
            crate::foreign::native_twin(program, host.driver(), module, args.as_slice())
        }
        Prim::NativeCall => Outcome::Undefined("a library call after the simulation chose a twin"),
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
        Prim::Args => done(Value::List(
            host.driver()
                .args()
                .iter()
                .map(|arg| Value::str(arg))
                .collect(),
        )),
        Prim::Executable => {
            let path = host.driver().executable().map(|path| Value::str(&path));
            done(option(program, path))
        }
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
        Prim::FsReadBytes => {
            let path = next();
            let path = text(&path);
            let reply = host
                .driver()
                .fs_read_bytes(path)
                .map(|read| Value::Bytes(Rc::new(read)));
            fs_result(program, path, reply)
        }
        Prim::FsWriteBytes => {
            let (path, written) = (next(), next());
            let path = text(&path);
            let reply = host
                .driver()
                .fs_write_bytes(path, octets(&written))
                .map(|()| Value::unit());
            fs_result(program, path, reply)
        }
        Prim::FsExists => done(Value::Bool(host.driver().fs_exists(text(&next())))),
        Prim::FsList => {
            let path = next();
            let path = text(&path);
            let reply = host.driver().fs_list(path).map(|mut names| {
                names.sort();
                Value::List(names.iter().map(|name| Value::str(name)).collect())
            });
            fs_result(program, path, reply)
        }
        Prim::FsCanonical(follow) => {
            let path = next();
            let path = text(&path);
            let reply = match host.driver().fs(crate::files::Request::Canonical {
                dir: None,
                path: path.to_owned(),
                follow,
            }) {
                Ok(crate::files::Reply::Path(found)) => Ok(Value::str(&found)),
                Ok(_) => return Outcome::Undefined("a canonical path request answered no path"),
                Err(failure) => Err(ambient_failure(failure)),
            };
            fs_result(program, path, reply)
        }
        Prim::IsTerminal => {
            let stream = match next() {
                Value::Datum(datum) if datum.ctor == 0 => crate::Stream::Input,
                Value::Datum(datum) if datum.ctor == 1 => crate::Stream::Output,
                Value::Datum(datum) if datum.ctor == 2 => crate::Stream::Error,
                _ => return Outcome::Undefined("is_terminal of no io.Stream"),
            };
            done(Value::Bool(host.driver().is_terminal(stream)))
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
                let converted = if target == Some(Width::U128) {
                    (truncated >= 0.0 && truncated < 2f64.powi(128))
                        .then_some(Value::Fixed(Width::U128, truncated as u128 as i128))
                } else {
                    (truncated >= lowest(target) as f64
                        && truncated < highest(target) as f64 + 1.0
                        && fits(target, truncated as i128))
                    .then(|| Value::of_integer(target, truncated as i128))
                };
                return match (converted, checked) {
                    (Some(converted), false) => done(converted),
                    (converted, true) => done(option(program, converted)),
                    (None, false) => panic(format!(
                        "Float value {float:?} does not fit in {}",
                        domain_name(target)
                    )),
                };
            }
            let Some((width, value)) = source.integer() else {
                return panic("a conversion of no integer".to_string());
            };
            let inside = match exact_value(width, value) {
                Some(value) => fits(target, value),
                None => target == Some(Width::U128),
            };
            if inside {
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
                    "{} value {} does not fit in {}",
                    domain_name(width),
                    shown_integer(width, value),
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
                Some((Some(Width::U128), bits)) => done(Value::Float(bits as u128 as f64)),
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
                    let mut octets = owned_octets(data);
                    octets[from..to].copy_from_slice(&encoded);
                    written(Value::Bytes(Rc::new(octets)))
                }
                Access::Push => {
                    let Some(encoded) = encoded(encoding, endian, &next()) else {
                        return Outcome::Undefined("a push of a value of no number domain");
                    };
                    let mut octets = owned_octets(data);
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
            if !signed(width) {
                return done(source);
            }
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
        Prim::ListNew => done(Value::List(Seq::new())),
        Prim::ListPush => {
            let mut items = list(next());
            items.push(next());
            written(Value::List(items))
        }
        Prim::ListPop => {
            let mut items = list(next());
            let popped = items.pop();
            answered(option(program, popped), Value::List(items))
        }
        Prim::ListLen | Prim::DequeLen | Prim::HeapLen => {
            done(Value::Int(list(next()).len() as i64))
        }
        Prim::ListContains => {
            let (xs, wanted) = (list(next()), next());
            done(Value::Bool(xs.iter().any(|item| equal(item, &wanted))))
        }
        Prim::ListSwap => {
            let xs = next();
            let (first, second) = (int(&next()), int(&next()));
            let len = list(xs.clone()).len();
            let valid = |at: i64| usize::try_from(at).ok().filter(|at| *at < len);
            match (valid(first), valid(second)) {
                (Some(left), Some(right)) => {
                    let mut items = list(xs);
                    items.swap(left, right);
                    written(Value::List(items))
                }
                _ => Outcome::Failed {
                    fail: Fail::Panic(format!(
                        "swap({first}, {second}) is out of bounds (length {len})"
                    )),
                    rest: vec![xs],
                },
            }
        }
        Prim::ListSort | Prim::ListSorted => {
            let mut items = list(next()).to_vec();
            items.sort_by(|left, right| compare(program, left, right));
            let sorted = Value::List(Seq::from(items));
            if prim == Prim::ListSort {
                written(sorted)
            } else {
                done(sorted)
            }
        }
        Prim::WriteBytes => {
            let value = next();
            let written = octets(&value);
            emitted(host.driver().stdout(written).is_ok(), STDOUT_FAILED, || {
                host.stdout.extend_from_slice(written);
            })
        }
        Prim::Flush => emitted(host.driver().flush().is_ok(), STDOUT_FAILED, || {}),
        Prim::Monotonic => done(Value::Int(host.driver().monotonic())),
        Prim::Now => done(Value::Int(host.driver().now())),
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
        Prim::RandomFloat => {
            // The 53 high bits, every one of which a binary64 fraction holds.
            let drawn = host.driver().entropy() >> 11;
            done(Value::Float(drawn as f64 / 9_007_199_254_740_992.0))
        }
        Prim::Mint(mint) => match (mint, next()) {
            (Mint::Vars, Value::Capability(Capability::Root(effects))) => {
                let names: BTreeSet<_> = program
                    .bounds
                    .iter()
                    .filter(|(effect, _)| effect == "env")
                    .flat_map(|(_, target)| target.split(',').map(str::to_owned))
                    .collect();
                let seen = if !effects.iter().any(|effect| effect == "env") {
                    Some(Rc::default())
                } else if names.is_empty() {
                    None
                } else {
                    Some(Rc::new(names))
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
            (Mint::Secrets, Value::Capability(Capability::Root(_))) => {
                done(Value::Capability(Capability::Secrets))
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
            done(Value::List(
                names.iter().map(|name| Value::str(name)).collect(),
            ))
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
        Prim::SecretDraw(draw, held) => {
            if held && !matches!(next(), Value::Capability(Capability::Secrets)) {
                return Outcome::Undefined("a draw through no secrets.Source");
            }
            let (first, second) = (int(&next()), int(&next()));
            match draw {
                Draw::Token => match drawn(host, "token", first) {
                    Ok(octets) => done(Value::Secret(Rc::new(base64_url(&octets)))),
                    Err(outcome) => outcome,
                },
                Draw::Bytes => match drawn(host, "bytes", first) {
                    Ok(octets) => done(Value::Secret(Rc::new(octets))),
                    Err(outcome) => outcome,
                },
                Draw::Int => secret_between(host, first, second),
            }
        }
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
            let mut data = owned_octets(data);
            data.push(octet);
            written(Value::Bytes(Rc::new(data)))
        }
        Prim::BytesConcat => {
            let (left, right) = (next(), next());
            let mut joined = owned_octets(left);
            joined.extend_from_slice(octets(&right));
            done(Value::Bytes(Rc::new(joined)))
        }
        Prim::ListToBytes => {
            let xs = list(next());
            let Some(data) = xs.iter().map(byte).collect::<Option<Vec<u8>>>() else {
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
        Prim::ListGet => {
            let (xs, at) = (list(next()), int(&next()));
            let found = usize::try_from(at).ok().and_then(|at| xs.get(at).cloned());
            done(option(program, found))
        }
        Prim::ListJoin => {
            let (xs, separator) = (list(next()), next());
            let parts: Vec<&str> = xs.iter().map(text).collect();
            done(Value::str(&parts.join(text(&separator))))
        }
        Prim::ListConcat => {
            let left = list(next());
            done(Value::List(left.append(list(next()))))
        }
        Prim::ListIndexOf => {
            let (xs, wanted) = (list(next()), next());
            let found = xs.iter().position(|item| equal(item, &wanted));
            done(option(program, found.map(|at| Value::Int(at as i64))))
        }
        Prim::ListMin | Prim::ListMax => {
            let xs = list(next());
            let wanted = if prim == Prim::ListMin {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            let found = xs.iter().fold(None::<&Value>, |best, item| match best {
                Some(best) if compare(program, item, best) != wanted => Some(best),
                _ => Some(item),
            });
            done(option(program, found.cloned()))
        }
        Prim::ListInsertionPoint => {
            let (xs, wanted) = (list(next()), next());
            let (mut low, mut high) = (0, xs.len());
            while low < high {
                let middle = low + (high - low) / 2;
                let below = xs
                    .get(middle)
                    .is_some_and(|item| compare(program, item, &wanted) == Ordering::Less);
                if below {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            done(Value::Int(low as i64))
        }
        Prim::MapNew => done(Value::Map(Table::default())),
        Prim::MapLen => done(Value::Int(entries(next()).len() as i64)),
        Prim::MapContainsKey => {
            let (map, key) = (entries(next()), next());
            done(Value::Bool(map.contains(&key)))
        }
        Prim::MapRemove => {
            let (mut map, key) = (entries(next()), next());
            let removed = map.remove(&key).map(|(_, item)| item);
            answered(option(program, removed), Value::Map(map))
        }
        Prim::MapKeys => done(Value::List(entries(next()).keys().cloned().collect())),
        Prim::MapValues => done(Value::List(
            entries(next())
                .iter()
                .map(|(_, item)| item.clone())
                .collect(),
        )),
        Prim::MapFirst => {
            let map = entries(next());
            let found = map
                .iter()
                .next()
                .map(|(key, item)| Value::Tuple(Rc::new(vec![key.clone(), item.clone()])));
            done(option(program, found))
        }
        Prim::SetNew => done(Value::Set(Table::default())),
        Prim::SetAdd => {
            let (mut set, member) = (members(next()), next());
            if !set.contains(&member) {
                set.insert(member, ());
            }
            written(Value::Set(set))
        }
        Prim::SetRemove => {
            let (mut set, member) = (members(next()), next());
            let found = set.remove(&member).is_some();
            answered(Value::Bool(found), Value::Set(set))
        }
        Prim::SetLen => done(Value::Int(members(next()).len() as i64)),
        Prim::SetContains => {
            let (set, member) = (members(next()), next());
            done(Value::Bool(set.contains(&member)))
        }
        Prim::SetUnion | Prim::SetIntersect | Prim::SetDifference => {
            let (left, right) = (members(next()), members(next()));
            let result = match prim {
                Prim::SetUnion => {
                    let mut result = left;
                    for member in right.keys() {
                        if !result.contains(member) {
                            result.insert(member.clone(), ());
                        }
                    }
                    result
                }
                Prim::SetIntersect => left
                    .keys()
                    .filter(|member| right.contains(member))
                    .map(|member| (member.clone(), ()))
                    .collect(),
                _ => left
                    .keys()
                    .filter(|member| !right.contains(member))
                    .map(|member| (member.clone(), ()))
                    .collect(),
            };
            done(Value::Set(result))
        }
        Prim::DequeNew => done(Value::Deque(Seq::new())),
        Prim::DequePushFront | Prim::DequePushBack => {
            let mut items = list(next());
            let item = next();
            if prim == Prim::DequePushFront {
                items.insert(0, item);
            } else {
                items.push(item);
            }
            written(Value::Deque(items))
        }
        Prim::DequePopFront | Prim::DequePopBack => {
            let mut items = list(next());
            let popped = if prim == Prim::DequePopFront {
                items.remove(0)
            } else {
                items.pop()
            };
            answered(option(program, popped), Value::Deque(items))
        }
        Prim::DequeFront | Prim::DequeBack => {
            let items = list(next());
            let found = if prim == Prim::DequeFront {
                items.first()
            } else {
                items.last()
            };
            done(option(program, found.cloned()))
        }
        Prim::HeapNew => done(Value::Heap(Seq::new())),
        Prim::HeapPush => {
            let mut items = list(next());
            let item = next();
            let at = items.rank(|stored| compare(program, stored, &item).is_le());
            items.insert(at, item);
            written(Value::Heap(items))
        }
        Prim::HeapPop => {
            let mut items = list(next());
            let popped = items.remove(0);
            answered(option(program, popped), Value::Heap(items))
        }
        Prim::HeapPeek => done(option(program, list(next()).first().cloned())),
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
        Prim::StrChars => done(Value::List(
            text(&next())
                .chars()
                .map(|character| Value::str(character.encode_utf8(&mut [0; 4])))
                .collect(),
        )),
        Prim::StrLines => done(Value::List(text(&next()).lines().map(Value::str).collect())),
        Prim::StrSplit => {
            let (whole, separator) = (next(), next());
            if text(&separator).is_empty() {
                return panic("split separator must not be empty".to_string());
            }
            done(Value::List(
                text(&whole)
                    .split(text(&separator))
                    .map(Value::str)
                    .collect(),
            ))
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
                Some(length) if length > GUEST_MEMORY => {
                    Outcome::Outside("a string past the guest memory budget")
                }
                Some(_) => done(Value::str(&text(&whole).repeat(times))),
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
        Prim::Revocable
        | Prim::Revoke
        | Prim::Files(_)
        | Prim::Net(_)
        | Prim::Process(_)
        | Prim::Component(..) => {
            unreachable!("resource calls run on the machine")
        }
        Prim::Sleep | Prim::ReadLine | Prim::ReadBytes | Prim::ReadUntil => {
            unreachable!("host waits run on the machine")
        }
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

/// `[P-SECRET]`'s draw of `count` octets, at most 2^20, from the host.
fn drawn(host: &mut Host<'_>, what: &str, count: i64) -> Result<Vec<u8>, Outcome> {
    const MOST: i64 = 1 << 20;
    if !(0..=MOST).contains(&count) {
        return Err(panic(format!(
            "secrets.{what} needs 0 <= bytes <= {MOST}, got {count}"
        )));
    }
    host.driver().secret_bytes(count as usize).map_err(|error| {
        panic(format!(
            "secrets.{what} could not draw from the host: {}",
            error.message
        ))
    })
}

/// RFC 4648 section 5 without padding.
fn base64_url(octets: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = Vec::with_capacity(octets.len().div_ceil(3) * 4);
    for chunk in octets.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (index, octet)| {
            word | u32::from(*octet) << (16 - 8 * index)
        });
        for sextet in 0..=chunk.len() {
            text.push(ALPHABET[(word >> (18 - 6 * sextet) & 0x3f) as usize]);
        }
    }
    text
}

/// `secrets.int(low, high)`: whole 64-bit draws, a draw past the last whole multiple of the range refused,
/// so no residue is likelier than another.
fn secret_between(host: &mut Host<'_>, low: i64, high: i64) -> Outcome {
    if low > high {
        return panic(format!(
            "secrets.int({low}, {high}) has its low bound above its high bound"
        ));
    }
    let width = (i128::from(high) - i128::from(low) + 1) as u128;
    let space = 1u128 << 64;
    let accepted = space - space % width;
    loop {
        let octets = match drawn(host, "int", 8) {
            Ok(octets) => octets,
            Err(outcome) => return outcome,
        };
        let mut word = [0u8; 8];
        let drew = octets.len().min(8);
        word[..drew].copy_from_slice(&octets[..drew]);
        let word = u128::from(u64::from_le_bytes(word));
        if word < accepted {
            return done(Value::Int(
                (i128::from(low) + (word % width) as i128) as i64,
            ));
        }
    }
}

fn sealed(value: &Value) -> &[u8] {
    match value {
        Value::Secret(octets) => octets,
        _ => &[],
    }
}

/// `[P-SECRET]`: once the set exceeds either bound, every eligible message is hidden.
fn remember(remembered: &mut Option<Vec<String>>, text: &str) {
    let Some(texts) = remembered else {
        return;
    };
    if text.len() < 12 || texts.iter().any(|known| known == text) {
        return;
    }
    if texts.len() == 1024 || texts.iter().map(String::len).sum::<usize>() + text.len() > 1_048_576
    {
        *remembered = None;
    } else {
        texts.push(text.to_string());
    }
}

/// A panic message with each remembered secret text replaced by `<redacted>`, the longest first.
pub(crate) fn redacted(remembered: Option<&[String]>, message: String) -> String {
    if message.len() < 12 {
        return message;
    }
    let Some(texts) = remembered else {
        return "<redacted>".to_owned();
    };
    let mut longest: Vec<&String> = texts.iter().collect();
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

/// An integer's value when an `i128` holds it: a `Uint128` past `i128::MAX` has none.
fn exact_value(width: Option<Width>, value: i128) -> Option<i128> {
    (width != Some(Width::U128) || value >= 0).then_some(value)
}

fn shown_integer(width: Option<Width>, value: i128) -> String {
    match width {
        Some(Width::U128) => (value as u128).to_string(),
        _ => value.to_string(),
    }
}

/// `Uint128` arithmetic on its bits, `None` where the exact result leaves the domain.
fn wide(family: Family, op: IntOp, a: u128, b: u128) -> Option<u128> {
    let exact = match op {
        IntOp::Add => a.checked_add(b),
        IntOp::Sub => a.checked_sub(b),
        IntOp::Mul => a.checked_mul(b),
        IntOp::Div => a.checked_div(b),
        IntOp::Rem => a.checked_rem(b),
        IntOp::Neg => (a == 0).then_some(0),
        IntOp::Abs => Some(a),
        IntOp::Shl | IntOp::Shr | IntOp::Pow => None,
    };
    match family {
        Family::Checked => exact,
        Family::Wrapping => Some(exact.unwrap_or(match op {
            IntOp::Add => a.wrapping_add(b),
            IntOp::Sub => a.wrapping_sub(b),
            IntOp::Mul => a.wrapping_mul(b),
            IntOp::Neg => a.wrapping_neg(),
            _ => a,
        })),
        Family::Saturating => Some(exact.unwrap_or(match op {
            IntOp::Sub | IntOp::Neg => 0,
            _ => u128::MAX,
        })),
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

fn power(width: Option<Width>, family: Family, base: i128, exponent: u32) -> Option<i128> {
    if width == Some(Width::U128) {
        let base = base as u128;
        return match family {
            Family::Checked => base.checked_pow(exponent),
            Family::Wrapping => Some(base.wrapping_pow(exponent)),
            Family::Saturating => Some(base.saturating_pow(exponent)),
        }
        .map(|value| value as i128);
    }
    match family {
        Family::Checked => base
            .checked_pow(exponent)
            .filter(|&value| fits(width, value)),
        Family::Wrapping => Some(from_pattern(width, (base as u128).wrapping_pow(exponent))),
        Family::Saturating => Some(
            base.saturating_pow(exponent)
                .clamp(lowest(width), highest(width)),
        ),
    }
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
        IntOp::Pow => {
            let Ok(exponent) = u32::try_from(b) else {
                return panic("an exponent must be a Uint32".to_string());
            };
            power(width, family, a, exponent)
        }
        _ if width == Some(Width::U128) && !zero => {
            wide(family, op, a as u128, b as u128).map(|value| value as i128)
        }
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
            exact_value(width, value)
                .and_then(i128::checked_neg)
                .filter(|value| fits(width, *value))
                .map(|value| Value::of_integer(width, value))
                .ok_or_else(|| format!("{} overflow in negation", domain_name(width)))
        }
        (UnOp::BitNot, value) => {
            let (width, value) = value.integer().ok_or("a complement of no integer")?;
            Ok(Value::of_integer(
                width,
                from_pattern(width, pattern(width, !value)),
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
            let by_zero = b == 0 && matches!(op, BinOp::Div | BinOp::Rem);
            if width == Some(Width::U128) && !by_zero && !matches!(op, BinOp::Shl | BinOp::Shr) {
                let (x, y) = (a as u128, b as u128);
                let value = match op {
                    BinOp::Add => x.checked_add(y),
                    BinOp::Sub => x.checked_sub(y),
                    BinOp::Mul => x.checked_mul(y),
                    BinOp::Div => x.checked_div(y),
                    BinOp::Rem => x.checked_rem(y),
                    BinOp::BitAnd => Some(x & y),
                    BinOp::BitOr => Some(x | y),
                    _ => Some(x ^ y),
                };
                return value
                    .map(|value| Value::Fixed(Width::U128, value as i128))
                    .ok_or_else(overflow);
            }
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
    let (core, suffix, negative, numeric) = match value.integer() {
        None if matches!(value, Value::Float(_)) => {
            let Value::Float(float) = value else {
                unreachable!("a Float")
            };
            let magnitude = float.abs();
            let (digits, suffix) = match (format.kind, format.precision) {
                (Some(FormatKind::Percent), precision) => (percent(magnitude, precision), "%"),
                (Some(FormatKind::Scientific), Some(precision)) => {
                    (format!("{magnitude:.*e}", precision as usize), "")
                }
                (Some(FormatKind::Scientific), None) => (format!("{magnitude:e}"), ""),
                (_, Some(precision)) => (format!("{magnitude:.*}", precision as usize), ""),
                (_, None) => (format!("{magnitude:?}"), ""),
            };
            (digits, suffix, float.is_sign_negative(), true)
        }
        Some((width, number)) => {
            let (magnitude, number) = match width {
                Some(Width::U128) => (number as u128, 0),
                _ => (number.unsigned_abs(), number),
            };
            let digits = match format.kind {
                Some(FormatKind::HexLower) => format!("{magnitude:x}"),
                Some(FormatKind::HexUpper) => format!("{magnitude:X}"),
                Some(FormatKind::Binary) => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            (digits, "", number < 0, true)
        }
        None => (
            display(program, value),
            "",
            false,
            matches!(value, Value::Raw(_)),
        ),
    };
    let mut core = if format.comma && numeric {
        grouped(&core)
    } else {
        core
    };
    core.push_str(suffix);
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

fn percent(magnitude: f64, precision: Option<u32>) -> String {
    match precision {
        Some(precision) => {
            let precision = precision as usize;
            // Every finite binary64 value is a multiple of 2^-1074.
            let digits = (precision + 2).min(1074);
            let source = format!("{magnitude:.digits$}");
            let (integer, fraction) = source
                .split_once('.')
                .expect("percent source has two fractional digits");
            let mut shifted = format!("{integer}{}", &fraction[..2]);
            let first_digit = shifted
                .bytes()
                .position(|digit| digit != b'0')
                .unwrap_or(shifted.len() - 1);
            shifted.drain(..first_digit);
            if precision > 0 {
                shifted.push('.');
                shifted.push_str(&fraction[2..]);
                shifted.extend(std::iter::repeat_n('0', precision + 2 - digits));
            }
            shifted
        }
        None if magnitude == 0.0 => "0.0".to_string(),
        None => {
            let scientific = format!("{magnitude:e}");
            let (mantissa, exponent) = scientific
                .split_once('e')
                .expect("finite scientific Float has an exponent");
            let exponent = exponent
                .parse::<i32>()
                .expect("Float exponent is an integer")
                + 2;
            if !(-4..16).contains(&exponent) {
                return format!("{mantissa}e{exponent}");
            }
            let digits = mantissa.replace('.', "");
            let point = exponent + 1;
            if point <= 0 {
                return format!("0.{}{digits}", "0".repeat((-point) as usize));
            }
            let point = point as usize;
            if point >= digits.len() {
                return format!("{}{}.0", digits, "0".repeat(point - digits.len()));
            }
            format!("{}.{}", &digits[..point], &digits[point..])
        }
    }
}

fn grouped(digits: &str) -> String {
    if digits.contains(['e', 'E']) {
        return digits.to_string();
    }
    let (integer, fraction) = match digits.find('.') {
        Some(point) => digits.split_at(point),
        None => (digits, ""),
    };
    let mut grouped = String::new();
    for (index, digit) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped.push_str(fraction);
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
pub(crate) fn selection(
    start: i64,
    end: i64,
    inclusive: bool,
    length: usize,
) -> Option<(usize, usize)> {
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
