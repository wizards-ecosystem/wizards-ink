use std::mem::MaybeUninit;
use std::ptr;

use crate::execution::FailureCause;
use crate::interp::Panic;
use crate::interp::builtins::{Host, Outcome, Prepared, wait_kind};
use crate::interp::value::Value;
use crate::runtime::observations::SourceSite;
use wizir::builtin::Builtin;
use wizir::ids::ModuleId;
use wizir::span::Span;

use super::abi::{self, Context, Header, LayoutId, SiteId, Status};
use super::failure::{Cause, Failure, HostOrigin};
use super::layouts::{Kind, Table};
use super::scheduler::{self, Reply, Request};
use super::{display, marshal, start, tasks, text};

#[repr(C)]
#[derive(Debug)]
pub struct Handle {
    header: Header,
    pub(super) value: Value,
}

#[repr(C)]
#[derive(Debug)]
pub struct Argument {
    pub layout: LayoutId,
    pub data: [MaybeUninit<u64>; 3],
}

#[repr(C)]
#[derive(Debug)]
pub struct Arguments {
    pub module: u32,
    pub start: u32,
    pub end: u32,
    pub layout: LayoutId,
    pub count: u32,
    pub values: *const Argument,
}

fn builtin(index: u32) -> Builtin {
    wizir::language::functions()[index as usize].kind
}

fn foreign(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::NativeTwin
            | Builtin::NativeCall
            | Builtin::ComponentInstantiate
            | Builtin::ComponentCall
            | Builtin::ComponentClose
    )
}

unsafe fn invoke(
    context: *mut Context,
    kind: Builtin,
    mut args: Vec<Value>,
    module: ModuleId,
    span: Span,
) -> Result<Outcome, Failure> {
    // SAFETY: A wait retains only owned values on this stack. No driver borrow crosses the switch.
    unsafe {
        if foreign(kind) {
            return super::foreign::invoke(context, kind, &args, module, span);
        }
        let Some(wait) = wait_kind(kind) else {
            return Ok(start::access(context, |_, services, driver| {
                let host: &mut dyn Host = &mut services.bind(driver);
                host.builtin(kind, &mut args, &[], module, span)
            }));
        };
        if let Reply::Failed(error) = scheduler::switch(context, Request::Poll) {
            return Err(error);
        }
        let pending = start::access(context, |_, services, driver| {
            let host: &mut dyn Host = &mut services.bind(driver);
            host.driver().observation_site(Some(SourceSite {
                module: module.0,
                span,
                body: None,
                pc: None,
            }));
            let prepared = host.begin_wait(wait, &args, module, span);
            let result = match prepared {
                Ok(Prepared::Submit(op)) => Ok(Err(host.driver().submit(op))),
                Ok(Prepared::Done(reply)) => Ok(Ok(reply)),
                Err(error) => Err(host_failure(error)),
            };
            host.driver().observation_site(None);
            result
        })?;
        let reply = match pending {
            Ok(reply) => reply,
            Err(op) => match scheduler::switch(context, Request::Wait(op)) {
                Reply::Completed(completion) => completion.result,
                Reply::Failed(error) => return Err(error),
                _ => unreachable!("a host wait returns a completion or an interruption"),
            },
        };
        Ok(start::access(context, |_, services, driver| {
            let host: &mut dyn Host = &mut services.bind(driver);
            host.end_wait(wait, args, &[], reply, module, span)
        }))
    }
}

fn close(host: &mut dyn Host, index: u32, value: Value) -> Outcome {
    host.builtin(
        builtin(index),
        &mut vec![value],
        &[],
        ModuleId(0),
        Span::new(0, 0),
    )
}

fn discard(host: &mut dyn Host, table: Table<'_>, value: Value) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Host(ref handle) => {
                let id = handle.id().0;
                if let Some(layout) = table.layouts.iter().find(|row| {
                    row.kind == Kind::Handle && row.nominal == id && row.host_release != u32::MAX
                }) {
                    let _ = close(host, layout.host_release, value);
                }
            }
            Value::Tuple(fields) | Value::Struct(fields) | Value::Enum(fields) => {
                pending.extend(fields.iter().cloned());
            }
            Value::List(list) => pending.extend(list.into_vec()),
            _ => {}
        }
    }
}

pub(super) unsafe extern "C" fn release(context: *mut Context, object: *mut Header) -> Status {
    // SAFETY: The last reference is restored only for this closer and consumed by retire.
    unsafe {
        let outcome = start::access(context, |memory, services, driver| {
            let index = memory.table().layouts[(*object).layout.0 as usize].host_release;
            close(
                &mut services.bind(driver),
                index,
                (*object.cast::<Handle>()).value.clone(),
            )
        });
        let status = match outcome {
            Ok(_) => abi::RETURNED,
            Err(error) => start::deliver(context, host_failure(error.panic)),
        };
        let released = start::wizzy_retire(context, object);
        start::merge(context, status, released)
    }
}

/// # Safety
/// The active entry supplies its root handle layout and takes one count on success.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_root))]
pub unsafe extern "C" fn wizzy_root(context: *mut Context, layout: LayoutId) -> *mut Header {
    let mut root: *mut Header = ptr::null_mut();
    // SAFETY: The launch supplied this root, and the pointer slot fits one owned handle.
    unsafe {
        let result = start::access(context, |memory, services, _| {
            let value = services.root.take().expect("one root per launch");
            marshal::write(
                memory,
                layout,
                &value,
                ptr::from_mut(&mut root).cast(),
                (*context).floor,
            )
        });
        if let Err(error) = result {
            start::deliver(context, Failure::new(Cause::Memory(error)));
        }
    }
    root
}

