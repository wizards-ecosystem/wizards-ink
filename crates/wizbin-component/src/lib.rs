//! The component archive supplies the component model without linking a VM.
//! Its wrappers and imports run in the same task as the caller.

use std::ffi::{c_char, c_int};
use wizbin::{Extension, Machine};
use wizcomp::Components;
use wizcomp::dispatch::{self, Host, Site};
use wizexec::authority::record::LaunchRecord;
use wizexec::execution::{FailureCause, TaskKey};
use wizexec::interp::Panic;
use wizexec::interp::builtins::{Host as BuiltinHost, Outcome};
use wizexec::interp::value::Value;
use wizexec::native::NativeHost;
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::Kind;
use wizir::builtin::Builtin;
use wizir::code::{ComponentSite, Program};
use wizir::ids::ModuleId;
use wizir::span::Span;

/// Entry for program objects that declare a component.
///
/// # Safety
///
/// Arguments are the process arguments and the addresses satisfy
/// [`wizbin::layout::Embedded::read`] for the lifetime of the process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizbin_component_main(
    argc: c_int,
    argv: *const *const c_char,
    entries: *const u64,
    image: *const u64,
    launch: *const u64,
) -> c_int {
    // SAFETY: the main object supplies the same static data to either archive.
    unsafe { wizbin::entry::<Runtime>(argc, argv, entries, image, launch) }
}

/// The runtime that gives an executable's components their instances.
#[derive(Debug)]
pub struct Runtime(Components);

impl Extension for Runtime {
    const COMPONENTS: bool = true;

    fn prepare(_: &Program, record: &LaunchRecord) -> Result<Self, String> {
        let mut components = Components::default();
        if let Some(sources) = record.launch.components() {
            for locked in &sources.components {
                let bytes = sources.read_component(&locked.path).map_err(|error| {
                    format!("cannot read component {}: {error}", locked.artifact)
                })?;
                if wizexec::sha256::sha256(&bytes) != locked.sha256 {
                    return Err(format!("component digest mismatch for {}", locked.artifact));
                }
            }
            components.set_sources(sources.clone());
        }
        Ok(Self(components))
    }

    fn component(
        machine: &mut Machine<'_, Self>,
        kind: Builtin,
        args: &[Value],
        module: ModuleId,
        span: Span,
    ) -> Outcome {
        let site = Site { module, span };
        dispatch::dispatch(&mut Caller { machine, site }, kind, args, site)
    }
}

struct Caller<'call, 'run> {
    machine: &'call mut Machine<'run, Runtime>,
    site: Site,
}

impl Host for Caller<'_, '_> {
    fn declarations(&self) -> &[ComponentSite] {
        &self.machine.program().components
    }

    fn module_name(&self, module: ModuleId) -> &str {
        self.machine.program().world.module(module)
    }
    fn components(&mut self) -> &mut Components {
        &mut self.machine.extension().0
    }
    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        self.machine.driver()
    }
    fn task_key(&self) -> TaskKey {
        self.machine.task()
    }
    fn raise(&self, site: Site, message: String) -> Box<Panic> {
        self.machine.raise(site.module, site.span, message)
    }

    fn observe_foreign(&mut self, kind: Kind, site: Site) {
        self.machine.observe_foreign(kind, site.module, site.span);
    }

    fn invoke_import(&mut self, callable: Value, args: Vec<Value>) -> Result<Value, Box<Panic>> {
        self.machine
            .invoke_import(&callable, args, self.site.module, self.site.span)
    }

    fn cancellation_after_import(&self, site: Site) -> Option<Box<Panic>> {
        self.machine
            .cancellation_due()
            .then(|| self.cancelled(site))
    }

    fn interrupt(&mut self, site: Site) -> Box<Panic> {
        self.machine.interrupt(site.module, site.span);
        self.cancelled(site)
    }
}

impl Caller<'_, '_> {
    fn cancelled(&self, site: Site) -> Box<Panic> {
        let mut failure = self.raise(site, "task cancelled".into());
        failure.cause = FailureCause::Cancellation;
        failure
    }
}
