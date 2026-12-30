use std::cell::RefCell;
use std::ptr::{self, NonNull};

use super::Refused;
use super::abi::{self, Context, Header, LayoutId, SiteId, Status, Text, TrapKind};
use super::failure::{Cause, Failure, Unwind};
use super::object::{Objects, Release, ReleaseStack};
use super::services::Services;
use crate::execution::{
    ConfigurationError, ExecutionProfile, FUEL, GuestMemory, MemoryCharge, TaskKey,
};
use crate::runtime::RuntimeDriver;

struct PendingClose {
    close: abi::Close,
    value: NonNull<Header>,
    depth: u32,
    resumes: u64,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) identity: Option<(TaskKey, bool)>,
    pending: Vec<PendingClose>,
    /// How many times the running close's nest has reached the stack floor and resumed above it.
    resumes: u64,
    retired: Vec<NonNull<Header>>,
    pub(super) unwind: Unwind,
    pub(super) discarding: bool,
    /// Whether an open scope stores a failure, in reach or not, which only changes while the task is suspended.
    pub(super) scope_failed: bool,
}

impl State {
    pub(super) fn cancellation_due(&self) -> bool {
        self.identity.is_some_and(|(_, cancelling)| cancelling) && !self.unwind.shielded()
    }
}

pub(super) struct Task<'run, 'data> {
    pub(super) state: &'run mut State,
    memory: &'run RefCell<Objects<'data>>,
    pub(super) driver: &'run mut dyn RuntimeDriver,
    pub(super) services: &'run mut Services<'data>,
    scheduling: Option<super::scheduler::Scheduling<'run>>,
}