/// # Safety
/// The entry transfers its initialized Result<Unit, E> with a displayable error.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_outcome))]
pub unsafe extern "C" fn wizzy_outcome(context: *mut Context, result: *mut Header) -> Status {
    // SAFETY: The checked entry returns one complete variant and its sole field.
    unsafe {
        let status = if (*result).tag == 0 {
            abi::RETURNED
        } else {
            let rendered = start::inspect(context, None, |table| {
                let field = table.slots((*result).layout, 1)[0];
                let at = result.byte_add(field.offset as usize).cast::<u8>();
                if table.layouts[field.layout.0 as usize].kind == Kind::Text {
                    Ok(text::text_str(at.cast::<*const abi::Text>().read_unaligned()).to_owned())
                } else {
                    display::render(table, field.repr, at)
                }
            });
            match rendered {
                Some(text) => {
                    let text = start::access(context, |_, services, _| services.caps.redact(text));
                    start::deliver(context, Failure::new(Cause::Entry(text)))
                }
                None => abi::UNWINDING,
            }
        };
        let released = start::wizzy_cleanup(context, result);
        start::merge(context, status, released)
    }
}

/// # Safety
/// The verified call supplies the exact language row and live, layout-matched
/// argument slots. The result has room for its representation. Only the first
/// inout parameter can be changed and the caller lends it exclusively.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_host_call))]
pub unsafe extern "C" fn wizzy_host_call(
    context: *mut Context,
    index: u32,
    arguments: *const Arguments,
    result: *mut u8,
    site: SiteId,
) -> Status {
    // SAFETY: The suspended frame retains every operand until the operation has settled.
    unsafe {
        let args = &*arguments;
        let inputs = std::slice::from_raw_parts(args.values, args.count as usize);
        let kind = builtin(index);
        let values = start::access(context, |memory, services, _| {
            let table = memory.table();
            inputs
                .iter()
                .map(|arg| {
                    marshal::read(
                        table,
                        arg.layout,
                        arg.data.as_ptr().cast(),
                        (*context).floor,
                        &mut services.callbacks,
                    )
                })
                .collect::<Result<Vec<_>, _>>()
        });
        let outcome = match values {
            Ok(values) => invoke(
                context,
                kind,
                values,
                ModuleId(args.module),
                Span::new(args.start, args.end),
            ),
            Err(error) => Err(Failure::new(Cause::Memory(error))),
        };
        let answer = match outcome {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) => {
                if let FailureCause::Termination(code) = &error.panic.cause {
                    return tasks::perform(context, Request::Exit(*code, site));
                }
                drop(error.owned);
                return failed(context, host_failure(error.panic), site, kind);
            }
            Err(error) => return failed(context, error, site, kind),
        };
        if foreign(kind)
            && super::callbacks::collect(context, abi::RETURNED, false) != abi::RETURNED
        {
            start::access(context, |memory, services, driver| {
                let host = &mut services.bind(driver);
                discard(host, memory.table(), answer.value);
                if let Some(updated) = answer.writeback {
                    discard(host, memory.table(), updated);
                }
            });
            start::wizzy_trace(context, site);
            return abi::UNWINDING;
        }
        let published = start::access(context, |memory, services, driver| {
            if let Some(updated) = answer.writeback {
                let first = &inputs[0];
                assert_eq!(
                    memory.table().layouts[first.layout.0 as usize].kind,
                    Kind::Handle
                );
                let handle = first.data.as_ptr().cast::<*mut Handle>().read();
                (*handle).value = updated;
            }
            let stored =
                marshal::write(memory, args.layout, &answer.value, result, (*context).floor);
            if stored.is_err() {
                discard(&mut services.bind(driver), memory.table(), answer.value);
            }
            stored
        });
        match published {
            Ok(()) => abi::RETURNED,
            Err(error) => {
                let status = start::deliver(context, Failure::new(Cause::Memory(error)));
                start::wizzy_trace(context, site);
                status
            }
        }
    }
}

unsafe fn failed(context: *mut Context, failure: Failure, site: SiteId, kind: Builtin) -> Status {
    // SAFETY: Failure propagation precedes any cleanup initiated by the boundary.
    unsafe {
        let status = start::deliver(context, failure);
        start::wizzy_trace(context, site);
        if foreign(kind) {
            super::callbacks::collect(context, status, false)
        } else {
            status
        }
    }
}

fn host_failure(panic: Box<Panic>) -> Failure {
    enum Step {
        Enter(Panic),
        Finish(Panic, usize),
    }

    let mut pending = vec![Step::Enter(*panic)];
    let mut complete = Vec::<Failure>::new();
    while let Some(step) = pending.pop() {
        match step {
            Step::Enter(mut panic) => {
                let children = std::mem::take(&mut panic.suppressed);
                let count = children.len();
                pending.push(Step::Finish(panic, count));
                pending.extend(children.into_iter().rev().map(Step::Enter));
            }
            Step::Finish(panic, count) => {
                let mut failure = Failure::new(match panic.cause {
                    FailureCause::Panic => Cause::Panic(panic.message.clone()),
                    FailureCause::Deadlock => Cause::Deadlock,
                    FailureCause::Cancellation => Cause::Interrupted,
                    FailureCause::Termination(code) => Cause::Termination(code),
                    FailureCause::ResourceLimit(limit) => Cause::ResourceLimit(Box::new(limit)),
                    FailureCause::ComponentTrap(fault) => Cause::ComponentTrap(Box::new(fault)),
                });
                failure.origin = Some(Box::new(HostOrigin {
                    message: panic.message,
                    module: panic.module,
                    span: panic.span,
                    stack: panic.stack,
                    location: None,
                }));
                failure.suppressed = complete.split_off(complete.len() - count);
                complete.push(failure);
            }
        }
    }
    complete.pop().expect("one host failure")
}

const _: abi::HostCall = wizzy_host_call;
