use std::collections::VecDeque;
use std::ptr::{self, NonNull};

use crate::execution::TaskKey;

use super::abi::{self, Context, Header, LayoutId, SiteId, Status};
use super::scheduler::{self, Reply, Request};
use super::start;

pub(super) type Packet = NonNull<Header>;

#[repr(C)]
#[derive(Debug)]
pub struct Channel {
    header: Header,
    pub(super) capacity: usize,
    pub(super) closed: bool,
    pub(super) queue: VecDeque<Packet>,
    pub(super) senders: VecDeque<TaskKey>,
    pub(super) receivers: VecDeque<TaskKey>,
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Send(NonNull<Channel>, Packet),
    Receive(NonNull<Channel>),
    Close(NonNull<Channel>),
}

/// # Safety
/// The layout describes a channel on the active task.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_channel_open))]
pub unsafe extern "C" fn wizzy_channel_open(
    context: *mut Context,
    layout: LayoutId,
    capacity: i64,
) -> *mut Channel {
    // SAFETY: The allocator initializes the header; these writes initialize the remaining fields.
    unsafe {
        if capacity < 0 {
            start::panic_at(
                context,
                SiteId::CALLER,
                format!("channel capacity {capacity} is negative"),
            );
            return ptr::null_mut();
        }
        let channel =
            start::wizzy_alloc(context, layout, size_of::<Channel>() as u64).cast::<Channel>();
        if !channel.is_null() {
            ptr::addr_of_mut!((*channel).capacity).write(capacity as usize);
            ptr::addr_of_mut!((*channel).closed).write(false);
            ptr::addr_of_mut!((*channel).queue).write(VecDeque::new());
            ptr::addr_of_mut!((*channel).senders).write(VecDeque::new());
            ptr::addr_of_mut!((*channel).receivers).write(VecDeque::new());
        }
        channel
    }
}

/// # Safety
/// The caller owns the typed Some packet until a successful send transfers it.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_channel_send))]
pub unsafe extern "C" fn wizzy_channel_send(
    context: *mut Context,
    channel: NonNull<Channel>,
    packet: Packet,
) -> Status {
    // SAFETY: The suspended sender retains the channel and payload until acceptance.
    unsafe { super::tasks::perform(context, Request::Channel(Operation::Send(channel, packet))) }
}

/// # Safety
/// The caller keeps the channel live and supplies a writable result pointer.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_channel_receive))]
pub unsafe extern "C" fn wizzy_channel_receive(
    context: *mut Context,
    channel: NonNull<Channel>,
    out: *mut *mut Header,
) -> Status {
    // SAFETY: The scheduler transfers one packet or marks the closed channel with null.
    unsafe {
        match scheduler::switch(context, Request::Channel(Operation::Receive(channel))) {
            Reply::Received(message) => {
                out.write(message.map_or(ptr::null_mut(), NonNull::as_ptr));
                abi::RETURNED
            }
            Reply::Failed(error) => start::deliver(context, error),
            _ => unreachable!("invalid receive reply"),
        }
    }
}

/// # Safety
/// The caller retains the live channel during this request.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_channel_close))]
pub unsafe extern "C" fn wizzy_channel_close(
    context: *mut Context,
    channel: NonNull<Channel>,
) -> Status {
    // SAFETY: The active task lends the channel only for this scheduler request.
    unsafe { super::tasks::perform(context, Request::Channel(Operation::Close(channel))) }
}
