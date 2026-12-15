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

impl Extension for Runtime {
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
        &Caller::declarations(self).components
    }

    fn module_name(&self, module: ModuleId) -> &str {
        &Caller::declarations(self).modules[module.0 as usize]
    }

    fn components(&mut self) -> &mut Components {
        &mut Caller::extension::<Runtime>(self).0
    }

    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        Caller::driver(self)
    }

    fn observe_foreign(&mut self, kind: Kind, _: Site) {
        Caller::observe(self, kind);
    }

    fn invoke_import(&mut self, callable: Value, args: Vec<Value>) -> Result<Value, Box<Panic>> {
        Caller::invoke(self, callable, args)
    }

    fn task_key(&self) -> TaskKey {
        Caller::task_key(self)
    }

    fn cancellation_after_import(&self, _: Site) -> Option<Box<Panic>> {
        Caller::cancellation_due(self).then(|| {
            let mut failure = Caller::raise(self, "task cancelled".into());
            failure.cause = FailureCause::Cancellation;
            failure
        })
    }

    fn interrupt(&mut self, _: Site) -> Box<Panic> {
        Caller::interrupt(self)
    }

    fn raise(&self, _: Site, message: String) -> Box<Panic> {
        Caller::raise(self, message)
    }
}
