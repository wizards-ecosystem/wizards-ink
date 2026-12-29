use std::cell::RefCell;

use wizexec::execution::{CallOwnership, FailureCause};
use wizexec::interp::Panic;
use wizexec::interp::heap::PayloadSlot;
use wizexec::interp::value::{ChanSender, ChanState, Heap, TaskResult, Value};
use wizexec::runtime::observations::CrossingSite;
use wizexec::scheduler::channels::{self, Receive, SendTo};
use wizir::builtin::Builtin;
use wizir::ids::ModuleId;
use wizir::span::Span;

use super::tasks::{TaskResume, WaitReason, WaitToken};
use super::{DeliveryTarget, Site, Trap, Vm};
use wizexec::interp::builtins::scheduling;

const DEADLOCK: &str = "every task is blocked: the program cannot make progress";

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
        if kind == Builtin::ChanNew {
            return Some(self.new_chan(&args[0], site));
        }
        match self.passes_checkpoint(site) {
            Ok(true) => {}
            Ok(false) => return Some(Ok(None)),
            Err(panic) => return Some(Err(panic)),
        }
        match kind {
            Builtin::TaskJoin => Some(self.join_task(&args[0], site)),
            Builtin::TaskCancel => {
                self.cancel_handle(&args[0], site);
                Some(Ok(Some(Value::unit())))
            }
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
            Some(TaskResume::Host(completion)) => completion.discard(&mut self.driver),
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
        let mut panic = self.raise_boxed(site.module, site.span, "task cancelled".to_string());
        panic.cause = FailureCause::Cancellation;
        panic
    }

    fn join_task(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let Value::Task(handle) = handle else {
            unreachable!("join takes a task")
        };
        let running = match &*handle.borrow() {
            TaskResult::Running(key) => Some(*key),
            result => {
                if let Some(refusal) = result.join_refusal() {
                    return Err(self.raise_boxed(site.module, site.span, refusal.to_string()));
                }
                None
            }
        };
        let Some(running) = running else {
            // The result moves out to its one joiner, whose handle was moved into this call.
            let TaskResult::Done(value) =
                std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Taken)
            else {
                unreachable!("a finished result")
            };
            return Ok(Some(value));
        };
        let current = self.current_key();
        let scope = self.task_by_key(running).and_then(|task| task.scope);
        if scope.is_none_or(|id| self.scope(id).owner != current) {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                wizexec::scheduler::FOREIGN_JOIN.to_string(),
            ));
        }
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
        let task = self.current_key();
        channels::open(
            &mut self.next_channel,
            *capacity as usize,
            &self.memory,
            task,
        )
        .map(Some)
        .map_err(|limit| self.allocation_failure(limit, site))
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
        let target = channels::send_to(&mut chan.borrow_mut(), |receiver| {
            self.is_waiting(receiver, WaitToken::ChannelReceive(id))
        });
        match target {
            SendTo::Closed => {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    "sent on a closed channel".to_string(),
                ));
            }
            SendTo::Receiver(receiver) => {
                self.observe_crossing(CrossingSite::Send, &value, SENDING);
                assert!(
                    self.wake_with(
                        receiver,
                        WaitToken::ChannelReceive(id),
                        Some(TaskResume::ChannelReceived(id, Some(value)))
                    ),
                    "a queued receiver is parked on this channel"
                );
                return Ok(Some(Value::unit()));
            }
            SendTo::Buffer => {
                chan.borrow_mut()
                    .reserve_message(&self.memory, self.current_key())
                    .map_err(|limit| self.allocation_failure(limit, site))?;
                self.observe_crossing(CrossingSite::Send, &value, SENDING);
                chan.borrow_mut().queue.push_back(value);
                return Ok(Some(Value::unit()));
            }
            SendTo::Wait => {}
        }

        let current = self.current_key();
        chan.borrow_mut()
            .reserve_sender(&self.memory, current)
            .map_err(|limit| self.allocation_failure(limit, site))?;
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
        let current = self.current_key();
        let option = self.program.world.option;
        if let Some(reply) = self.take_resume(WaitToken::ChannelReceive(id)) {
            let TaskResume::ChannelReceived(reply_id, value) = reply else {
                unreachable!("a channel-receive wake has a receive reply")
            };
            debug_assert_eq!(reply_id, id);
            let Some(value) = value else {
                return Ok(Some(self.none()));
            };
            let slot = PayloadSlot::reserve(|bytes| self.memory.reserve(current, bytes).map(Some));
            return match slot {
                Ok(payload) => Ok(Some(payload.variant(option, 0, value))),
                Err(limit) => {
                    self.task_mut(self.current).resume =
                        Some(TaskResume::ChannelReceived(id, Some(value)));
                    Err(self.allocation_failure(limit, site))
                }
            };
        }

        let receive =
            channels::receive_from(&mut chan.borrow_mut(), &self.memory, current, |sender| {
                self.is_waiting(sender, WaitToken::ChannelSend(id))
            })
            .map_err(|limit| self.allocation_failure(limit, site))?;
        match receive {
            Receive::Closed => return Ok(Some(self.none())),
            Receive::Ready {
                payload,
                queued,
                sender,
            } => {
                let mut value = queued;
                if let Some(sender) = sender {
                    self.observe_crossing(CrossingSite::Send, &sender.value, 2);
                    if value.is_some() {
                        chan.borrow_mut().queue.push_back(sender.value);
                    } else {
                        value = Some(sender.value);
                    }
                    assert!(
                        self.wake_with(
                            sender.task,
                            WaitToken::ChannelSend(id),
                            Some(TaskResume::ChannelSent(id))
                        ),
                        "a queued sender is parked on this channel"
                    );
                }
                return Ok(Some(payload.variant(
                    option,
                    0,
                    value.expect("a ready channel has a value"),
                )));
            }
            Receive::Wait => {}
        }
        chan.borrow_mut()
            .reserve_receiver(&self.memory, current)
            .map_err(|limit| self.allocation_failure(limit, site))?;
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
        let channels::Closed { receivers, senders } = channels::close(
            &mut chan.borrow_mut(),
            |receiver| self.is_waiting(receiver, WaitToken::ChannelReceive(id)),
            |sender| self.is_waiting(sender, WaitToken::ChannelSend(id)),
        );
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
}

fn chan_of(handle: &Value) -> Heap<RefCell<ChanState>> {
    match handle {
        Value::Chan(state) => state.clone(),
        other => unreachable!("a channel op takes a channel, found {other:?}"),
    }
}
