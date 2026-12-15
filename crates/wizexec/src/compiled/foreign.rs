use std::any::Any;

use wizir::builtin::Builtin;
use wizir::code::BindingSite;
use wizir::ids::ModuleId;
use wizir::image::Declarations;
use wizir::span::Span;

use crate::authority::Launch;
use crate::execution::{FailureCause, TaskKey};
use crate::foreign::native::dispatch::{self, Natives, Site};
use crate::interp::Panic;
use crate::interp::builtins::Outcome;
use crate::interp::value::Value;
use crate::runtime::RuntimeDriver;
use crate::runtime::observations::{Boundary, ForeignOutcome, Kind, Observation, SourceSite, Task};

use super::abi::Context;
use super::failure::{Cause, Failure};
use super::start;

/// # Safety
/// The adapter must check every imported argument and returned value against
/// the verified declaration before publishing it to the compiled caller.
pub unsafe trait Extension: Sized + 'static {
    const STACK: usize;
    fn prepare(launch: &Launch) -> Result<Self, String>;
    fn dispatch(caller: &mut Caller, kind: Builtin, args: &[Value]) -> Outcome;
}

type Dispatch = fn(&mut Caller, Builtin, &[Value]) -> Outcome;

#[derive(Debug, Clone, Copy)]
pub struct Support {
    prepare: fn(&Launch) -> Result<Box<dyn Any>, String>,
    dispatch: Dispatch,
    stack: usize,
}

impl Support {
    pub fn of<T: Extension>() -> Self {
        Self {
            prepare: |launch| Ok(Box::new(T::prepare(launch)?)),
            dispatch: T::dispatch,
            stack: T::STACK,
        }
    }
}

pub(super) struct Session<'data> {
    declarations: &'data Declarations,
    natives: Natives,
    stack: super::fiber::ForeignStack,
    components: Option<(Dispatch, Box<dyn Any>)>,
}

impl<'data> Session<'data> {
    pub(super) fn link(
        launch: &Launch,
        declarations: &'data Declarations,
        support: Option<Support>,
        driver: &dyn RuntimeDriver,
        frame: usize,
    ) -> Result<Option<Self>, Failure> {
        if declarations.bindings.is_empty() && declarations.components.is_empty() {
            return Ok(None);
        }
        let components = if declarations.components.is_empty() {
            None
        } else {
            let support = support.ok_or_else(|| {
                Failure::new(Cause::Entry(
                    "this program requires the component runtime".to_owned(),
                ))
            })?;
            let state =
                (support.prepare)(launch).map_err(|message| Failure::new(Cause::Entry(message)))?;
            Some((support.dispatch, state))
        };
        let mut natives = Natives::default();
        natives
            .link_bindings(&declarations.bindings, launch, driver)
            .map_err(|error| {
                Failure::new(Cause::Entry(format!(
                    "error[{}]: {}",
                    error.code, error.message
                )))
            })?;
        Ok(Some(Self {
            declarations,
            natives,
            stack: super::fiber::ForeignStack::new(frame, support.map_or(0, |s| s.stack))?,
            components,
        }))
    }
}

#[derive(Debug)]
pub struct Caller {
    context: *mut Context,
    site: Site,
    failure: Option<Failure>,
    interrupted: bool,
}

impl Caller {
    fn active(&self) -> &start::Task<'_, '_> {
        // SAFETY: The caller lives on the active stack. Reentry requires an exclusive borrow.
        unsafe { &*(*self.context).task.cast::<start::Task<'_, '_>>() }
    }

    fn active_mut(&mut self) -> &mut start::Task<'_, '_> {
        // SAFETY: Every suspension ends this borrow. Resume publishes a new activation.
        unsafe { &mut *(*self.context).task.cast::<start::Task<'_, '_>>() }
    }

