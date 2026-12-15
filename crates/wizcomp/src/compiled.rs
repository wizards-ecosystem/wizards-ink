use wizexec::authority::Launch;
use wizexec::compiled::foreign::{Caller, Extension};
use wizexec::execution::{FailureCause, TaskKey};
use wizexec::interp::Panic;
use wizexec::interp::builtins::Outcome;
use wizexec::interp::value::Value;
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::Kind;
use wizir::builtin::Builtin;
use wizir::code::ComponentSite;
use wizir::ids::ModuleId;

use crate::dispatch::{self, Host, Site};
use crate::{Components, prepare_components};

#[derive(Debug)]
pub struct Runtime(Components);

// SAFETY: The verified WIT adapters check each argument and result at the boundary.
unsafe impl Extension for Runtime {
    const STACK: usize = crate::link::GUEST_STACK;

    fn prepare(launch: &Launch) -> Result<Self, String> {
        Ok(Self(prepare_components(launch)?))
    }

    fn dispatch(caller: &mut Caller, kind: Builtin, args: &[Value]) -> Outcome {
        let site = Site {
            module: caller.module(),
            span: caller.span(),
        };
        dispatch::dispatch(caller, kind, args, site)
    }
}

impl Host for Caller {
    fn declarations(&self) -> &[ComponentSite] {
        &Self::declarations(self).components
    }

    fn module_name(&self, module: ModuleId) -> &str {
        &Self::declarations(self).modules[module.0 as usize]
    }

    fn components(&mut self) -> &mut Components {
        &mut Self::extension::<Runtime>(self).0
    }

    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        Self::driver(self)
    }

    fn observe_foreign(&mut self, kind: Kind, _: Site) {
        Self::observe(self, kind);
    }

    fn invoke_import(&mut self, callable: Value, args: Vec<Value>) -> Result<Value, Box<Panic>> {
        Self::invoke(self, &callable, &args)
    }

    fn task_key(&self) -> TaskKey {
        Self::task_key(self)
    }

    fn cancellation_after_import(&self, _: Site) -> Option<Box<Panic>> {
        Self::cancellation_due(self).then(|| {
            let mut failure = Self::raise(self, "task cancelled".into());
            failure.cause = FailureCause::Cancellation;
            failure
        })
    }

    fn interrupt(&mut self, _: Site) -> Box<Panic> {
        Self::interrupt(self)
    }

    fn raise(&self, _: Site, message: String) -> Box<Panic> {
        Self::raise(self, message)
    }
}
