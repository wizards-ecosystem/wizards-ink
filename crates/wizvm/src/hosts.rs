use wizexec::interp::builtins::{Host, Outcome, Prepared, WaitKind};
use wizexec::interp::value::Value;
use wizexec::runtime::host::{Completion, Reply};
use wizexec::runtime::{NetRequest, RuntimeDriver};

use super::tasks::{TaskResume, WaitReason, WaitToken};
use super::{Site, Trap, Vm};

impl Vm<'_> {
    /// The completion delivered to the current task's parked host call, once it has arrived.
    pub(super) fn take_completion(&mut self) -> Option<Completion> {
        let op = self.task(self.current).pending_op?;
        let Some(TaskResume::Host(completion)) = self.take_resume(WaitToken::Host(op)) else {
            return None;
        };
        self.task_mut(self.current).pending_op = None;
        Some(completion)
    }

    /// The scope a host call waits out once a failed scope took its operation: the raise is due when that scope ends.
    pub(super) fn orphaned_wait_scope(&self) -> Option<usize> {
        self.task(self.current)
            .pending_op
            .and_then(|_| self.awaited_failure_scope())
    }

    /// Ends the current task's parked host call without its result.
    pub(super) fn drop_host_wait(&mut self) {
        let current = self.current;
        let Some(op) = self.task_mut(current).pending_op.take() else {
            return;
        };
        if let Some(TaskResume::Host(completion)) = self.take_resume(WaitToken::Host(op)) {
            self.release_reply(&completion);
        }
    }

    /// A reply no guest value will hold gives its handle back to the driver.
    pub(super) fn release_reply(&mut self, completion: &Completion) {
        if let Ok(Reply::Socket { handle, .. } | Reply::Listening { handle, .. }) =
            completion.result
        {
            let _ = self.driver.network(NetRequest::Close { handle });
        }
    }

    /// Submits the operation and parks; `Ok(None)` means this instruction runs again when it completes.
    pub(super) fn host_wait(
        &mut self,
        kind: WaitKind,
        args: &mut Vec<Value>,
        retain: &[bool],
        site: Site,
    ) -> Trap<Option<Outcome>> {
        let Site { module, span } = site;
        let current = self.current;
        let host: &mut dyn Host = self;
        let op = match host.begin_wait(kind, args, module, span)? {
            Prepared::Done(result) => {
                return Ok(Some(host.end_wait(
                    kind,
                    std::mem::take(args),
                    retain,
                    result,
                    module,
                    span,
                )));
            }
            Prepared::Submit(op) => op,
        };
        let id = host.driver().submit(op);
        let key = self.current_key();
        self.host_ops.insert(id, key);
        self.task_mut(current).pending_op = Some(id);
        self.retry();
        if let Err(panic) = self.park(Some(WaitReason::Host(id)), site) {
            self.host_ops.remove(&id);
            self.driver.abandon(id);
            if let Some(task) = self.task_by_key_mut(key) {
                task.pending_op = None;
            }
            return Err(panic);
        }
        Ok(None)
    }
}
