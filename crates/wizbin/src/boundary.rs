use std::fmt;

use wizexec::authority::record::LaunchRecord;
use wizexec::execution::{CallAdmission, FUEL, FailureSite, TaskKey};
use wizexec::foreign::native::dispatch::{self, Natives};
use wizexec::interp::builtins::{Host, Outcome};
use wizexec::interp::value::Value;
use wizexec::interp::{Panic, StackEntry};
use wizexec::native::cleanup::{NativeExecution, NativeExecutionStep};
use wizexec::native::{NativeChunk, NativeSchedule};
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::host::{HostSignal, signals};
use wizexec::runtime::observations::{Boundary, Kind, Observation, SourceSite, Task};
use wizexec::scheduler::Termination;
use wizir::builtin::Builtin;
use wizir::code::Program;
use wizir::ids::ModuleId;
use wizir::span::Span;

use super::{Machine, start};

/// The linker selects one implementation for the whole program. A component
/// call can reenter this same machine through a checked import.
pub trait Extension: Sized {
    const COMPONENTS: bool;
    fn prepare(program: &Program, record: &LaunchRecord) -> Result<Self, String>;
    fn component(
        machine: &mut Machine<'_, Self>,
        kind: Builtin,
        args: &[Value],
        module: ModuleId,
        span: Span,
    ) -> Outcome;
}

#[derive(Debug)]
pub struct Core;

impl Extension for Core {
    const COMPONENTS: bool = false;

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

    pub fn observe_foreign(&mut self, kind: Kind, module: ModuleId, span: Span) {
        let task = self.task;
        self.driver.observe(Observation {
            task: Some(Task {
                slot: task.slot,
                generation: task.generation,
            }),
            site: Some(SourceSite {
                module: module.0,
                span,
                body: None,
                pc: None,
            }),
            kind,
        });
    }

    /// Claim a host interrupt before returning the cancellation carrier to
    /// guest code. The scheduler applies cancellation with the cleanup shield.
    pub fn interrupt(&mut self, module: ModuleId, span: Span) {
        let Some(signal) = self.driver.signal() else {
            return;
        };
        if signal == HostSignal::Terminate {
            self.events.cancel_root = true;
        } else if self.events.exit.is_none() {
            let code = signals::INTERRUPT_EXIT;
            self.driver.request_exit(code);
            let failure = Panic::new(
                "interrupted".into(),
                wizexec::execution::FailureCause::Termination(code),
                module,
                span,
                Vec::new(),
            );
            self.events.exit = Some(Termination::new(Box::new(failure), None));
        }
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
        self.observe_foreign(
            Kind::ForeignBegin {
                boundary: Boundary::Dirty,
            },
            module,
            span,
        );
        let result = self.enter_import(callable, args, module, span);
        self.observe_foreign(
            Kind::ForeignEnd {
                boundary: Boundary::Dirty,
                outcome: wizexec::foreign::foreign_outcome(&result),
            },
            module,
            span,
        );
        result
    }

    fn enter_import(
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
        let mut state =
            start(self.native, body, args).map_err(|error| self.raise(module, span, error))?;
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
                    self.events
                        .exit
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
                Ok(NativeExecutionStep::Suspended(chunk, _)) => {
                    let (body, pc) = execution.state().current();
                    let info = self.program.body(body);
                    let message = match chunk {
                        NativeChunk::VmFallback => "compiled code tried to enter the bytecode VM",
                        _ => {
                            "callback-suspends: a callable entered from a foreign call tried to park, and a foreign call enters Wizzy without a scheduler turn"
                        }
                    };
                    let failure = self.raise(info.module, info.spans[pc as usize], message.into());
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

impl<E: Extension> dispatch::Host for Machine<'_, E> {
    fn bindings(&self) -> &[wizir::code::BindingSite] {
        &self.program.bindings
    }

    fn natives(&self) -> &Natives {
        &self.natives
    }

    fn natives_mut(&mut self) -> &mut Natives {
        &mut self.natives
    }

    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        self.driver
    }

    fn observe_foreign(&mut self, kind: Kind, site: dispatch::Site) {
        self.observe_foreign(kind, site.module, site.span);
    }

    fn invoke_callback(
        &mut self,
        callable: Value,
        args: Vec<Value>,
        site: dispatch::Site,
    ) -> Result<Value, Box<Panic>> {
        self.invoke_import(&callable, args, site.module, site.span)
    }

    fn raise(&self, site: dispatch::Site, message: String) -> Box<Panic> {
        Host::raise(self, site.module, site.span, message)
    }
}