    fn session(&self) -> &Session<'_> {
        self.active()
            .services
            .foreign
            .as_ref()
            .expect("linked foreign declaration")
    }

    fn session_mut(&mut self) -> &mut Session<'_> {
        self.active_mut()
            .services
            .foreign
            .as_mut()
            .expect("linked foreign declaration")
    }

    pub fn declarations(&self) -> &Declarations {
        self.session().declarations
    }

    pub fn extension<T: Extension>(&mut self) -> &mut T {
        self.session_mut()
            .components
            .as_mut()
            .and_then(|(_, state)| state.downcast_mut())
            .expect("the selected component runtime")
    }

    pub fn module(&self) -> ModuleId {
        self.site.module
    }

    pub fn span(&self) -> Span {
        self.site.span
    }

    pub fn driver(&mut self) -> &mut dyn RuntimeDriver {
        self.active_mut().driver
    }

    pub fn task_key(&self) -> TaskKey {
        self.active()
            .state
            .identity
            .expect("a scheduled foreign call")
            .0
    }

    pub fn cancellation_due(&self) -> bool {
        let state = &self.active().state;
        state.identity.is_some_and(|(_, cancelling)| cancelling) && !state.unwind.active()
    }

    pub fn raise(&self, message: String) -> Box<Panic> {
        Box::new(Panic::new(
            self.active().services.caps.redact(message),
            FailureCause::Panic,
            self.module(),
            self.span(),
            Vec::new(),
        ))
    }

    pub fn interrupt(&mut self) -> Box<Panic> {
        self.interrupted = true;
        let mut error = self.raise("task cancelled".to_owned());
        error.cause = FailureCause::Cancellation;
        error
    }

    pub fn observe(&mut self, kind: Kind) {
        let key = self.task_key();
        let site = self.site;
        self.driver().observe(Observation {
            task: Some(Task {
                slot: key.slot,
                generation: key.generation,
            }),
            site: Some(SourceSite {
                module: site.module.0,
                span: site.span,
                body: None,
                pc: None,
            }),
            kind,
        });
    }

    pub fn invoke(&mut self, callable: &Value, args: &[Value]) -> Result<Value, Box<Panic>> {
        if let Some(failure) = &self.failure {
            return Err(self.raise(super::sites::message(&failure.cause)));
        }
        let boundary = Boundary::Dirty;
        self.observe(Kind::ForeignBegin { boundary });
        // SAFETY: The boundary checked the inputs. No activation borrow crosses the call.
        let result = unsafe {
            let ctx = self.context;
            let was_dirty = std::mem::replace(&mut (*ctx).dirty, true);
            let source = std::mem::replace(
                &mut (*ctx).indirect_source,
                [self.site.module.0, self.site.span.start, self.site.span.end],
            );
            let result = super::callbacks::invoke(ctx, callable, args);
            (*ctx).indirect_source = source;
            (*ctx).dirty = was_dirty;
            result
        };
        let outcome = match &result {
            Ok(_) => ForeignOutcome::Returned,
            Err(failure) => match failure.cause {
                Cause::Depth { .. } | Cause::Memory(_) | Cause::ResourceLimit(_) => {
                    ForeignOutcome::ResourceLimit
                }
                Cause::ComponentTrap(_) => ForeignOutcome::Trap,
                _ => ForeignOutcome::Panic,
            },
        };
        self.observe(Kind::ForeignEnd { boundary, outcome });
        result.map_err(|failure| {
            let panic = self.raise(super::sites::message(&failure.cause));
            self.failure = Some(failure);
            panic
        })
    }
}

impl dispatch::Host for Caller {
    fn bindings(&self) -> &[BindingSite] {
        &self.declarations().bindings
    }
    fn natives(&self) -> &Natives {
        &self.session().natives
    }
    fn natives_mut(&mut self) -> &mut Natives {
        &mut self.session_mut().natives
    }
    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        self.driver()
    }
    fn observe_foreign(&mut self, kind: Kind, _: Site) {
        self.observe(kind);
    }
    fn invoke_callback(
        &mut self,
        callable: Value,
        args: Vec<Value>,
        _: Site,
    ) -> Result<Value, Box<Panic>> {
        self.invoke(&callable, &args)
    }
    fn raise(&self, _: Site, message: String) -> Box<Panic> {
        self.raise(message)
    }
}

pub(super) unsafe fn invoke(
    context: *mut Context,
    kind: Builtin,
    args: &[Value],
    module: ModuleId,
    span: Span,
) -> Result<Outcome, Failure> {
    let site = Site { module, span };
    let mut caller = Caller {
        context,
        site,
        failure: None,
        interrupted: false,
    };
    let Some(session) = caller.active().services.foreign.as_ref() else {
        return Err(Failure::new(Cause::Panic(
            "no foreign declarations are linked".to_owned(),
        )));
    };
    let component = session.components.as_ref().map(|pair| pair.0);
    // SAFETY: Only this task uses the segment. A pending signal goes to the scheduler
    // once all foreign frames have returned and the task stack has been restored.
    let outcome = unsafe {
        let mut segment = caller.session_mut().stack.acquire((*context).floor)?;
        let mut run = || {
            if matches!(kind, Builtin::NativeCall | Builtin::NativeTwin) {
                Ok(dispatch::dispatch(&mut caller, kind, args, site))
            } else {
                let dispatch = component.ok_or_else(|| {
                    Failure::new(Cause::Panic("no component runtime is linked".to_owned()))
                })?;
                Ok(dispatch(&mut caller, kind, args))
            }
        };
        let result: Result<Outcome, Failure> = if let Some(stack) = &mut segment {
            stack.run(context, run)
        } else {
            run()
        };
        if let Some(stack) = segment {
            caller.session_mut().stack.release(stack);
        }
        if caller.interrupted
            && let super::scheduler::Reply::Failed(error) =
                super::scheduler::switch(context, super::scheduler::Request::Yield)
        {
            match &mut caller.failure {
                None => caller.failure = Some(error),
                Some(failure) if !matches!(error.cause, Cause::Interrupted) => {
                    failure.suppressed.push(error);
                }
                Some(_) => {}
            }
        }
        result?
    };
    if let Some(failure) = caller.failure {
        return Err(failure);
    }
    Ok(outcome)
}
