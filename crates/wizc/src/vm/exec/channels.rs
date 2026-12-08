use std::cell::RefCell;
use std::collections::VecDeque;

use crate::check::types::ModuleId;
use crate::check::world::Builtin;
use crate::execution::{CallOwnership, FailureCause};
use crate::interp::Panic;
use crate::interp::value::{ChanSender, ChanState, Heap, TaskResult, Value};
use crate::runtime::observations::CrossingSite;
use crate::span::Span;

use super::tasks::{TaskResume, WaitReason, WaitToken};
use super::{DeliveryTarget, Site, Trap, Vm};
use crate::interp::builtins::scheduling;

const DEADLOCK: &str = "every task is blocked: the program cannot make progress";
const TASK_SCOPE_EXITED: &str = "joined a task after the scope that started it exited";

impl Vm<'_> {
    /// `Some` when the builtin is a scheduling primitive; `Ok(None)` inside means the task parked
    /// and the instruction will run again.
    pub(super) fn concurrency(
        &mut self,
        kind: Builtin,
        args: &[Value],
        site: Site,
    ) -> Option<Trap<Option<Value>>> {
        if !scheduling(kind) {
            return None;
        }
        if let Some(panic) = self.pending_failure(site) {
            return Some(Err(panic));
        }
        match kind {
            Builtin::TaskJoin => Some(self.join_task(&args[0], site)),
            Builtin::ChanNew => Some(self.new_chan(&args[0], site)),
            Builtin::ChanSend => Some(self.chan_send(&args[0], args[1].clone(), site)),
            Builtin::ChanReceive => Some(self.chan_receive(&args[0], site)),
            Builtin::ChanClose => {
                self.chan_close(&args[0]);
                Some(Ok(Some(Value::unit())))
            }
            _ => None,
        }
    }

    /// A failed scheduling operation hands back its arguments, unless a completed send already gave
    /// its value away, and a value delivered to it that it never took.
    pub(super) fn fail_handoff(
        &mut self,
        target: DeliveryTarget,
        mut owned: Vec<Value>,
        panic: Box<Panic>,
    ) -> Trap<Option<Value>> {
        let resume = self.task_mut(self.current).resume.take();
        match resume {
            Some(TaskResume::ChannelSent(_)) => owned.clear(),
            Some(TaskResume::ChannelReceived(_, Some(value))) => owned.push(value),
            Some(TaskResume::Host(completion)) => self.release_reply(&completion),
            Some(TaskResume::ChannelReceived(_, None)) | None => {}
        }
        self.task_mut(self.current).pending_op = None;
        self.finish_delivery(target, owned, None, Some(panic), CallOwnership::Synthetic)
    }

    pub(super) fn raise_boxed(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic::new(
            self.capability_state.redact(message),
            FailureCause::Panic,
            module,
            span,
            self.stack.as_ref().clone(),
        ))
    }

    pub(super) fn deadlock(&self, site: Site) -> Box<Panic> {
        let mut panic = self.raise_boxed(site.module, site.span, DEADLOCK.to_string());
        panic.cause = FailureCause::Deadlock;
        panic
    }

    pub(super) fn cancellation(&self, site: Site) -> Box<Panic> {
        if let (0, Some(code)) = (self.current, self.interrupted) {
            let mut panic = self.raise_boxed(site.module, site.span, "interrupted".to_string());
            panic.cause = FailureCause::Termination(code);
            return panic;
        }
        let mut panic = self.raise_boxed(site.module, site.span, "task cancelled".to_string());
        panic.cause = FailureCause::Cancellation;
        panic
    }

    fn join_task(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let Value::Task(handle) = handle else {
            unreachable!("join takes a task")
        };
        // A linear result moves out to its one joiner; the handle is gone.
        let linear = self
            .frames
            .last()
            .is_some_and(|frame| self.result_linear(frame.body, frame.pc.wrapping_sub(1)));
        if linear && matches!(&*handle.borrow(), TaskResult::Done(_)) {
            let TaskResult::Done(value) =
                std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Cancelled)
            else {
                unreachable!("a finished result")
            };
            return Ok(Some(value));
        }
        let running = match &*handle.borrow() {
            TaskResult::Done(value) => return Ok(Some(value.clone())),
            TaskResult::Cancelled => {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    "joined a task that its scope cancelled".to_string(),
                ));
            }
            TaskResult::Exited => {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    TASK_SCOPE_EXITED.to_string(),
                ));
            }
            TaskResult::Running(key) => *key,
        };
        let current = self.current_key();
        let target = self
            .task_by_key_mut(running)
            .expect("a running task handle names its live generation");
        if !target.joiners.contains(&current) {
            target.joiners.push_back(current);
        }
        self.retry();
        if let Err(panic) = self.park(Some(WaitReason::Join(running)), site) {
            self.task_by_key_mut(running)
                .expect("a deadlocked join target stays live")
                .joiners
                .retain(|joiner| *joiner != current);
            return Err(panic);
        }
        Ok(None)
    }

    fn new_chan(&mut self, capacity: &Value, site: Site) -> Trap<Option<Value>> {
        let Value::Int(capacity) = capacity else {
            unreachable!("a capacity is an Int")
        };
        if *capacity < 0 {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                format!("channel capacity {capacity} is negative"),
            ));
        }
        let id = self.next_channel;
        self.next_channel = id.checked_add(1).expect("channel identities are exhausted");
        crate::interp::value::channel_opened();
        Ok(Some(Value::Chan(Heap::new(RefCell::new(ChanState {
            id,
            capacity: *capacity as usize,
            queue: VecDeque::new(),
            closed: false,
            senders: VecDeque::new(),
            receivers: VecDeque::new(),
        })))))
    }

    fn chan_send(&mut self, handle: &Value, value: Value, site: Site) -> Trap<Option<Value>> {
        // The sender's register, its argument list and `value` hold it.
        const SENDING: usize = 3;
        let chan = chan_of(handle);
        let id = chan.borrow().id;
        if let Some(reply) = self.take_resume(WaitToken::ChannelSend(id)) {
            let TaskResume::ChannelSent(reply_id) = reply else {
                unreachable!("a channel-send wake has a send reply")
            };
            debug_assert_eq!(reply_id, id);
            return Ok(Some(Value::unit()));
        }
        if chan.borrow().closed {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "sent on a closed channel".to_string(),
            ));
        }
        let receiver = {
            let mut state = chan.borrow_mut();
            loop {
                let Some(receiver) = state.receivers.pop_front() else {
                    break None;
                };
                if self.is_waiting(receiver, WaitToken::ChannelReceive(id)) {
                    break Some(receiver);
                }
            }
        };
        if let Some(receiver) = receiver {
            self.observe_crossing(CrossingSite::Send, &value, SENDING);
            assert!(
                self.wake_with(
                    receiver,
                    WaitToken::ChannelReceive(id),
                    Some(TaskResume::ChannelReceived(id, Some(value))),
                ),
                "a queued receiver is parked on this channel"
            );
            return Ok(Some(Value::unit()));
        }
        let room = {
            let state = chan.borrow();
            state.queue.len() < state.capacity
        };
        if room {
            self.observe_crossing(CrossingSite::Send, &value, SENDING);
            let mut state = chan.borrow_mut();
            state.queue.push_back(value);
            return Ok(Some(Value::unit()));
        }

        let current = self.current_key();
        chan.borrow_mut().senders.push_back(ChanSender {
            task: current,
            value,
        });
        self.retry();
        let reason = WaitReason::ChannelSend {
            id,
            channel: chan.clone(),
        };
        if let Err(panic) = self.park(Some(reason), site) {
            chan.borrow_mut()
                .senders
                .retain(|sender| sender.task != current);
            return Err(panic);
        }
        Ok(None)
    }

    fn chan_receive(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        let id = chan.borrow().id;
        if let Some(reply) = self.take_resume(WaitToken::ChannelReceive(id)) {
            let TaskResume::ChannelReceived(reply_id, value) = reply else {
                unreachable!("a channel-receive wake has a receive reply")
            };
            debug_assert_eq!(reply_id, id);
            return Ok(Some(
                value.map_or_else(|| self.none(), |value| self.some(value)),
            ));
        }

        let taken = chan.borrow_mut().queue.pop_front();
        if let Some(value) = taken {
            if let Some(sender) = self.next_parked_sender(&chan, id) {
                // The parked sender's register and its entry hold it.
                self.observe_crossing(CrossingSite::Send, &sender.value, 2);
                chan.borrow_mut().queue.push_back(sender.value);
                assert!(
                    self.wake_with(
                        sender.task,
                        WaitToken::ChannelSend(id),
                        Some(TaskResume::ChannelSent(id)),
                    ),
                    "a queued sender is parked on this channel"
                );
            }
            return Ok(Some(self.some(value)));
        }

        if let Some(sender) = self.next_parked_sender(&chan, id) {
            // At a rendezvous the receiver takes the waiting sender's value and the send completes.
            self.observe_crossing(CrossingSite::Send, &sender.value, 2);
            assert!(
                self.wake_with(
                    sender.task,
                    WaitToken::ChannelSend(id),
                    Some(TaskResume::ChannelSent(id)),
                ),
                "a queued sender is parked on this channel"
            );
            return Ok(Some(self.some(sender.value)));
        }
        if chan.borrow().closed {
            return Ok(Some(self.none()));
        }
        let current = self.current_key();
        chan.borrow_mut().receivers.push_back(current);
        self.retry();
        let reason = WaitReason::ChannelReceive {
            id,
            channel: chan.clone(),
        };
        if let Err(panic) = self.park(Some(reason), site) {
            chan.borrow_mut()
                .receivers
                .retain(|receiver| *receiver != current);
            return Err(panic);
        }
        Ok(None)
    }

    fn chan_close(&mut self, handle: &Value) {
        let chan = chan_of(handle);
        let id = chan.borrow().id;
        let (receivers, senders) = {
            let mut state = chan.borrow_mut();
            state.closed = true;
            let mut receivers = Vec::new();
            while let Some(receiver) = state.receivers.pop_front() {
                if self.is_waiting(receiver, WaitToken::ChannelReceive(id)) {
                    receivers.push((receiver, state.queue.pop_front()));
                }
            }
            let senders: Vec<_> = state
                .senders
                .drain(..)
                .filter_map(|sender| {
                    self.is_waiting(sender.task, WaitToken::ChannelSend(id))
                        .then_some(sender.task)
                })
                .collect();
            (receivers, senders)
        };
        for (receiver, value) in receivers {
            assert!(
                self.wake_with(
                    receiver,
                    WaitToken::ChannelReceive(id),
                    Some(TaskResume::ChannelReceived(id, value)),
                ),
                "a queued receiver is parked on this channel"
            );
        }
        for sender in senders {
            self.wake(sender, WaitToken::ChannelSend(id));
        }
    }

    fn none(&self) -> Value {
        Value::new_enum(self.program.world.option, 1, [])
    }

    fn some(&self, value: Value) -> Value {
        Value::new_enum(self.program.world.option, 0, vec![value])
    }

    fn next_parked_sender(&self, chan: &RefCell<ChanState>, id: u64) -> Option<ChanSender> {
        let mut state = chan.borrow_mut();
        while let Some(sender) = state.senders.pop_front() {
            if self.is_waiting(sender.task, WaitToken::ChannelSend(id)) {
                return Some(sender);
            }
        }
        None
    }
}

fn chan_of(handle: &Value) -> Heap<RefCell<ChanState>> {
    match handle {
        Value::Chan(state) => state.clone(),
        other => unreachable!("a channel op takes a channel, found {other:?}"),
    }
}
