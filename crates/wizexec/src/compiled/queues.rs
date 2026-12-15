use std::mem::size_of;
use std::ptr;

use super::abi::{self, Context, Header, SiteId, Status, Store};
use super::layouts::Kind;
use super::{queue, start, stores};

/// # Safety
/// `store` is uniquely owned with spare capacity. `value` is a disjoint,
/// initialized element whose count transfers to the store only on success.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_queue_push))]
pub unsafe extern "C" fn wizzy_queue_push(
    context: *mut Context,
    store: *mut Store,
    front: u8,
    value: *const u8,
    site: SiteId,
) -> Status {
    // SAFETY: The compiled caller keeps both values live and reserves the store first.
    unsafe {
        if start::inspect(context, Some(site), |table| {
            queue::push(table, store, front != 0, value)
        })
        .is_some()
        {
            abi::RETURNED
        } else {
            abi::UNWINDING
        }
    }
}

/// # Safety
/// `store` is uniquely owned and nonempty. `some` is a fresh block with the
/// option result layout, and `payload` is its element field.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_queue_pop))]
pub unsafe extern "C" fn wizzy_queue_pop(
    context: *mut Context,
    store: *mut Store,
    front: u8,
    some: *mut Header,
    payload: *mut u8,
    site: SiteId,
) -> Status {
    // SAFETY: The output block is disjoint from the store. Clearing its payload
    // makes it drainable if a heap comparison refuses before transferring an element.
    unsafe {
        let result = start::inspect(context, Some(site), |table| {
            let (_, size, _) = table.payload((*some).layout, 0);
            ptr::write_bytes(some.add(1).cast::<u8>(), 0, size - size_of::<Header>());
            queue::pop(table, store, front != 0, payload)
        });
        if result.is_some() {
            abi::RETURNED
        } else {
            (*some).count.set(0);
            start::wizzy_free(context, some);
            abi::UNWINDING
        }
    }
}

/// # Safety
/// `store` is live and nonempty. Its entries remain stable until the caller
/// has copied and retained the returned element.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_queue_peek))]
pub unsafe extern "C" fn wizzy_queue_peek(
    context: *mut Context,
    store: *const Store,
    front: u8,
) -> *const u8 {
    // SAFETY: A verified queue has an initialized element at the selected position.
    unsafe {
        start::inspect(context, None, |table| {
            let layout = (*store).header.layout;
            let (kind, stride, _) = table.payload(layout, 0);
            let index = match kind {
                Kind::Heap => 0,
                Kind::Deque if front != 0 => (*store).front,
                Kind::Deque => ((*store).front + (*store).len - 1) % (*store).capacity,
                _ => unreachable!("only Deque and Heap support queue peeks"),
            };
            let address =
                stores::entry(store, stride, index).add(table.slots(layout, 0)[0].offset as usize);
            Ok(address)
        })
        .expect("queue peek does not refuse")
    }
}
