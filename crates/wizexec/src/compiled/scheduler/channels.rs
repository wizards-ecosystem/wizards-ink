use crate::execution::{GuestMemory, TaskKey};

use super::super::channel::Operation;
use super::{Cause, Failure, Parking, Progress, Reply, Request, Runnable, Scheduler, Scheduling};

impl Runnable {
    pub(super) fn unlink(&self) {
        if self.committed.is_some() {
            return;
        }
        // SAFETY: Each waiting task keeps a live count until it resumes.
        unsafe {
            match self.request {
                Request::Channel(Operation::Send(mut channel, _)) => {
                    channel.as_mut().senders.retain(|key| *key != self.key);
                }
                Request::Channel(Operation::Receive(mut channel)) => {
                    channel.as_mut().receivers.retain(|key| *key != self.key);
                }
                _ => {}
            }
        }
    }
}

impl Scheduler<'_, '_> {
    pub(super) fn channel(&mut self, key: TaskKey, op: Operation) -> Progress {
        Scheduling {
            tasks: &mut self.tasks,
            ready: &mut self.ready,
            host_ops: &mut self.host_ops,
            exit: &mut self.exit,
        }
        .channel(self.memory.borrow().memory(), key, op, Parking::Allowed)
    }
}

impl Scheduling<'_> {
    fn complete(&mut self, key: TaskKey, reply: Reply) {
        let task = self.tasks.get_task_mut(key).expect("a parked task is live");
        debug_assert!(task.committed.is_none());
        task.committed = Some(reply);
        self.ready.enqueue(key.slot as usize);
    }

    pub(super) fn channel(
        &mut self,
        memory: &GuestMemory,
        key: TaskKey,
        op: Operation,
        parking: Parking,
    ) -> Progress {
        let refused = |reason| Progress::Resume(Reply::Failed(Failure::new(Cause::Memory(reason))));
        let closed = || {
            Reply::Failed(Failure::new(Cause::Panic(
                "sent on a closed channel".to_owned(),
            )))
        };
        // SAFETY: All operations run here on one thread. No task can resume while
        // the scheduler borrows its channel. Cancellation unlinks a wait first.
        let reply = unsafe {
            match op {
                Operation::Send(mut channel, packet) => {
                    let channel = channel.as_mut();
                    if channel.closed {
                        return Progress::Resume(closed());
                    }
                    if let Some(receiver) = channel.receivers.pop_front() {
                        self.complete(receiver, Reply::Received(Some(packet), None));
                    } else if channel.queue.len() < channel.capacity {
                        if let Err(reason) = channel.reserve_message(memory, key) {
                            return refused(reason);
                        }
                        channel.queue.push_back(packet);
                    } else {
                        if let Err(failure) = parking.check() {
                            return Progress::Resume(Reply::Failed(failure));
                        }
                        if let Err(reason) = channel.reserve_sender(memory, key) {
                            return refused(reason);
                        }
                        channel.senders.push_back(key);
                        return Progress::Park;
                    }
                    Reply::Sent(None)
                }
                Operation::Receive(mut channel) => {
                    let id = channel;
                    let queue = channel.as_mut();
                    let mut received = queue.queue.pop_front();
                    if let Some(sender) = queue.senders.pop_front() {
                        let waiting = self
                            .tasks
                            .get_task(sender)
                            .expect("a parked sender is live");
                        let Request::Channel(Operation::Send(target, packet)) = waiting.request
                        else {
                            unreachable!("sender wait")
                        };
                        debug_assert_eq!(target, id);
                        if received.is_some() {
                            queue.queue.push_back(packet);
                        } else {
                            received = Some(packet);
                        }
                        self.complete(sender, Reply::Sent(None));
                    }
                    if received.is_none() && !queue.closed {
                        if let Err(failure) = parking.check() {
                            return Progress::Resume(Reply::Failed(failure));
                        }
                        if let Err(reason) = queue.reserve_receiver(memory, key) {
                            return refused(reason);
                        }
                        queue.receivers.push_back(key);
                        return Progress::Park;
                    }
                    Reply::Received(received, None)
                }
                Operation::Close(mut channel) => {
                    let channel = channel.as_mut();
                    channel.closed = true;
                    while let Some(receiver) = channel.receivers.pop_front() {
                        self.complete(receiver, Reply::Received(channel.queue.pop_front(), None));
                    }
                    for sender in channel.senders.drain(..) {
                        self.complete(sender, closed());
                    }
                    Reply::Ready
                }
            }
        };
        Progress::Resume(reply)
    }
}
