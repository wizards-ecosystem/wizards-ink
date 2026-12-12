use std::fmt;

use wizexec::authority::record::LaunchRecord;
use wizexec::execution::{CallAdmission, FUEL, FailureSite, TaskKey};
use wizexec::interp::builtins::{Host, Outcome};
use wizexec::interp::value::Value;
use wizexec::interp::{Panic, StackEntry};
use wizexec::native::cleanup::{NativeExecution, NativeExecutionStep};
use wizexec::native::{NativeChunk, NativeSchedule};
use wizexec::runtime::host::{HostSignal, signals};
use wizexec::scheduler::Termination;
use wizir::builtin::Builtin;
use wizir::code::Program;
use wizir::ids::ModuleId;
use wizir::span::Span;

use super::{Machine, start};

/// The linker selects one implementation for the whole program. A component
/// call can reenter this same machine through a checked import.
pub trait Extension: Sized {
    fn launch(record: &[u8], _image: &[u8], program: &Program) -> Result<LaunchRecord, String>;
    fn prepare(program: &Program, record: &LaunchRecord) -> Result<Self, String>;
    fn component(
        machine: &mut Machine<'_, Self>,
        kind: Builtin,
        args: &[Value],
        module: ModuleId,
        span: Span,
    ) -> Outcome;
}

pub(super) struct Core;

impl Extension for Core {
    fn launch(record: &[u8], _image: &[u8], program: &Program) -> Result<LaunchRecord, String> {
        if !program.components.is_empty() {
            return Err("component declarations require the component runtime".into());
        }
        LaunchRecord::decode(record).map_err(|error| error.to_string())
    }

    fn prepare(_: &Program, _: &LaunchRecord) -> Result<Self, String> {
        Ok(Self)
    }

    fn component(
        machine: &mut Machine<'_, Self>,
        _: Builtin,
        _: &[Value],
        module: ModuleId,
        span: Span,
    ) -> Outcome {
        Err(wizexec::interp::builtins::BuiltinFailure {
            panic: machine.raise(module, span, "the program declares no components".into()),
            owned: Vec::new(),
        })
    }
}

impl<E> fmt::Debug for Machine<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Machine")
            .field("task", &self.task)
            .finish_non_exhaustive()
    }
}

impl<E: Extension> Machine<'_, E> {
    pub fn extension(&mut self) -> &mut E {
        &mut self.extension
    }

    pub fn task(&self) -> TaskKey {
        self.task
    }

    pub fn cancellation_due(&self) -> bool {
        self.cancelling
    }

    /// Claim a host interrupt before returning the cancellation carrier to
    /// guest code. Cleanup can itself call exit, but it cannot replace SIGINT.
    pub fn interrupt(&mut self, module: ModuleId, span: Span) {
        if self.driver.signal() == Some(HostSignal::Interrupt) && self.boundary_exit.is_none() {
            let code = signals::INTERRUPT_EXIT;
            self.driver.request_exit(code);
            let failure = Panic::new(
                "interrupted".into(),
                wizexec::execution::FailureCause::Termination(code),
                module,
                span,
                Vec::new(),
            );
            self.boundary_exit = Some(Termination::new(Box::new(failure), None));
        }
        self.cancelling = true;
    }

    /// Run a synchronous host import to completion on the caller's task. A
    /// dirty call cannot park, spawn, or switch to a different task.
    pub fn invoke_import(
        &mut self,
        callable: &Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>> {
        let (body, captures, name) = match callable {
            Value::Fn(value) => {
                let id = self
                    .program
                    .world
                    .fn_id(value.module, value.site, value.instance);
                (
                    self.program.fns[id.0 as usize],
                    Vec::new(),
                    self.program.world.fn_info(id).name.as_str().into(),
                )
            }
            Value::Closure(closure) => (
                self.program
                    .closure_target(closure.module, closure.site, closure.instance),
                closure.captures.clone(),
                "fn(..)".into(),
            ),
            _ => {
                return Err(self.raise(
                    module,
                    span,
                    "an import must be a function or closure".into(),
                ));
            }
        };
        let Some(mut state) = start(self.native, body, args) else {
            return Err(self.raise(module, span, "the import has no compiled entry".into()));
        };
        state.set_captures(captures);
        let info = self.program.body(body);
        state.box_parameters(&info.cells, info.param_count());
        let mut execution = NativeExecution::new(state, vec![StackEntry { name, module, span }]);
        let admission = self.depth.enter(CallAdmission::Guest).map_err(|refusal| {
            let limit = refusal.at(
                self.task,
                FailureSite::Source { module, span },
                self.identity(body),
            );
            self.resource_limit(body, limit)
        })?;
        let result = self.run_import(&mut execution, module, span);
        admission.retire(&mut self.depth);
        result
    }

    fn run_import(
        &mut self,
        execution: &mut NativeExecution,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>> {
        let task = self.task;
        let native = self.native;
        let mut scopes = 0;
        loop {
            match execution.step(native, self, task, FUEL) {
                Ok(NativeExecutionStep::Returned(value)) => break Ok(value),
                Ok(NativeExecutionStep::Failed(panic)) => break Err(panic),
                Ok(NativeExecutionStep::Terminating(failure, _)) => {
                    self.boundary_exit
                        .get_or_insert_with(|| Termination::new(failure, Some(task)));
                }
                // A budget refill and an empty lexical scope need no scheduler turn.
                Ok(
                    NativeExecutionStep::Checkpoint(_)
                    | NativeExecutionStep::Suspended(NativeChunk::Yielded, _),
                ) => {}
                Ok(NativeExecutionStep::Suspended(
                    NativeChunk::Schedule(NativeSchedule::ScopeEnter),
                    _,
                )) => {
                    execution.open_scope(scopes, self.program);
                    scopes += 1;
                    let (_, pc) = execution.state().current();
                    execution.state_mut().resume_spawn(pc + 1);
                }
                Ok(NativeExecutionStep::Suspended(
                    NativeChunk::Schedule(NativeSchedule::ScopeExit),
                    _,
                )) => {
                    scopes -= 1;
                    execution.exit_scope(scopes, Vec::new(), self);
                }
                Ok(NativeExecutionStep::Suspended(..)) => {
                    let (body, pc) = execution.state().current();
                    let info = self.program.body(body);
                    let failure = self.raise(info.module, info.spans[pc as usize],
                        "callback-suspends: a callable entered from a foreign call tried to park, and a foreign call enters Wizzy without a scheduler turn".into());
                    execution.fail(self, failure);
                }
                Ok(NativeExecutionStep::RetireScope { scope, .. }) => {
                    scopes = scope;
                    execution.settle_scope(scope, Vec::new(), None, self);
                }
                Err(message) => break Err(self.raise(module, span, message)),
            }
        }
    }
}
