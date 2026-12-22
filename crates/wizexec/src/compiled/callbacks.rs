use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

use super::abi::{self, Bridge, CallbackEntry, Closure, Context, Header, LayoutId, Status};
use super::adapt::owner;
use super::failure::{Cause, Failure};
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
                        if let Some(owner) = owner(param.repr, input.as_ptr().cast()) {
                            memory.consume(owner);
                        }
                    }
                    return Err(Failure::new(Cause::Memory(error)));
                }
                inputs.push(storage);
            }
            Ok((target, entry, *result))
        })?;
        let mut output: Storage = [MaybeUninit::uninit(); 3];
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
        if let Some(owner) = owner(result.repr, output.as_ptr().cast()) {
            let status = start::wizzy_cleanup(context, owner.as_ptr());
            if status != abi::RETURNED {
                return Err(start::take_failure(context));
            }
        }
        answer.map_err(|error| Failure::new(Cause::Memory(error)))
    }
}

/// Converts a bridged call's arguments in place and gives the entry that takes them.
///
/// # Safety
/// The closure is live. The arguments are owned values of the type `layout` in slots of 24 bytes. They
/// are the target's on success and closed on failure.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_bridge_arguments))]
pub unsafe extern "C" fn wizzy_bridge_arguments(
    context: *mut Context,
    closure: NonNull<Bridge>,
    layout: LayoutId,
    inputs: *mut Storage,
    entry: *mut CallbackEntry,
) -> Status {
    // SAFETY: Both function types list one slot for each argument and then the result. Each argument
    // is owned at exactly one of the two types throughout.
    unsafe {
        let source = closure.as_ref().source;
        let refused = start::access(context, |memory, _, _| {
            let table = memory.table();
            let (_, params) = table.slots(layout, 0).split_last().expect("a result type");
            let wanted = table.slots(source, 0);
            entry.write(
                table.layouts[source.0 as usize]
                    .callback
                    .expect("a bridged function type has a packed entry"),
            );
            for (index, (from, to)) in params.iter().zip(wanted).enumerate() {
                let input = inputs.add(index);
                let mut value: Storage = [MaybeUninit::uninit(); 3];
                let converted = memory.transfer(
                    from.layout,
                    input.cast(),
                    to.layout,
                    value.as_mut_ptr().cast(),
                );
                if let Err(cause) = converted {
                    let owners = wanted[..index]
                        .iter()
                        .chain(&params[index..])
                        .enumerate()
                        .filter_map(|(at, slot)| owner(slot.repr, inputs.add(at).cast()))
                        .collect::<Vec<_>>();
                    return Some((cause, owners));
                }
                input.write(value);
            }
            None
        });
        let Some((cause, owners)) = refused else {
            return abi::RETURNED;
        };
        let mut status = start::deliver(context, Failure::new(cause));
        for owner in owners.into_iter().rev() {
            let next = start::wizzy_cleanup(context, owner.as_ptr());
            status = start::merge(context, status, next);
        }
        status
    }
}

/// Converts a bridged call's result in place.
///
/// # Safety
/// The closure is live and its target returned `result`, an owned value in a slot of 24 bytes. On
/// failure the value is closed.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_bridge_result))]
pub unsafe extern "C" fn wizzy_bridge_result(
    context: *mut Context,
    closure: NonNull<Bridge>,
    layout: LayoutId,
    result: *mut Storage,
) -> Status {
    // SAFETY: A function type's last slot is its result.
    unsafe {
        let source = closure.as_ref().source;
        let [from, to] = start::access(context, |memory, _, _| {
            [source, layout].map(|ty| {
                let slots = memory.table().slots(ty, 0);
                slots.last().expect("a result type").layout
            })
        });
        let value = result.read();
        start::transfer(context, from, value.as_ptr().cast(), to, result.cast())
    }
}
