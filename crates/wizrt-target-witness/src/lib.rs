#![no_std]
#![forbid(unsafe_code)]
#![warn(clippy::unwrap_used)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

use wizrt::{Completion, FailureKind, Fault, Handle, RingOp, Ticket};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BufferError {
    AllocationFailed,
}

#[derive(Default, Debug)]
struct Channel {
    inbox: VecDeque<u8>,
    outbox: Vec<u8>,
    peer_closed: bool,
}

#[derive(Debug)]
pub struct BufferPlatform {
    stdout: String,
    stderr: String,
    channels: BTreeMap<u32, Channel>,
    next_handle: u32,
    pending: VecDeque<(Ticket, RingOp)>,
    done: VecDeque<Completion>,
    next_ticket: u64,
    clock: u64,
    spawned: Vec<Handle>,
}

impl Default for BufferPlatform {
    fn default() -> Self {
        Self {
            stdout: String::new(),
            stderr: String::new(),
            channels: BTreeMap::from([(Self::BOOTSTRAP.0, Channel::default())]),
            next_handle: Self::BOOTSTRAP.0 + 1,
            pending: VecDeque::new(),
            done: VecDeque::new(),
            next_ticket: 0,
            clock: 0,
            spawned: Vec::new(),
        }
    }
}

impl BufferPlatform {
    const BOOTSTRAP: Handle = Handle(0);

    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    pub fn advance(&mut self, nanoseconds: u64) {
        self.clock = self.clock.saturating_add(nanoseconds);
    }

    pub fn feed(&mut self, handle: Handle, bytes: &[u8]) -> Result<(), Fault> {
        self.channel(handle)?.inbox.extend(bytes);
        Ok(())
    }

    pub fn hang_up(&mut self, handle: Handle) -> Result<(), Fault> {
        self.channel(handle)?.peer_closed = true;
        Ok(())
    }

    pub fn sent(&self, handle: Handle) -> Result<&[u8], Fault> {
        let channel = self
            .channels
            .get(&handle.0)
            .ok_or(Fault::UnknownHandle(handle))?;
        Ok(&channel.outbox)
    }

    pub fn spawned(&self) -> &[Handle] {
        &self.spawned
    }

    fn channel(&mut self, handle: Handle) -> Result<&mut Channel, Fault> {
        self.channels
            .get_mut(&handle.0)
            .ok_or(Fault::UnknownHandle(handle))
    }

    fn ready(&self, op: &RingOp) -> bool {
        match op {
            RingOp::Read { handle, .. } => self
                .channels
                .get(&handle.0)
                .is_some_and(|channel| channel.peer_closed || !channel.inbox.is_empty()),
            RingOp::Write { .. } => true,
        }
    }

    fn perform(&mut self, ticket: Ticket, op: RingOp) -> Result<Completion, Fault> {
        match op {
            RingOp::Read { handle, max } => {
                let channel = self.channel(handle)?;
                if channel.inbox.is_empty() {
                    return Ok(Completion::Failed {
                        ticket,
                        kind: FailureKind::PeerClosed,
                    });
                }
                let take = max.min(channel.inbox.len());
                Ok(Completion::Read {
                    ticket,
                    data: channel.inbox.drain(..take).collect(),
                })
            }
            RingOp::Write { handle, data } => {
                let len = data.len();
                let channel = self.channel(handle)?;
                if channel.peer_closed {
                    return Ok(Completion::Failed {
                        ticket,
                        kind: FailureKind::PeerClosed,
                    });
                }
                channel.outbox.extend(data);
                Ok(Completion::Written { ticket, len })
            }
        }
    }

    fn append(output: &mut String, text: &str) -> Result<(), BufferError> {
        output
            .try_reserve(text.len())
            .map_err(|_| BufferError::AllocationFailed)?;
        output.push_str(text);
        Ok(())
    }
}

impl wizrt::TargetDriver for BufferPlatform {
    type Error = BufferError;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        Self::append(&mut self.stdout, text)
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        Self::append(&mut self.stderr, text)
    }
    fn close(&mut self, handle: Handle) -> Result<(), Fault> {
        let target = |op: &RingOp| match op {
            RingOp::Read { handle: found, .. } | RingOp::Write { handle: found, .. } => {
                *found == handle
            }
        };
        if self.pending.iter().any(|(_, op)| target(op)) {
            return Err(Fault::Busy(handle));
        }
        self.channels
            .remove(&handle.0)
            .map(drop)
            .ok_or(Fault::UnknownHandle(handle))
    }

    fn submit(&mut self, op: RingOp) -> Result<Ticket, Fault> {
        let (RingOp::Read { handle, .. } | RingOp::Write { handle, .. }) = &op;
        self.channel(*handle)?;
        let ticket = Ticket(self.next_ticket);
        self.next_ticket += 1;
        self.pending.push_back((ticket, op));
        Ok(ticket)
    }

    fn complete(&mut self) -> Result<Option<Completion>, Fault> {
        if let Some(completion) = self.done.pop_front() {
            return Ok(Some(completion));
        }
        let Some(index) = self.pending.iter().position(|(_, op)| self.ready(op)) else {
            return Ok(None);
        };
        self.pending
            .remove(index)
            .map(|(ticket, op)| self.perform(ticket, op))
            .transpose()
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<(), Fault> {
        let index = self
            .pending
            .iter()
            .position(|(found, _)| *found == ticket)
            .ok_or(Fault::UnknownTicket(ticket))?;
        self.pending.remove(index);
        self.done.push_back(Completion::Cancelled { ticket });
        Ok(())
    }

    fn monotonic(&mut self) -> Result<u64, Fault> {
        Ok(self.clock)
    }

    fn spawn(&mut self, image: &[u8]) -> Result<Handle, Fault> {
        wizrt::decode(image).map_err(|_| Fault::BadImage)?;
        let handle = Handle(self.next_handle);
        self.next_handle += 1;
        self.channels.insert(handle.0, Channel::default());
        self.spawned.push(handle);
        Ok(handle)
    }

    fn bootstrap(&mut self) -> Result<Handle, Fault> {
        if !self.channels.contains_key(&Self::BOOTSTRAP.0) {
            return Err(Fault::UnknownHandle(Self::BOOTSTRAP));
        }
        Ok(Self::BOOTSTRAP)
    }
}
