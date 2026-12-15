use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

use super::abi::{self, Closure, Context, Header, LayoutId, Status};
use super::failure::{Cause, Failure};
use super::layouts::{Repr, Slot};
use super::{Refused, marshal, start};
use crate::interp::value::{Callback, Value};

type Storage = [MaybeUninit<u64>; 3];

#[derive(Clone, Copy)]
struct Target {
    layout: LayoutId,
    closure: NonNull<Closure>,
}

#[derive(Default)]
pub(super) struct Registry(Vec<(Callback, Target)>);

impl Registry {
    pub(super) unsafe fn register(&mut self, layout: LayoutId, closure: NonNull<Closure>) -> Value {
        let key = Callback::new();
        // SAFETY: One count lives with the run until the last foreign holder retires.
        unsafe {
            let count = &closure.as_ref().header.count;
            count.set(count.get() + 1);
        }
        self.0.push((key.clone(), Target { layout, closure }));
        Value::Callback(key)
    }

    fn resolve(&self, key: &Callback) -> Option<Target> {
        self.0
            .iter()
            .rev()
            .find_map(|(current, target)| current.same(key).then_some(*target))
    }

    fn expired(&mut self, finishing: bool) -> Vec<NonNull<Header>> {
        let mut released = Vec::new();
        self.0.retain(|(key, target)| {
            if !finishing && key.retained() {
                return true;
            }
            released.push(target.closure.cast());
            false
        });
        released
    }
}

pub(super) unsafe fn collect(context: *mut Context, status: Status, finishing: bool) -> Status {
    // SAFETY: Counts are detached before a closer can call back into the same machine.
    unsafe {
        let released = start::access(context, |_, services, _| {
            services.callbacks.expired(finishing)
        });
        let mut status = status;
        for closure in released.into_iter().rev() {
            let next = start::wizzy_cleanup(context, closure.as_ptr());
            status = start::merge(context, status, next);
        }
        status
    }
}

unsafe fn owned(storage: &Storage, slot: Slot) -> Option<NonNull<Header>> {
    if matches!(slot.repr, Repr::Pointer | Repr::Sequence) {
        // SAFETY: An initialized counted slot begins with its single owned pointer.
        unsafe { NonNull::new(storage.as_ptr().cast::<*mut Header>().read()) }
    } else {
        None
    }
}

fn invalid(message: &str) -> Failure {
    Failure::new(Cause::Panic(message.to_owned()))
}

fn exhausted() -> Failure {
    Failure::new(Cause::Memory(Refused::Exhausted))
}

pub(super) unsafe fn invoke(
    context: *mut Context,
    callable: &Value,
    args: &[Value],
) -> Result<Value, Failure> {
    let Value::Callback(token) = callable else {
        return Err(invalid("a foreign call requires a compiled function"));
    };
    // SAFETY: The token lives across reentry. Only the current run can resolve it, and the
    // adapter consumes the initialized input slots even when the guest does not return.
    unsafe {
        let floor = (*context).floor;
        if ptr::from_ref(&floor).addr() <= floor {
            return Err(exhausted());
        }
        let mut inputs = Vec::<Storage>::new();
        inputs
            .try_reserve_exact(args.len())
            .map_err(|_| exhausted())?;
        let (target, entry, result) = start::access(context, |memory, services, _| {
            let target = services
                .callbacks
                .resolve(token)
                .ok_or_else(|| invalid("the callback belongs to another execution"))?;
            let table = memory.table();
            let entry = table.layouts[target.layout.0 as usize]
                .callback
                .ok_or_else(|| invalid("a callback needs an invocation adapter"))?;
            let (result, params) = table
                .slots(target.layout, 0)
                .split_last()
                .ok_or_else(|| invalid("a callback needs a result type"))?;
            if params.len() != args.len() {
                return Err(invalid(
                    "callback argument count does not match its declaration",
                ));
            }
            for (slot, value) in params.iter().zip(args) {
                let mut storage = [MaybeUninit::uninit(); 3];
                if let Err(error) = marshal::write(
                    memory,
                    slot.layout,
                    value,
                    storage.as_mut_ptr().cast(),
                    floor,
                ) {
                    for (input, param) in inputs.iter().zip(params).rev() {
                        if let Some(owner) = owned(input, *param) {
                            memory.consume(owner);
                        }
                    }
                    return Err(Failure::new(Cause::Memory(error)));
                }
                inputs.push(storage);
            }
            Ok((target, entry, *result))
        })?;
        let mut output = [MaybeUninit::uninit(); 3];
        let status = entry(
            context,
            target.closure.as_ptr(),
            output.as_mut_ptr().cast(),
            inputs.as_ptr().cast(),
        );
        if status != abi::RETURNED {
            return Err(start::take_failure(context));
        }
        let answer = start::access(context, |memory, services, _| {
            marshal::read(
                memory.table(),
                result.layout,
                output.as_ptr().cast(),
                floor,
                &mut services.callbacks,
            )
        });
        if let Some(owner) = owned(&output, result) {
            let status = start::wizzy_cleanup(context, owner.as_ptr());
            if status != abi::RETURNED {
                return Err(start::take_failure(context));
            }
        }
        answer.map_err(|error| Failure::new(Cause::Memory(error)))
    }
}