impl Task<'_, '_> {
    fn allocated(&mut self, result: Result<NonNull<Header>, Refused>) -> *mut Header {
        match result {
            Ok(block) => block.as_ptr(),
            Err(error) => {
                self.state.unwind.raise(Cause::Memory(error), None);
                ptr::null_mut()
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Image<'data> {
    pub entry: abi::Entry,
    pub table: super::layouts::Table<'data>,
    pub frame: usize,
    pub constants: usize,
    pub launch: &'data crate::authority::Launch,
    pub declarations: &'data wizir::image::Declarations,
    pub components: Option<super::foreign::Support>,
}

/// # Safety
/// The entry and every closer must be live code compiled against this table.
/// The frame bound includes the calling convention's stack overhead.
pub unsafe fn run(
    Image {
        entry,
        table,
        frame,
        constants,
        launch,
        declarations,
        components,
    }: Image<'_>,
    profile: ExecutionProfile,
    driver: &mut dyn RuntimeDriver,
) -> Result<Result<(), Failure>, ConfigurationError> {
    driver.begin_execution(profile)?;
    let memory = RefCell::new(Objects::new(table, profile.max_memory()));
    let mut services = Services::new(launch);
    let prepared = super::foreign::Session::link(launch, declarations, components, driver, frame);
    let status = prepared.and_then(|foreign| {
        services.foreign = foreign;
        // SAFETY: All tasks and constants retire before this run releases its code and table.
        unsafe {
            super::scheduler::run(
                entry,
                profile,
                frame,
                constants,
                &memory,
                driver,
                &mut services,
            )
        }
    });
    for handle in services.caps.take_directories() {
        driver.release_directory(handle);
    }
    crate::interp::heap::record_guest_peak(memory.borrow().memory());
    let stats = memory.borrow().stats();
    debug_assert_eq!(memory.borrow().memory().live(), 0);
    debug_assert_eq!(stats.live, 0);
    debug_assert_eq!(stats.allocations, stats.frees);
    drop(memory);
    crate::interp::heap::record_native_pool(stats);
    if driver.finish().is_err()
        && status
            .as_ref()
            .err()
            .is_none_or(|failure| failure.exit_code() == 0)
    {
        let mut failure = Failure::new(Cause::Flush);
        failure.suppressed.extend(status.err());
        return Ok(Err(failure));
    }
    Ok(status)
}

pub fn enter(
    memory: &RefCell<Objects<'_>>,
    profile: ExecutionProfile,
    floor: usize,
    driver: &mut dyn RuntimeDriver,
    body: impl FnOnce(&mut Context) -> Status,
) -> Result<(), Failure> {
    let mut state = State::default();
    let status = activate(
        &mut state,
        memory,
        driver,
        &mut Services::default(),
        None,
        |task| {
            let mut context = Context {
                depth_limit: profile.max_call_depth(),
                fuel: FUEL,
                floor,
                stack_cursor: ptr::from_ref(&floor).addr(),
                memory: memory.borrow().memory().account_ptr(),
                task,
                ..Context::new()
            };
            body(&mut context)
        },
    );
    state.unwind.finish(status)
}

pub(super) fn activate<'run, 'data, R>(
    state: &'run mut State,
    memory: &'run RefCell<Objects<'data>>,
    driver: &'run mut dyn RuntimeDriver,
    services: &'run mut Services<'data>,
    scheduling: Option<super::scheduler::Scheduling<'run>>,
    body: impl FnOnce(*mut ()) -> R,
) -> R {
    let mut task = Task {
        state,
        memory,
        driver,
        services,
        scheduling,
    };
    body(ptr::from_mut(&mut task).cast())
}

pub(super) unsafe fn take_failure(context: *mut Context) -> Failure {
    // SAFETY: The callee has returned its unwinding status to this active context.
    unsafe { active(context, |task| task.state.unwind.take()) }
}

pub(super) unsafe fn deliver(context: *mut Context, failure: Failure) -> Status {
    // SAFETY: The resumed coroutine owns the current activation.
    unsafe { active(context, |task| task.state.unwind.deliver(failure)) }
}

unsafe fn active<R>(context: *mut Context, visit: impl FnOnce(&mut Task<'_, '_>) -> R) -> R {
    // SAFETY: No reference to an activation survives a suspension or guest call.
    unsafe {
        let task = &mut *(*context).task.cast::<Task<'_, '_>>();
        let result = visit(task);
        if !task.memory.borrow().retired.is_empty() {
            task.state
                .retired
                .append(&mut task.memory.borrow_mut().retired);
            (*context).retired = 1;
        }
        result
    }
}

pub(super) unsafe fn access<R>(
    context: *mut Context,
    operation: impl FnOnce(&mut Objects<'_>, &mut Services<'_>, &mut dyn RuntimeDriver) -> R,
) -> R {
    // SAFETY: The access ends before reentry, suspension or another task can run.
    unsafe {
        active(context, |task| {
            operation(&mut task.memory.borrow_mut(), task.services, task.driver)
        })
    }
}

pub(super) unsafe fn scheduling<R>(
    context: *mut Context,
    operation: impl FnOnce(
        &mut super::scheduler::Scheduling<'_>,
        TaskKey,
        &GuestMemory,
        &mut dyn RuntimeDriver,
    ) -> R,
) -> R {
    // SAFETY: Only this activation can borrow the scheduler state; no task switch or guest call occurs.
    unsafe {
        active(context, |task| {
            let key = task
                .state
                .identity
                .expect("a scheduled task has an identity")
                .0;
            let scheduling = task.scheduling.as_mut().expect("the task is scheduled");
            operation(scheduling, key, task.memory.borrow().memory(), task.driver)
        })
    }
}

pub(super) unsafe fn reserve_storage(context: *mut Context, bytes: usize) -> Option<MemoryCharge> {
    // SAFETY: The reservation belongs to the current execution and may outlive this task.
    unsafe {
        active(context, |task| {
            let objects = task.memory.borrow();
            let charge = objects.memory().reserve(objects.task(), bytes);
            match charge {
                Ok(charge) => Some(charge),
                Err(limit) => {
                    task.state
                        .unwind
                        .raise(Cause::Memory(Refused::Limit(Box::new(limit))), None);
                    None
                }
            }
        })
    }
}

pub(super) unsafe fn inspect<R>(
    context: *mut Context,
    site: Option<SiteId>,
    operation: impl FnOnce(super::layouts::Table<'_>) -> Result<R, Refused>,
) -> Option<R> {
    // SAFETY: Runtime operations inspect immutable layout data while the current task is stopped.
    unsafe {
        active(context, |task| {
            let table = task.memory.borrow().table();
            match operation(table) {
                Ok(result) => Some(result),
                Err(error) => {
                    task.state.unwind.raise(Cause::Memory(error), site);
                    None
                }
            }
        })
    }
}

pub(super) unsafe fn panic_at(context: *mut Context, site: SiteId, message: String) -> Status {
    // SAFETY: A runtime entry is called on the running task.
    unsafe {
        active(context, |task| {
            task.state
                .unwind
                .raise(Cause::Panic(task.services.caps.redact(message)), Some(site))
        })
    }
}

/// # Safety
/// The current constant's body failed. Its slot is live and uninitialized.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_remember))]
pub unsafe extern "C" fn wizzy_remember(context: *mut Context, slot: *mut abi::Constant) {
    // SAFETY: The caller owns the slot until publication and a failure is pending.
    unsafe {
        if let Some(failure) = active(context, |task| task.state.unwind.permanent()) {
            (*slot).failure = Some(Box::new(failure));
            (*slot).state = abi::RAISED;
        }
    }
}

/// # Safety
/// The slot holds the failure of this constant in the active run.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_replay))]
pub unsafe extern "C" fn wizzy_replay(context: *mut Context, slot: *const abi::Constant) {
    // SAFETY: The state was checked by the generated constant reference.
    unsafe {
        active(context, |task| {
            task.state
                .unwind
                .replay((*slot).failure.as_deref().expect("a remembered failure"));
        });
    }
}

/// # Safety
/// The active task holds the backing list of a verified element transfer.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_retire_index))]
pub unsafe extern "C" fn wizzy_retire_index(
    context: *mut Context,
    buffer: *mut abi::Buffer,
    index: u64,
    site: SiteId,
) -> Status {
    let buffer = NonNull::new(buffer).expect("a list has an initialized buffer");
    // SAFETY: The cleanup plan names the same stable place as the transfer.
    unsafe {
        active(context, |task| {
            if task.memory.borrow_mut().retire_index(buffer, index) {
                abi::RETURNED
            } else {
                task.state.unwind.raise(
                    Cause::Panic(crate::interp::value::PlaceError::Vacancy.to_string()),
                    Some(site),
                )
            }
        })
    }
}

/// # Safety
/// The index and length belong to the failed projection at this site of the active task.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_index_error))]
pub unsafe extern "C" fn wizzy_index_error(
    context: *mut Context,
    index: i64,
    len: u64,
    site: SiteId,
) -> Status {
    // SAFETY: The caller supplies the running task and its projection site.
    unsafe {
        panic_at(
            context,
            site,
            format!("index {index} is out of bounds (length {len})"),
        )
    }
}

/// # Safety
/// The range and length belong to the projection at the given site on the active task.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_slice_len))]
pub unsafe extern "C" fn wizzy_slice_len(
    context: *mut Context,
    from: i64,
    to: i64,
    inclusive: u8,
    len: u64,
    site: SiteId,
) -> i64 {
    let request = crate::interp::value::SliceRequest::new(from, to, inclusive != 0);
    match request.bounds(len as usize) {
        Ok((start, end)) => (end - start) as i64,
        Err(message) => {
            // SAFETY: The caller supplies the active task and its projection site.
            unsafe { panic_at(context, site, message) };
            -1
        }
    }
}

/// # Safety
/// The destination owns its window, the segment borrows a distinct count and the
/// two buffers share a copyable element layout. Both descriptors live on the caller's stack.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_splice))]
pub unsafe extern "C" fn wizzy_splice(
    context: *mut Context,
    destination: *mut abi::Sequence,
    from: u64,
    removed: u64,
    replacement: *const abi::Sequence,
    site: SiteId,
) -> Status {
    // SAFETY: Only the destination changes, after every fallible check succeeds.
    unsafe {
        let destination = &mut *destination;
        if from > destination.len || removed > destination.len - from {
            let request = crate::interp::value::SliceRequest::new(
                from as i64,
                from.saturating_add(removed) as i64,
                false,
            );
            let message = request.bounds(destination.len as usize).unwrap_err();
            return panic_at(context, site, message);
        }
        active(context, |task| {
            let result = task
                .memory
                .borrow_mut()
                .splice(destination, from, removed, &*replacement);
            match result {
                Ok(()) => abi::RETURNED,
                Err(error) => task.state.unwind.raise(Cause::Memory(error), Some(site)),
            }
        })
    }
}

/// # Safety
/// Both windows borrow initialized buffers of the same element type for the call.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_concat))]
pub unsafe extern "C" fn wizzy_concat(
    context: *mut Context,
    left: *const abi::Sequence,
    right: *const abi::Sequence,
) -> *mut abi::Buffer {
    // SAFETY: The two source windows stay live until the result owns its child counts.
    unsafe {
        active(context, |task| {
            let result = task.memory.borrow_mut().concat(&*left, &*right);
            task.allocated(result.map(NonNull::cast)).cast()
        })
    }
}

/// # Safety
/// The caller owns the given window of a live buffer with the specified layout.
/// Any elements outside the window are copyable.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_reserve))]
pub unsafe extern "C" fn wizzy_reserve(
    context: *mut Context,
    sequence: *mut abi::Sequence,
    layout: LayoutId,
    additional: u64,
) -> Status {
    // SAFETY: Compiled code lends the window exclusively until this call returns.
    unsafe {
        active(context, |task| {
            let result = task
                .memory
                .borrow_mut()
                .reserve(&mut *sequence, layout, additional);
            match result {
                Ok(()) => abi::RETURNED,
                Err(error) => task.state.unwind.raise(Cause::Memory(error), None),
            }
        })
    }
}

pub(super) unsafe fn exhausted(context: *mut Context) -> *mut Header {
    // SAFETY: The allocation entry holds the active task.
    unsafe { active(context, |task| task.allocated(Err(Refused::Exhausted))) }
}

/// # Safety
/// The source is an initialized borrowed value. The destination is disjoint writable
/// storage for the target. It takes ownership only when the call succeeds.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_adapt))]
pub unsafe extern "C" fn wizzy_adapt(
    context: *mut Context,
    source: LayoutId,
    src: *const u8,
    target: LayoutId,
    dst: *mut u8,
) -> Status {
    // SAFETY: Adaptation does not call guest code or retain the task borrow.
    unsafe {
        active(context, |task| {
            let result = task.memory.borrow_mut().adapt(source, src, target, dst);
            match result {
                Ok(()) => abi::RETURNED,
                Err(cause) => task.state.unwind.raise(cause, None),
            }
        })
    }
}

/// Moves an owned value to another type, or closes it and reports the failure.
pub(super) unsafe fn transfer(
    context: *mut Context,
    source: LayoutId,
    src: *const u8,
    target: LayoutId,
    dst: *mut u8,
) -> Status {
    // SAFETY: The caller owns the source value and writable storage for the target.
    unsafe {
        let refused = access(context, |memory, _, _| {
            let result = memory.transfer(source, src, target, dst);
            let repr = memory.table().layouts[source.0 as usize].repr;
            result.err().map(|cause| (cause, repr))
        });
        let Some((cause, repr)) = refused else {
            return abi::RETURNED;
        };
        let status = deliver(context, Failure::new(cause));
        match super::adapt::owner(repr, src) {
            Some(owner) => {
                let next = wizzy_cleanup(context, owner.as_ptr());
                merge(context, status, next)
            }
            None => status,
        }
    }
}

/// # Safety
/// The context is active. The requested size includes the full header and matches the
/// layout and tag the caller will initialize before any use of the returned object.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_alloc))]
pub unsafe extern "C" fn wizzy_alloc(
    context: *mut Context,
    layout: LayoutId,
    bytes: u64,
) -> *mut Header {
    // SAFETY: The caller holds the running context exclusively.
    unsafe {
        active(context, |task| {
            let allocation = task.memory.borrow_mut().allocate(layout, bytes as usize);
            task.allocated(allocation)
        })
    }
}

/// # Safety
/// The active task owns the queues left by its last channel releases.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_collect))]
pub unsafe extern "C" fn wizzy_collect(context: *mut Context) -> Status {
    let mut status = abi::RETURNED;
    // SAFETY: Detach the batch before guest closers can retire further channels.
    unsafe {
        while (*context).retired != 0 {
            (*context).retired = 0;
            let packets = active(context, |task| std::mem::take(&mut task.state.retired));
            for packet in packets {
                let next = wizzy_cleanup(context, packet.as_ptr());
                status = merge(context, status, next);
            }
        }
    }
    status
}

/// # Safety
/// The context is active. The caller just decremented the object's last count to zero.
/// The object's initialized fields and live child counts match its layout.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_free))]
pub unsafe extern "C" fn wizzy_free(context: *mut Context, object: *mut Header) {
    let root = NonNull::new(object).expect("a counted object");
    // SAFETY: The last count transfers this object to the active task's pool.
    unsafe {
        active(context, |task| {
            task.memory.borrow_mut().free(root);
        });
    }
}

/// # Safety
/// The active task gives up one intact owner. All reachable layouts and closers must
/// belong to the running program. A closer consumes its argument even on failure.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_cleanup))]
pub unsafe extern "C" fn wizzy_cleanup(context: *mut Context, object: *mut Header) -> Status {
    // SAFETY: The caller transfers one intact owner.
    unsafe { cleanup(context, object, Release::Abandoned) }
}

/// # Safety
/// The task owns the argument of the current closer. Only its remaining fields
/// are abandoned, as calling the root closer again would recurse.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_retire))]
pub unsafe extern "C" fn wizzy_retire(context: *mut Context, object: *mut Header) -> Status {
    // SAFETY: The caller transfers the current closer's argument.
    unsafe { cleanup(context, object, Release::Retiring) }
}

unsafe fn cleanup(context: *mut Context, object: *mut Header, mut release: Release) -> Status {
    let Some(root) = NonNull::new(object) else {
        return abi::RETURNED;
    };
    // SAFETY: An intact owner holds a live count until this decrement.
    let count = unsafe { &root.as_ref().count };
    count.set(count.get() - 1);
    if count.get() != 0 {
        return abi::RETURNED;
    }
    let mut first = Some(root);
    let mut pending = ReleaseStack::default();
    let mut result = abi::RETURNED;
    loop {
        // SAFETY: Every queued value is exclusively owned. No task or pool borrow
        // survives a call to guest code, which may allocate or clean up recursively.
        let next = unsafe {
            active(context, |task| {
                let release = if task.state.discarding {
                    Release::Consumed
                } else {
                    release
                };
                task.memory
                    .borrow_mut()
                    .drain(first.take(), &mut pending, release)
            })
        };
        let Some((close, value)) = next else {
            return result;
        };
        release = Release::Abandoned;
        // A host release runs no guest code and nests nothing, so the headroom below the floor holds it.
        let releases = ptr::fn_addr_eq(close, super::bridge::release as abi::Close);
        // SAFETY: The table supplies the consuming entry for this concrete layout.
        // At the floor, keep the obligation and unwind to a frame that can run it.
        let status = unsafe {
            if !releases && ptr::from_ref(&result).addr() <= (*context).floor {
                let depth = (*context).depth;
                let queued = active(context, |task| {
                    let resumes = task.state.resumes + 1;
                    let refused = {
                        let memory = task.memory.borrow();
                        super::fiber::refuses_resume(resumes, memory.memory().limit())
                            .map(|bytes| memory.frame_refusal(bytes))
                    };
                    let queued = refused.is_none();
                    let cause = if let Some(limit) = refused {
                        Cause::Memory(Refused::Limit(Box::new(limit)))
                    } else {
                        task.state.pending.push(PendingClose {
                            close,
                            value,
                            depth,
                            resumes,
                        });
                        Cause::Postponed
                    };
                    task.state.unwind.raise(cause, None);
                    queued
                });
                if !queued {
                    value.as_ref().count.set(0);
                    first = Some(value);
                    release = Release::Retiring;
                }
                abi::UNWINDING
            } else {
                if !releases {
                    (*context).admission = abi::Admission::Cleanup;
                }
                let status = run_close(context, close, value);
                if status == abi::UNWINDING
                    && super::fiber::recovered(ptr::from_ref(&result).addr(), (*context).floor)
                {
                    finish_closes(context, status)
                } else {
                    status
                }
            }
        };
        // SAFETY: The task retains the prior failure until all its closers return.
        result = unsafe { merge(context, result, status) };
    }
}

pub(super) unsafe fn merge(context: *mut Context, earlier: Status, later: Status) -> Status {
    if earlier == abi::UNWINDING && later == abi::UNWINDING {
        // SAFETY: Both this failure and the earlier one are still pending.
        unsafe { wizzy_suppress(context) };
    }
    earlier | later
}

pub(super) unsafe fn finish_closes(context: *mut Context, mut status: Status) -> Status {
    let mut work = Vec::new();
    loop {
        // SAFETY: Queued closers each hold one intact owner. Resume nested obligations
        // before older siblings with the same permits occupied as at the point of release.
        unsafe {
            let discarding = active(context, |task| {
                work.extend(task.state.pending.drain(..).rev());
                task.state.discarding
            });
            let Some(PendingClose {
                close,
                value,
                depth,
                resumes,
            }) = work.pop()
            else {
                return status;
            };
            if discarding {
                cleanup(context, value.as_ptr(), Release::Consumed);
                continue;
            }
            let saved = std::mem::replace(&mut (*context).depth, depth);
            (*context).admission = abi::Admission::Cleanup;
            let outer = active(context, |task| {
                std::mem::replace(&mut task.state.resumes, resumes)
            });
            let result = run_close(context, close, value);
            (*context).depth = saved;
            active(context, |task| {
                task.state.resumes = outer;
                if status == abi::UNWINDING && result == abi::UNWINDING {
                    task.state.unwind.suppress_resumed();
                }
            });
            status |= result;
        }
    }
}

unsafe fn run_close(context: *mut Context, close: abi::Close, value: NonNull<Header>) -> Status {
    // SAFETY: The closer consumes this layout’s owner. Reacquire the active task
    // after the call because the closer may have suspended and resumed.
    unsafe {
        let previous = (*context).caller;
        let site = active(context, |task| task.state.unwind.enter_close());
        let link = site.map(|site| abi::Caller { previous, site });
        if let Some(link) = &link {
            (*context).caller = link;
        }
        let status = close(context, value.as_ptr());
        (*context).caller = previous;
        active(context, |task| {
            task.state.unwind.leave_close(status);
            if status == abi::RETURNED && !(*context).dirty && task.state.cancellation_due() {
                return task.state.unwind.raise(Cause::Interrupted, None);
            }
            if task.state.scope_failed {
                (*context).interrupt = 1;
            }
            status
        })
    }
}

/// # Safety
/// The context is active and owns one count of an initialized object with valid child counts.
/// A null return leaves the original count with the caller.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_separate))]
pub unsafe extern "C" fn wizzy_separate(context: *mut Context, object: *mut Header) -> *mut Header {
    let source = NonNull::new(object).expect("a counted object");
    // SAFETY: The current task owns the source count for the duration of this copy.
    unsafe {
        active(context, |task| {
            let copy = task.memory.borrow_mut().separate(source);
            task.allocated(copy)
        })
    }
}

/// # Safety
/// The context is active. The message is borrowed UTF-8 text, live through this call.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_panic))]
pub unsafe extern "C" fn wizzy_panic(
    context: *mut Context,
    message: *mut Text,
    site: SiteId,
) -> Status {
    // SAFETY: Text's length counts initialized UTF-8 bytes immediately following the header.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(message.add(1).cast::<u8>(), (*message).len as usize);
        let text = std::str::from_utf8(bytes)
            .expect("Wizzy text is UTF-8")
            .to_owned();
        active(context, |task| {
            task.state
                .unwind
                .raise(Cause::Panic(task.services.caps.redact(text)), Some(site))
        })
    }
}

/// # Safety
/// The caller retains a verified None or Err variant throughout rendering.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_unwrap_failed))]
pub unsafe extern "C" fn wizzy_unwrap_failed(
    context: *mut Context,
    object: *const Header,
    site: SiteId,
) -> Status {
    // SAFETY: Rendering takes the address of the held pointer, as for any enum slot.
    unsafe {
        let shown = inspect(context, Some(site), |table| {
            super::display::render(
                table,
                super::layouts::Repr::Pointer,
                ptr::from_ref(&object).cast(),
            )
        });
        match shown {
            Some(value) => panic_at(context, site, format!("unwrap on {value}")),
            None => abi::UNWINDING,
        }
    }
}

/// # Safety
/// The context is active and the trap belongs to this body's site.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_trap))]
pub unsafe extern "C" fn wizzy_trap(context: *mut Context, kind: u32, site: SiteId) -> Status {
    let trap = TrapKind::from_raw(kind).expect("a compiled trap");
    // SAFETY: The current body holds the active context.
    unsafe {
        active(context, |task| {
            task.state.unwind.raise(Cause::Trap(trap), Some(site))
        })
    }
}

/// # Safety
/// The caller owns the running context and a site in its program.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_stack_exhausted))]
pub unsafe extern "C" fn wizzy_stack_exhausted(context: *mut Context, site: SiteId) -> Status {
    // SAFETY: The attempted call has not yet transferred any arguments.
    unsafe {
        active(context, |task| {
            task.state
                .unwind
                .raise(Cause::Memory(Refused::Exhausted), Some(site))
        })
    }
}

/// # Safety
/// The context belongs to the task whose attempted frame exceeded the remaining budget.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_memory_exceeded))]
pub unsafe extern "C" fn wizzy_memory_exceeded(
    context: *mut Context,
    bytes: usize,
    site: SiteId,
) -> Status {
    // SAFETY: The caller has not yet charged or entered this frame.
    unsafe {
        active(context, |task| {
            let refused = task.memory.borrow().frame_refusal(bytes);
            task.state
                .unwind
                .raise(Cause::FrameMemory(Box::new(refused)), Some(site))
        })
    }
}

/// # Safety
/// The context holds the active caller's depth.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_depth_exceeded))]
pub unsafe extern "C" fn wizzy_depth_exceeded(context: *mut Context, site: SiteId) -> Status {
    // SAFETY: The profile bounds the admitted depth well below u32::MAX.
    unsafe {
        let limit = (*context).depth_limit;
        let attempted = (*context).depth + 1;
        active(context, |task| {
            let key = task.state.identity.map_or(TaskKey::ROOT, |(key, _)| key);
            task.state.unwind.raise(
                Cause::Depth {
                    limit,
                    attempted,
                    task: key,
                },
                Some(site),
            )
        })
    }
}

/// # Safety
/// The context is active and a failure is returning across this call site.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_trace))]
pub unsafe extern "C" fn wizzy_trace(context: *mut Context, site: SiteId) {
    // SAFETY: The current frame owns the active unwinding context.
    unsafe {
        active(context, |task| {
            task.state.unwind.trace(site);
        });
    }
}

/// # Safety
/// The context is active. A cleanup has failed while another failure was already unwinding.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_suppress))]
pub unsafe extern "C" fn wizzy_suppress(context: *mut Context) {
    // SAFETY: The cleanup returned to the unwinding frame on this task.
    unsafe { active(context, |task| task.state.unwind.suppress()) }
}

/// # Safety
/// The context belongs to the running task.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_checkpoint))]
pub unsafe extern "C" fn wizzy_checkpoint(
    context: *mut Context,
    site: SiteId,
    entry: abi::Admission,
) -> Status {
    // A constant or a default argument is no function entry: what is pending waits for the next checkpoint.
    if matches!(entry, abi::Admission::Synthetic) {
        return abi::RETURNED;
    }
    // SAFETY: No guest code runs while the active task is borrowed.
    unsafe {
        if (*context).dirty {
            (*context).fuel = FUEL;
            return abi::RETURNED;
        }
        let yield_turn = (*context).fuel == 0;
        let suspends = !(*context).yielder.is_null();
        if suspends
            && std::mem::take(&mut (*context).interrupt) != 0
            && matches!(entry, abi::Admission::Guest)
            && active(context, |task| task.state.scope_failed)
        {
            let status = super::tasks::checkpoint(context, SiteId::CALLER, false);
            if status != abi::RETURNED {
                // The call never runs, so the unit its entry took is not spent.
                (*context).fuel += 1;
            }
            if status != abi::RETURNED || !yield_turn {
                return status;
            }
        }
        if yield_turn {
            (*context).fuel = FUEL;
        }
        if suspends {
            return super::tasks::checkpoint(context, site, yield_turn);
        }
        active(context, |task| {
            if (*context).interrupt == 0 || task.state.unwind.shielded() {
                abi::RETURNED
            } else {
                (*context).interrupt = 0;
                task.state.unwind.raise(Cause::Interrupted, Some(site))
            }
        })
    }
}

#[unsafe(export_name = crate::compiled_symbol!(wizzy_float_rem))]
pub extern "C" fn wizzy_float_rem(left: f64, right: f64) -> f64 {
    left % right
}

const _: abi::Checkpoint = wizzy_checkpoint;
const _: abi::Alloc = wizzy_alloc;
const _: abi::Free = wizzy_free;
const _: abi::Close = wizzy_cleanup;
const _: abi::Close = wizzy_retire;
const _: abi::Reserve = wizzy_reserve;
const _: abi::Separate = wizzy_separate;
const _: abi::Panic = wizzy_panic;
const _: abi::Trap = wizzy_trap;
const _: abi::MemoryExceeded = wizzy_memory_exceeded;
const _: abi::DepthExceeded = wizzy_depth_exceeded;
const _: abi::Trace = wizzy_trace;
const _: abi::Suppress = wizzy_suppress;
