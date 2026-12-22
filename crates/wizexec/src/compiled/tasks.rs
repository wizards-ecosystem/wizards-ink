use std::ptr::{self, NonNull};

use super::abi::{
    self, Closure, Context, Header, LayoutId, ScopeAction, SiteId, SpawnEntry, Status, Task,
    TaskState,
};
use super::scheduler::{self, Reply, Request};
use super::start;

pub(super) unsafe fn perform(context: *mut Context, request: Request) -> Status {
    // SAFETY: Every operand stays owned by the suspended frame until it receives a reply.
    unsafe {
        match scheduler::switch(context, request) {
            Reply::Ready => abi::RETURNED,
            Reply::Failed(error) => start::deliver(context, error),
            _ => unreachable!("a status request has no payload"),
        }
    }
}

pub(super) unsafe fn checkpoint(context: *mut Context, site: SiteId, yield_turn: bool) -> Status {
    let request = if yield_turn {
        Request::Yield
    } else {
        Request::Poll
    };
    // SAFETY: The resumed activation owns the failure and its source location.
    unsafe {
        let status = perform(context, request);
        if status != abi::RETURNED {
            start::wizzy_trace(context, site);
        }
        status
    }
}

/// # Safety
/// The task owns this scope boundary and retires it once on every exit.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_scope))]
pub unsafe extern "C" fn wizzy_scope(
    context: *mut Context,
    action: ScopeAction,
    site: SiteId,
) -> Status {
    // SAFETY: Only a quiescent scope transfers its handles to the owner for cleanup.
    unsafe {
        match scheduler::switch(context, Request::Scope(action, site)) {
            Reply::Ready => abi::RETURNED,
            Reply::Failed(error) => start::deliver(context, error),
            Reply::Retired(handles, error) => {
                let mut status =
                    error.map_or(abi::RETURNED, |error| start::deliver(context, error));
                if status == abi::UNWINDING && matches!(action, ScopeAction::Unwind) {
                    start::wizzy_suppress(context);
                    status = abi::RETURNED;
                }
                retire(context, handles, status)
            }
            _ => unreachable!("a scope returns only retired handles"),
        }
    }
}

pub(super) unsafe fn finish(context: *mut Context, mut status: Status) -> Status {
    // SAFETY: The final frame is still active. Retiring completed results can
    // unblock a detached child or produce another cleanup obligation.
    unsafe {
        loop {
            match scheduler::switch(context, Request::Finish) {
                Reply::Ready => return status,
                Reply::Retired(handles, failure) => {
                    if let Some(failure) = failure {
                        let next = start::deliver(context, failure);
                        status = start::merge(context, status, next);
                    }
                    status = retire(context, handles, status);
                    let next = start::wizzy_collect(context);
                    status = start::merge(context, status, next);
                    status = start::finish_closes(context, status);
                }
                _ => unreachable!("a final frame takes only detached results"),
            }
        }
    }
}

pub(super) unsafe fn retire(
    context: *mut Context,
    handles: impl IntoIterator<Item = NonNull<Task>>,
    mut status: Status,
) -> Status {
    // SAFETY: Only the scope owner takes unclaimed results after all its children retire.
    unsafe {
        for handle in handles {
            let task = handle.as_ptr();
            if (*task).state == TaskState::Done {
                (*task).state = TaskState::Exited;
                let id = (*task).header.layout;
                let counted = start::inspect(context, None, |table| {
                    Ok(!table.payload(id, 0).2.is_empty())
                })
                .expect("task result layout");
                if counted {
                    let slot = ptr::addr_of_mut!((*task).result).cast::<*mut Header>();
                    let result = slot.replace(ptr::null_mut());
                    let released = start::wizzy_cleanup(context, result);
                    status = start::merge(context, status, released);
                }
            }
            let released = start::wizzy_cleanup(context, task.cast());
            status = start::merge(context, status, released);
        }
    }
    status
}

/// # Safety
/// The closure and adapter agree on the zero-argument signature and task result layout.
/// The caller retains the closure throughout this request.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_spawn))]
pub unsafe extern "C" fn wizzy_spawn(
    context: *mut Context,
    closure: NonNull<Closure>,
    entry: SpawnEntry,
    layout: LayoutId,
    site: SiteId,
) -> *mut Task {
    // SAFETY: The scheduler takes its own closure count on successful admission.
    unsafe {
        match scheduler::switch(
            context,
            Request::Spawn(scheduler::Spawn {
                closure,
                entry,
                layout,
                site,
                caller: (*context).caller,
            }),
        ) {
            Reply::Spawned(handle) => handle.as_ptr(),
            Reply::Failed(error) => {
                start::deliver(context, error);
                ptr::null_mut()
            }
            _ => unreachable!("a spawn returns a handle or a failure"),
        }
    }
}

/// # Safety
/// The caller holds the task handle until this returns, then moves the result on success. The
/// layout is the task's at the type the caller holds it, which the result is left at.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_join))]
pub unsafe extern "C" fn wizzy_join(
    context: *mut Context,
    handle: NonNull<Task>,
    layout: LayoutId,
) -> Status {
    // SAFETY: The caller owns a handle throughout the wait, and a settled task's result with it.
    unsafe {
        let status = perform(context, Request::Join(handle));
        let task = handle.as_ptr();
        let held = (*task).header.layout;
        if status != abi::RETURNED || held == layout {
            return status;
        }
        let [from, to] = start::access(context, |memory, _, _| {
            [held, layout].map(|id| memory.table().slots(id, 0)[0].layout)
        });
        if from == LayoutId::ABSENT {
            return status;
        }
        let result = ptr::replace(
            ptr::addr_of_mut!((*task).result),
            [std::mem::MaybeUninit::zeroed(); 3],
        );
        (*task).header.layout = layout;
        start::transfer(
            context,
            from,
            result.as_ptr().cast(),
            to,
            ptr::addr_of_mut!((*task).result).cast(),
        )
    }
}

/// # Safety
/// The caller holds the task handle until this returns.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_cancel))]
pub unsafe extern "C" fn wizzy_cancel(context: *mut Context, handle: NonNull<Task>) -> Status {
    // SAFETY: The caller owns a handle throughout the request.
    unsafe { perform(context, Request::Cancel(handle)) }
}
