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

/// # Safety
/// The object provides live code and immutable descriptors compiled from the same program.
/// `argv` contains `argc` NUL-terminated process arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizbin_compiled_component_main(
    argc: c_int,
    argv: *const *const c_char,
    layouts: *const wizexec::compiled::layouts::StaticTable,
    names: *const u8,
    sites: *const wizexec::compiled::sites::Site,
    launch: *const wizexec::compiled::abi::Launch,
) -> c_int {
    // SAFETY: the object supplies matching compiled descriptors and launch data.
    unsafe {
        wizbin::compiled::entry(
            argc,
            argv,
            layouts,
            names,
            sites,
            launch,
            Some(wizexec::compiled::foreign::Support::of::<
                wizcomp::compiled::Runtime,
            >()),
        )
    }
}

/// The runtime that gives an executable's components their instances.
#[derive(Debug)]
pub struct Runtime(Components);

impl Extension for Runtime {
    const COMPONENTS: bool = true;

    fn prepare(_: &Program, record: &LaunchRecord) -> Result<Self, String> {
        Ok(Self(wizcomp::prepare_components(&record.launch)?))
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
