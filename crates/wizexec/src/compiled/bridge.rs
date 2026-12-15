use std::slice;

use crate::interp::builtins::{Output, STDIN_FAILED, draw_fraction, draw_integer};
use crate::runtime::observations::SourceSite;
use crate::runtime::{RuntimeDriver, host};
use wizir::span::Span;

use super::abi::{self, Context, SiteId, Status};
use super::scheduler::{self, Reply, Request};
use super::{ambient, start, tasks};

#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Print,
    Error,
    Write,
    Flush,
    Args,
    Executable,
    EnvVar,
    NowMs,
    MonotonicMs,
    SleepMs,
    RandomInt,
    RandomFloat,
    ReadLine,
    ReadBytes,
    ReadUntil,
    Exit,
}

#[repr(C)]
#[derive(Debug)]
pub struct Arguments {
    pub module: u32,
    pub start: u32,
    pub end: u32,
    pub data: *const u8,
    pub len: usize,
    pub layout: abi::LayoutId,
    pub first: i64,
    pub second: i64,
}

/// # Safety
/// The active task supplies its call site and lends a valid argument block. Its
/// bytes are initialized and readable throughout the call, and text is UTF-8.
/// A value-producing call supplies a writable, eight-byte aligned result word.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_host_call(
    context: *mut Context,
    operation: Operation,
    arguments: *const Arguments,
    result: *mut u8,
    site: SiteId,
) -> Status {
    // SAFETY: The caller lends the argument storage until its task resumes and this returns.
    let args = unsafe { &*arguments };
    let source = SourceSite {
        module: args.module,
        span: Span::new(args.start, args.end),
        body: None,
        pc: None,
    };
    // SAFETY: This synchronous step lends only the initialized byte window to the driver.
    let response = unsafe {
        let input = slice::from_raw_parts(args.data, args.len);
        start::with_driver(context, source, |driver| {
            prepare(driver, operation, args, input)
        })
    };
    // SAFETY: No runtime borrow crosses a suspension. The caller retains its result slot.
    unsafe {
        let value = match response {
            Ok(Answer::Wait(op)) => match scheduler::switch(context, Request::Wait(op)) {
                Reply::Completed(completion) => match completion.result {
                    Ok(host::Reply::Done) => Answer::Unit,
                    Ok(host::Reply::Stdin(bytes)) => Answer::Input(bytes),
                    Err(error) => {
                        let message = if matches!(operation, Operation::SleepMs) {
                            format!("sleep failed: {error}")
                        } else {
                            STDIN_FAILED.to_owned()
                        };
                        return start::panic_at(context, site, message);
                    }
                    _ => unreachable!("host reply does not match the submitted operation"),
                },
                Reply::Failed(error) => {
                    let status = start::deliver(context, error);
                    start::wizzy_trace(context, site);
                    return status;
                }
                _ => unreachable!("a wait returns a completion or an interruption"),
            },
            Ok(Answer::Exit(code)) => return tasks::perform(context, Request::Exit(code, site)),
            Ok(value) => value,
            Err(message) => return start::panic_at(context, site, message),
        };
        let header = match value {
            Answer::Unit => return abi::RETURNED,
            Answer::Bits(bits) => {
                result.cast::<u64>().write(bits);
                return abi::RETURNED;
            }
            Answer::Args(values) => ambient::strings(context, args.layout, &values).cast(),
            Answer::Optional(value) => ambient::optional(context, args.layout, value.as_deref()),
            Answer::Input(bytes) if matches!(operation, Operation::ReadLine) => {
                ambient::line(context, args.layout, bytes)
            }
            Answer::Input(bytes) => ambient::bytes(context, args.layout, bytes),
            Answer::Exit(_) | Answer::Wait(_) => {
                unreachable!("the request settled before publication")
            }
        };
        if header.is_null() {
            start::wizzy_trace(context, site);
            return abi::UNWINDING;
        }
        result.cast::<*mut abi::Header>().write(header);
        abi::RETURNED
    }
}

enum Answer {
    Unit,
    Bits(u64),
    Optional(Option<String>),
    Args(Vec<String>),
    Input(Option<Vec<u8>>),
    Wait(host::OpId),
    Exit(u8),
}

fn prepare(
    driver: &mut dyn RuntimeDriver,
    operation: Operation,
    args: &Arguments,
    input: &[u8],
) -> Result<Answer, String> {
    let text = || std::str::from_utf8(input).expect("text argument is UTF-8");
    let first = args.first;
    let second = args.second;
    let output = match operation {
        Operation::Print => Output::Line(text()),
        Operation::Error => Output::Error(text()),
        Operation::Write => Output::Bytes(input),
        Operation::Flush => Output::Flush,
        Operation::Args => return Ok(Answer::Args(driver.args().to_vec())),
        Operation::Executable => return Ok(Answer::Optional(driver.executable())),
        Operation::EnvVar => return Ok(Answer::Optional(driver.env_var(text()))),
        Operation::NowMs => return Ok(Answer::Bits(driver.now_ms() as u64)),
        Operation::MonotonicMs => return Ok(Answer::Bits(driver.monotonic_ms() as u64)),
        Operation::RandomInt => {
            return Ok(Answer::Bits(draw_integer(driver, first, second)? as u64));
        }
        Operation::RandomFloat => return Ok(Answer::Bits(draw_fraction(driver).to_bits())),
        Operation::SleepMs => {
            let ms = u64::try_from(first).map_err(|_| "sleep_ms needs a duration >= 0")?;
            return Ok(Answer::Wait(driver.submit(host::HostOp::Sleep { ms })));
        }
        Operation::ReadLine | Operation::ReadBytes | Operation::ReadUntil => {
            let (count, until, name) = if matches!(operation, Operation::ReadUntil) {
                (second, Some(first as u8), "read_until")
            } else {
                (first, None, "read_bytes")
            };
            let count =
                u64::try_from(count).map_err(|_| format!("{name} count {count} is negative"))?;
            let line = matches!(operation, Operation::ReadLine);
            return Ok(Answer::Wait(driver.submit(host::HostOp::Stdin {
                count,
                until,
                line,
            })));
        }
        Operation::Exit => {
            let code = u8::try_from(first).map_err(|_| format!("invalid exit code {first}"))?;
            driver.request_exit(code);
            return Ok(Answer::Exit(code));
        }
    };
    output.send(driver)?;
    Ok(Answer::Unit)
}

const _: abi::HostCall = wizzy_host_call;
