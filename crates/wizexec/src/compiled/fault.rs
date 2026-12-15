use std::ptr::{self, NonNull};

use super::abi::{
    self, Buffer, Closure, Context, Header, LayoutId, SiteId, SpawnEntry, Status, Task, TaskState,
    Text,
};
use super::failure::{Cause, Failure};
use super::scheduler::{self, Reply, Request, Spawn};
use super::{adapt, sites, start, tasks, text};
use crate::execution::{FaultKind, MemoryCharge};

#[repr(C)]
#[derive(Debug)]
pub struct Fault {
    header: Header,
    failure: Failure,
    storage: MemoryCharge,
    supervisor: SiteId,
    restarts: u32,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum TextOp {
    Message,
    Summary,
    Report,
    Site,
}

struct Reservation {
    block: NonNull<Fault>,
    storage: MemoryCharge,
}

impl Reservation {
    unsafe fn new(context: *mut Context, layout: LayoutId, failure: &Failure) -> Option<Self> {
        // SAFETY: Only a filled fault may be published or retired through its layout.
        unsafe {
            let storage = start::reserve_storage(context, failure.storage_bytes())?;
            let block = start::wizzy_alloc(context, layout, size_of::<Fault>() as u64);
            Some(Self {
                block: NonNull::new(block.cast())?,
                storage,
            })
        }
    }

