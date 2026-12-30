use std::collections::VecDeque;
use std::ptr::{self, NonNull};

use crate::execution::{GuestMemory, MemoryCharge, TaskKey};

use super::abi::{self, Context, Header, LayoutId, SiteId, Status};
use super::alloc::Refused;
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
    storage: Option<MemoryCharge>,
}

fn reserve_slot<T: Copy>(
    queue: &mut VecDeque<T>,
    storage: &mut Option<MemoryCharge>,
    memory: &GuestMemory,
    task: TaskKey,
) -> Result<(), Refused> {
    if queue.len() < queue.capacity() {
        return Ok(());
    }
    let capacity = queue.capacity();
    let target = capacity.checked_mul(2).ok_or(Refused::Exhausted)?.max(4);
    let bytes = (target - capacity)
        .checked_mul(size_of::<T>())
        .ok_or(Refused::Exhausted)?;
    let mut charge = memory
        .reserve(task, bytes)
        .map_err(|limit| Refused::Limit(Box::new(limit)))?;
    let mut replacement = VecDeque::new();
    replacement
        .try_reserve_exact(target)
        .map_err(|_| Refused::Exhausted)?;
    let actual = (replacement.capacity() - capacity)
        .checked_mul(size_of::<T>())
        .ok_or(Refused::Exhausted)?;
    if actual > bytes {
        charge.extend(
            memory
                .reserve(task, actual - bytes)
                .map_err(|limit| Refused::Limit(Box::new(limit)))?,
        );
    }
    replacement.extend(queue.iter().copied());
    *queue = replacement;
    if let Some(storage) = storage {
        storage.extend(charge);
    } else {
        *storage = Some(charge);
    }
    Ok(())
}

impl Channel {
    pub(super) fn reserve_message(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), Refused> {
        reserve_slot(&mut self.queue, &mut self.storage, memory, task)
    }

    pub(super) fn reserve_sender(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), Refused> {
        reserve_slot(&mut self.senders, &mut self.storage, memory, task)
    }

    pub(super) fn reserve_receiver(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), Refused> {
        reserve_slot(&mut self.receivers, &mut self.storage, memory, task)
    }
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
            ptr::addr_of_mut!((*channel).storage).write(None);
        }
        channel
    }
}

/// # Safety
/// The caller owns the typed Some packet until the send transfers it. The writable transfer
/// flag independently records whether the packet moved, including when the request unwinds.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_channel_send_with_transfer))]
pub unsafe extern "C" fn wizzy_channel_send_with_transfer(
    context: *mut Context,
    channel: NonNull<Channel>,
    packet: Packet,
    transferred: *mut u8,
) -> Status {
    // SAFETY: The suspended sender retains the channel and payload until acceptance and
    // the transfer flag lives in the suspended frame.
    unsafe {
        match scheduler::switch(context, Request::Channel(Operation::Send(channel, packet))) {
            Reply::Sent(interruption) => {
                transferred.write(1);
                interruption.map_or(abi::RETURNED, |error| start::deliver(context, error))
            }
            Reply::Failed(error) => {
                transferred.write(0);
                start::deliver(context, error)
            }
            _ => unreachable!("invalid send reply"),
        }
    }
}

/// # Safety
/// The caller keeps the channel live and supplies a writable result pointer for a packet of the
/// given layout. A sender may have seen the element at another type.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_channel_receive))]
pub unsafe extern "C" fn wizzy_channel_receive(
    context: *mut Context,
    channel: NonNull<Channel>,
    layout: LayoutId,
    out: *mut *mut Header,
) -> Status {
    // SAFETY: The scheduler transfers one packet or marks the closed channel with null.
    unsafe {
        match scheduler::switch(context, Request::Channel(Operation::Receive(channel))) {
            Reply::Received(message, interruption) => {
                let packet = message.map_or(ptr::null_mut(), NonNull::as_ptr);
                if let Some(error) = interruption {
                    let status = start::deliver(context, error);
                    let released = start::wizzy_cleanup(context, packet);
                    start::merge(context, status, released)
                } else if let Some(sent) = message
                    .map(|packet| packet.as_ref().layout)
                    .filter(|&sent| sent != layout)
                {
                    let packet = ptr::from_ref(&packet).cast();
                    start::transfer(context, sent, packet, layout, out.cast())
                } else {
                    out.write(packet);
                    abi::RETURNED
                }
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn native_channel_retains_backing_charges_until_drop() {
        let memory = GuestMemory::new(1024);
        let object = memory.reserve(TaskKey::ROOT, size_of::<Channel>()).unwrap();
        let mut payload = Header {
            count: Cell::new(1),
            layout: LayoutId(0),
            tag: 0,
        };
        let packet = NonNull::from(&mut payload);
        let mut channel = Channel {
            header: Header {
                count: Cell::new(1),
                layout: LayoutId(0),
                tag: 0,
            },
            capacity: 8,
            closed: false,
            queue: VecDeque::new(),
            senders: VecDeque::new(),
            receivers: VecDeque::new(),
            storage: None,
        };

        channel.reserve_message(&memory, TaskKey::ROOT).unwrap();
        channel.queue.push_back(packet);
        assert_eq!(channel.queue.pop_front(), Some(packet));
        channel.reserve_sender(&memory, TaskKey::ROOT).unwrap();
        channel.senders.push_back(TaskKey::ROOT);
        assert_eq!(channel.senders.pop_front(), Some(TaskKey::ROOT));
        channel.reserve_receiver(&memory, TaskKey::ROOT).unwrap();
        channel.receivers.push_back(TaskKey::ROOT);
        assert_eq!(channel.receivers.pop_front(), Some(TaskKey::ROOT));

        let retained = size_of::<Channel>()
            + channel.queue.capacity() * size_of::<Packet>()
            + (channel.senders.capacity() + channel.receivers.capacity()) * size_of::<TaskKey>();
        assert_eq!(memory.live(), retained as u64);

        let remainder = memory
            .reserve(TaskKey::ROOT, memory.limit() as usize - retained)
            .unwrap();
        for _ in 0..channel.queue.capacity() {
            channel.queue.push_back(packet);
        }
        let capacity = channel.queue.capacity();
        let refusal = channel.reserve_message(&memory, TaskKey::ROOT).unwrap_err();
        let Refused::Limit(limit) = refusal else {
            panic!("queue growth must refuse at the guest limit");
        };
        assert_eq!(limit.limit, memory.limit());
        assert_eq!(limit.task, TaskKey::ROOT);
        assert!(limit.attempted > limit.limit);
        assert_eq!(channel.queue.capacity(), capacity);
        assert_eq!(channel.queue.len(), capacity);
        assert!(channel.queue.iter().all(|queued| *queued == packet));
        assert_eq!(memory.live(), memory.limit());

        drop(remainder);
        drop(channel);
        assert_eq!(memory.live(), size_of::<Channel>() as u64);
        drop(object);
        assert_eq!(memory.live(), 0);
    }
}
