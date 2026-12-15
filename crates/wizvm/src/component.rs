use wizcomp::Components;
use wizcomp::dispatch::{self, Host};
use wizexec::execution::TaskKey;
use wizexec::foreign::sources::Sources;
use wizexec::interp::Panic;
use wizexec::interp::builtins::Outcome;
use wizexec::interp::value::Value;
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::Kind;
use wizir::builtin::Builtin;
use wizir::code::ComponentSite;
use wizir::ids::ModuleId;

use super::{Site, Vm};

impl Vm<'_> {
    /// Where the artifacts of the program's components are read from and the digest each must have.
    pub fn set_components(&mut self, sources: Sources) {
        self.components.set_sources(sources);
    }

    pub(super) fn component(&mut self, kind: Builtin, args: &[Value], site: Site) -> Outcome {
        let Site { module, span } = site;
        dispatch::dispatch(self, kind, args, dispatch::Site { module, span })
    }
}

impl Host for Vm<'_> {
    fn declarations(&self) -> &[ComponentSite] {
        &self.program.components
    }

    fn module_name(&self, module: ModuleId) -> &str {
        self.program.world.module(module)
    }

    fn components(&mut self) -> &mut Components {
        &mut self.components
    }

    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        &mut self.driver
    }

    fn observe_foreign(&mut self, kind: Kind, _: dispatch::Site) {
        self.observe_foreign(kind);
    }

    fn invoke_import(&mut self, callable: Value, args: Vec<Value>) -> Result<Value, Box<Panic>> {
        self.enter_dirty(callable, args)
    }

    fn task_key(&self) -> TaskKey {
        self.current_key()
    }

    fn cancellation_after_import(&self, site: dispatch::Site) -> Option<Box<Panic>> {
        (self.task(self.current).cancelling && !self.cancellation_held()).then(|| {
            let dispatch::Site { module, span } = site;
            self.cancellation(Site { module, span })
        })
    }

    fn interrupt(&mut self, site: dispatch::Site) -> Box<Panic> {
        let dispatch::Site { module, span } = site;
        let site = Site { module, span };
        self.take_signal(site);
        self.cancellation(site)
    }

    fn raise(&self, site: dispatch::Site, message: String) -> Box<Panic> {
        self.raise_boxed(site.module, site.span, message)
    }
}