    fn fill(self, failure: Failure, supervisor: SiteId, restarts: u32) -> *mut Header {
        let dst = self.block.as_ptr();
        // SAFETY: The allocator initialized the header. The reservation owns every remaining field.
        unsafe {
            ptr::addr_of_mut!((*dst).failure).write(failure);
            ptr::addr_of_mut!((*dst).storage).write(self.storage);
            ptr::addr_of_mut!((*dst).supervisor).write(supervisor);
            ptr::addr_of_mut!((*dst).restarts).write(restarts);
        }
        dst.cast()
    }
}

#[unsafe(export_name = crate::compiled_symbol!(wizzy_fault_kind))]
pub extern "C" fn wizzy_fault_kind(fault: &Fault) -> u32 {
    fault.failure.cause.fault_kind().unwrap_or(FaultKind::Panic) as u32
}

#[unsafe(export_name = crate::compiled_symbol!(wizzy_fault_restarts))]
pub extern "C" fn wizzy_fault_restarts(fault: &Fault) -> i64 {
    i64::from(fault.restarts)
}

/// # Safety
/// The caller retains a fault from this run and supplies the String layout.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_fault_text))]
pub unsafe extern "C" fn wizzy_fault_text(
    context: *mut Context,
    fault: &Fault,
    layout: LayoutId,
    operation: TextOp,
) -> *mut Text {
    let failure = &fault.failure;
    // SAFETY: All source coordinates and names belong to the running image.
    unsafe {
        let value = start::inspect(context, None, |table| {
            Ok(match operation {
                TextOp::Message => sites::message(&failure.cause),
                TextOp::Site => sites::location(failure, table.sites, table.names).to_owned(),
                TextOp::Summary | TextOp::Report => {
                    let mut rendered = sites::render(failure, table.sites, table.names);
                    if matches!(operation, TextOp::Summary) {
                        rendered.truncate(rendered.lines().next().unwrap_or_default().len());
                    }
                    rendered
                }
            })
        })
        .expect("source metadata is immutable");
        let value = start::access(context, |_, services, _| services.caps.redact(value));
        text::owned_text(context, layout, &value)
    }
}

/// # Safety
/// The caller retains a fault from the active run until the failure is installed.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_fault_propagate))]
pub unsafe extern "C" fn wizzy_fault_propagate(context: *mut Context, fault: &Fault) -> Status {
    let mut raised = fault.failure.clone();
    raised.supervisors = std::iter::once(fault.supervisor)
        .chain(fault.failure.supervisors.iter().copied())
        .collect();
    // SAFETY: The active frame transfers an independent copy of this failure.
    unsafe { start::deliver(context, raised) }
}

fn suppressed(failure: &Failure) -> Vec<&Failure> {
    let mut found = Vec::new();
    let mut pending = failure.suppressed.iter().rev().collect::<Vec<_>>();
    while let Some(failure) = pending.pop() {
        if matches!(failure.cause, Cause::Interrupted) {
            pending.extend(failure.suppressed.iter().rev());
        } else if !matches!(failure.cause, Cause::Termination(_)) {
            found.push(failure);
        }
    }
    found
}

/// # Safety
/// The caller retains a fault from this run and supplies the List<Fault> layout.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_fault_suppressed))]
pub unsafe extern "C" fn wizzy_fault_suppressed(
    context: *mut Context,
    fault: &Fault,
    layout: LayoutId,
) -> *mut Buffer {
    let failures = suppressed(&fault.failure);
    // SAFETY: The buffer publishes only its initialized prefix, including on refusal.
    unsafe {
        let element = start::inspect(context, None, |table| Ok(table.slots(layout, 0)[0].layout))
            .expect("list element");
        let bytes = size_of::<Buffer>() + size_of_val(failures.as_slice());
        let buffer = start::wizzy_alloc(context, layout, bytes as u64).cast::<Buffer>();
        if buffer.is_null() {
            return buffer;
        }
        (*buffer).len = 0;
        (*buffer).capacity = failures.len() as u64;
        let dst = buffer.add(1).cast::<*mut Header>();
        for (index, failure) in failures.into_iter().enumerate() {
            let Some(mut reserved) = Reservation::new(context, element, failure) else {
                (*buffer).header.count.set(0);
                start::wizzy_free(context, buffer.cast());
                return ptr::null_mut();
            };
            let copy = failure.clone();
            reserved.storage.truncate(copy.storage_bytes());
            dst.add(index)
                .write(reserved.fill(copy, fault.supervisor, fault.restarts));
            (*buffer).len += 1;
        }
        buffer
    }
}

unsafe fn contained_failure(
    context: *mut Context,
    layout: LayoutId,
    failure: Failure,
    supervisor: SiteId,
    restarts: u32,
) -> *mut Header {
    // SAFETY: Err holds one fault pointer. Its zero slot owns nothing on refusal.
    unsafe {
        let (bytes, slot) = start::inspect(context, None, |table| {
            Ok((table.variant(layout, 1).1.bytes, table.slots(layout, 1)[0]))
        })
        .expect("Err field");
        let result = start::wizzy_alloc(context, layout, u64::from(bytes));
        if !result.is_null() {
            (*result).tag = 1;
            let field = result.byte_add(slot.offset as usize).cast::<*mut Header>();
            if let Some(reserved) = Reservation::new(context, slot.layout, &failure) {
                field.write_unaligned(reserved.fill(failure, supervisor, restarts));
                return result;
            }
            field.write_unaligned(ptr::null_mut());
            (*result).count.set(0);
            start::wizzy_free(context, result);
        }
        start::deliver(context, failure);
        start::wizzy_suppress(context);
        ptr::null_mut()
    }
}

unsafe fn success(
    context: *mut Context,
    mut handle: NonNull<Task>,
    layout: LayoutId,
) -> *mut Header {
    // SAFETY: Only the private domain owns the retired result. Move its count on success.
    unsafe {
        let task = handle.as_mut();
        if task.state != TaskState::Done {
            let status = start::deliver(context, Failure::new(Cause::Interrupted));
            tasks::retire(context, [handle], status);
            return ptr::null_mut();
        }
        let (bytes, slot) = start::inspect(context, None, |table| {
            Ok((table.variant(layout, 0).1.bytes, table.slots(layout, 0)[0]))
        })
        .expect("Ok field");
        let result = start::wizzy_alloc(context, layout, u64::from(bytes));
        if result.is_null() {
            tasks::retire(context, [handle], abi::UNWINDING);
        } else {
            let width = adapt::width(slot.repr);
            let src = task.result.as_mut_ptr().cast::<u8>();
            ptr::copy_nonoverlapping(src, result.cast::<u8>().add(slot.offset as usize), width);
            src.write_bytes(0, width);
            task.state = TaskState::Taken;
            tasks::retire(context, [handle], abi::RETURNED);
        }
        result
    }
}

unsafe fn attempt(
    context: *mut Context,
    spawn: Spawn,
    output: LayoutId,
) -> Result<*mut Header, Failure> {
    // SAFETY: Admission transfers the closure to the child. Every other path retires it here.
    unsafe {
        match scheduler::switch(context, Request::Supervise(spawn)) {
            Reply::Domain(handles, Some(error)) => {
                let status = start::deliver(context, error);
                tasks::retire(context, handles, status);
                Err(start::take_failure(context))
            }
            Reply::Domain(handles, None) => {
                let mut handles = handles.into_iter();
                let handle = handles.next().expect("a domain owns its task");
                if tasks::retire(context, handles, abi::RETURNED) != abi::RETURNED {
                    tasks::retire(context, [handle], abi::UNWINDING);
                    return Err(start::take_failure(context));
                }
                Ok(success(context, handle, output))
            }
            Reply::Failed(error) => {
                let status = start::deliver(context, error);
                let cleanup = start::wizzy_cleanup(context, spawn.closure.as_ptr().cast());
                start::merge(context, status, cleanup);
                Ok(ptr::null_mut())
            }
            Reply::Retired(handles, Some(error)) => {
                let status = start::deliver(context, error);
                tasks::retire(context, handles, status);
                Ok(ptr::null_mut())
            }
            _ => unreachable!("supervision must await its private scope"),
        }
    }
}

/// # Safety
/// The caller transfers one closure count, lends the optional Restart policy, and
/// supplies matching task and Result layouts. Restartable captures are copyable.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_supervise))]
pub unsafe extern "C" fn wizzy_supervise(
    context: *mut Context,
    closure: NonNull<Closure>,
    entry: SpawnEntry,
    layout: LayoutId,
    output: LayoutId,
    policy: *const Header,
    site: SiteId,
) -> *mut Header {
    // SAFETY: The caller keeps the policy live, and each attempt consumes one closure count.
    unsafe {
        let limit = if let Some(policy) = policy.as_ref() {
            let offset = start::inspect(context, None, |table| {
                Ok(table.slots(policy.layout, 0)[0].offset)
            })
            .expect("restart policy");
            let value = ptr::from_ref(policy)
                .byte_add(offset as usize)
                .cast::<i64>()
                .read_unaligned();
            let Ok(limit) = u32::try_from(value) else {
                let status = start::deliver(
                    context,
                    Failure::new(Cause::Panic(
                        "invalid WIR operand for `supervise`".to_owned(),
                    )),
                );
                let cleanup = start::wizzy_cleanup(context, closure.as_ptr().cast());
                start::merge(context, status, cleanup);
                return ptr::null_mut();
            };
            limit
        } else {
            0
        };
        let spawn = Spawn {
            closure,
            entry,
            layout,
            site,
            caller: (*context).caller,
        };
        let mut restarts = 0;
        loop {
            let saved = restarts < limit;
            if saved {
                let count = &closure.as_ref().header.count;
                count.set(count.get() + 1);
            }
            let outcome = attempt(context, spawn, output);
            let contained = outcome
                .as_ref()
                .is_err_and(|failure| failure.cause.fault_kind().is_some());
            if saved && contained {
                restarts += 1;
                continue;
            }
            if saved {
                start::wizzy_cleanup(context, closure.as_ptr().cast());
            }
            return match outcome {
                Ok(result) => result,
                Err(failure) if contained => {
                    contained_failure(context, output, failure, site, restarts)
                }
                Err(error) => {
                    start::deliver(context, error);
                    ptr::null_mut()
                }
            };
        }
    }
}
