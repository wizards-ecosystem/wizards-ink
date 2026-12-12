use std::cell::RefCell;
use std::collections::VecDeque;

use crate::execution::TaskKey;
use crate::interp::value::{ChanSender, ChanState, Heap, Value, channel_opened};

#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Open,
    Send,
    Receive,
    Close,
}

pub fn open(next: &mut u64, capacity: usize) -> Value {
    let id = *next;
    *next = id.checked_add(1).expect("channel identities are exhausted");
    channel_opened();
    Value::Chan(Heap::new(RefCell::new(ChanState {
        id,
        capacity,
        queue: VecDeque::new(),
        closed: false,
        senders: VecDeque::new(),
        receivers: VecDeque::new(),
    })))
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
pub struct Receive {
    pub queued: Option<Value>,
    pub sender: Option<ChanSender>,
    pub closed: bool,
}

pub fn receive_from(state: &mut ChanState, mut waiting: impl FnMut(TaskKey) -> bool) -> Receive {
    let queued = state.queue.pop_front();
    let mut sender = None;
    while let Some(pending) = state.senders.pop_front() {
        if waiting(pending.task) {
            sender = Some(pending);
            break;
        }
    }
    Receive {
        queued,
        sender,
        closed: state.closed,
    }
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
