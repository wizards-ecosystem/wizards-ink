use crate::interp::builtins::{Host, Outcome, Prepared, WaitKind};
use crate::interp::value::Value;
use crate::runtime::RuntimeDriver;

use super::tasks::{TaskResume, WaitReason, WaitToken};
use super::{Site, Trap, Vm};

impl Vm<'_> {
    /// `Ok(None)` means the task parked and this instruction runs again when its operation completes.
    pub(super) fn host_wait(
        &mut self,
        kind: WaitKind,
        args: &mut Vec<Value>,
        retain: &[bool],
        site: Site,
    ) -> Trap<Option<Outcome>> {
        let Site { module, span } = site;
        let current = self.current;
        if let Some(op) = self.task_mut(current).pending_op.take() {
            if let Some(TaskResume::Host(completion)) = self.take_resume(WaitToken::Host(op)) {
                let host: &mut dyn Host = self;
                return Ok(Some(host.end_wait(
                    kind,
                    std::mem::take(args),
                    retain,
                    completion.result,
                    module,
                    span,
                )));
            }
        }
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
