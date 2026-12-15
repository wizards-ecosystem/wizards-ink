use wizexec::authority::Launch;
use wizexec::foreign::native::dispatch::{self, Host};
use wizexec::foreign::native::libraries::Refusal;
use wizexec::interp::Panic;
use wizexec::interp::builtins::Outcome;
use wizexec::interp::value::Value;
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::Kind;
use wizir::builtin::Builtin;
use wizir::code::BindingSite;

use super::{Site, Vm};

pub(super) use dispatch::Natives;

impl Vm<'_> {
    /// Opens the authorized native bindings before entering the program.
    pub fn link_bindings(&mut self, launch: &Launch) -> Result<(), Refusal> {
        self.natives
            .link_bindings(&self.program.bindings, launch, &self.driver)
    }

    pub(super) fn native(&mut self, kind: Builtin, args: &[Value], site: Site) -> Outcome {
        let Site { module, span } = site;
        dispatch::dispatch(self, kind, args, dispatch::Site { module, span })
    }
}

impl Host for Vm<'_> {
    fn bindings(&self) -> &[BindingSite] {
        &self.program.bindings
    }

    fn natives(&self) -> &Natives {
        &self.natives
    }

    fn natives_mut(&mut self) -> &mut Natives {
        &mut self.natives
    }

    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        &mut self.driver
    }

    fn observe_foreign(&mut self, kind: Kind, _: dispatch::Site) {
        self.observe_foreign(kind);
    }

    fn invoke_callback(
        &mut self,
        callable: Value,
        args: Vec<Value>,
        _: dispatch::Site,
    ) -> Result<Value, Box<Panic>> {
        self.enter_dirty(callable, args)
    }

    fn raise(&self, site: dispatch::Site, message: String) -> Box<Panic> {
        self.raise_boxed(site.module, site.span, message)
    }
}
