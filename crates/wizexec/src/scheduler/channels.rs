use std::cell::RefCell;
use std::collections::VecDeque;

use crate::execution::{GuestMemory, MemoryCharge, MemoryLimit, TaskKey};
use crate::interp::heap::PayloadSlot;
use crate::interp::value::{ChanSender, ChanState, Heap, Value, channel_opened};

#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Open,
    Send,
    Receive,
    Close,
}

pub fn open(
    next: &mut u64,
    capacity: usize,
    memory: &GuestMemory,
    task: TaskKey,
) -> Result<Value, MemoryLimit> {
    let node = Heap::reserve(memory, task, 0)?;
    let id = *next;
    *next = id.checked_add(1).expect("channel identities are exhausted");
    channel_opened();
    Ok(Value::Chan(node.fill(RefCell::new(ChanState {
        id,
        capacity,
        queue: VecDeque::new(),
        storage: None,
        closed: false,
        senders: VecDeque::new(),
        receivers: VecDeque::new(),
    }))))
}

fn reserve_slot<T>(
    queue: &mut VecDeque<T>,
    storage: &mut Option<MemoryCharge>,
    memory: &GuestMemory,
    task: TaskKey,
) -> Result<(), MemoryLimit> {
    if queue.len() < queue.capacity() {
        return Ok(());
    }
    let additional = queue.len().max(1);
    let charge = memory.reserve(task, additional.saturating_mul(size_of::<T>()))?;
    queue.reserve_exact(additional);
    if let Some(storage) = storage {
        storage.extend(charge);
    } else {
        *storage = Some(charge);
    }
    Ok(())
}

impl ChanState {
    pub fn reserve_message(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), MemoryLimit> {
        reserve_slot(&mut self.queue, &mut self.storage, memory, task)
    }

    pub fn reserve_sender(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), MemoryLimit> {
        reserve_slot(&mut self.senders, &mut self.storage, memory, task)
    }

    pub fn reserve_receiver(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), MemoryLimit> {
        reserve_slot(&mut self.receivers, &mut self.storage, memory, task)
    }
}

#[derive(Debug)]
pub enum SendTo {
    Closed,
    Receiver(TaskKey),
    Buffer,
    Wait,
}

pub fn send_to(state: &mut ChanState, mut waiting: impl FnMut(TaskKey) -> bool) -> SendTo {
    if state.closed {
        return SendTo::Closed;
    }
    while let Some(receiver) = state.receivers.pop_front() {
        if waiting(receiver) {
            return SendTo::Receiver(receiver);
        }
    }
    if state.queue.len() < state.capacity {
        SendTo::Buffer
    } else {
        SendTo::Wait
    }
}

#[derive(Debug)]
pub enum Receive {
    Ready {
        payload: PayloadSlot,
        queued: Option<Value>,
        sender: Option<ChanSender>,
    },
    Closed,
    Wait,
}

pub fn receive_from(
    state: &mut ChanState,
    memory: &GuestMemory,
    task: TaskKey,
    mut waiting: impl FnMut(TaskKey) -> bool,
) -> Result<Receive, MemoryLimit> {
    while state
        .senders
        .front()
        .is_some_and(|sender| !waiting(sender.task))
    {
        state.senders.pop_front();
    }
    if state.queue.is_empty() && state.senders.is_empty() {
        return Ok(if state.closed {
            Receive::Closed
        } else {
            Receive::Wait
        });
    }
    let payload = PayloadSlot::reserve(|bytes| memory.reserve(task, bytes).map(Some))?;
    Ok(Receive::Ready {
        payload,
        queued: state.queue.pop_front(),
        sender: state.senders.pop_front(),
    })
}

#[derive(Debug)]
pub struct Closed {
    pub receivers: Vec<(TaskKey, Option<Value>)>,
    pub senders: Vec<TaskKey>,
}

pub fn close(
    state: &mut ChanState,
    mut receiving: impl FnMut(TaskKey) -> bool,
    mut sending: impl FnMut(TaskKey) -> bool,
) -> Closed {
    state.closed = true;
    let mut receivers = Vec::new();
    while let Some(receiver) = state.receivers.pop_front() {
        if receiving(receiver) {
            receivers.push((receiver, state.queue.pop_front()));
        }
    }
    let senders = state
        .senders
        .drain(..)
        .filter_map(|sender| sending(sender.task).then_some(sender.task))
        .collect();
    Closed { receivers, senders }
}
