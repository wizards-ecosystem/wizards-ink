use crate::runtime::host::{HostSignal, signals};

use super::{Cause, Failure, Request, Scheduler, TaskKey, Termination};

impl Scheduler<'_, '_> {
    pub(super) fn next_ready(&mut self) -> usize {
        if self.discarding {
            return self.ready.pop().expect("a discarded stack is ready");
        }
        loop {
            self.signal();
            if !self.host_ops.is_empty() {
                let idle = self.ready.is_empty();
                let completions = self.driver.complete(idle);
                if !completions.is_empty() {
                    self.host_stuck = false;
                } else if idle && !self.signal() {
                    self.host_stuck = true;
                }
                for completion in completions {
                    let Some(key) = self.host_ops.remove(&completion.op) else {
                        completion.discard(self.driver);
                        continue;
                    };
                    let task = self
                        .tasks
                        .get_task_mut(key)
                        .expect("a pending operation has a live owner");
                    debug_assert!(matches!(task.request,Request::Wait(op) if op==completion.op));
                    task.completion = Some(completion);
                    self.ready.enqueue(key.slot as usize);
                }
            }
            if let Some(slot) = self.ready.next(self.driver) {
                return slot;
            }
            if !self.host_waits_can_complete() {
                self.stall();
            }
        }
    }

    /// A host operation is outstanding that may still complete.
    pub(super) fn host_waits_can_complete(&self) -> bool {
        !self.host_ops.is_empty() && !self.host_stuck
    }

    fn signal(&mut self) -> bool {
        let Some(signal) = self.driver.signal() else {
            return false;
        };
        for task in self.tasks.iter_mut().flatten() {
            task.stalled = false;
        }
        if signal == HostSignal::Interrupt && self.exit.is_none() {
            let code = signals::INTERRUPT_EXIT;
            self.driver.request_exit(code);
            self.terminate(Termination::new(
                Failure::new(Cause::Termination(code)),
                None,
            ));
        } else {
            self.cancel(TaskKey::ROOT);
        }
        true
    }

    pub(super) fn terminate(&mut self, exit: Termination) {
        self.exit = Some(exit);
        let live = self
            .tasks
            .iter()
            .flatten()
            .map(|task| task.key)
            .collect::<Vec<_>>();
        for key in live {
            self.cancel(key);
        }
    }
}
