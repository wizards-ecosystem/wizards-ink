//! The start of every Wizzy executable ([ADR-0230] items 4 and 8): the object's `main` hands over its embedded
//! image, launch record and entry table, and `main` runs as compiled code on the wizexec runtime. No bytecode VM
//! is linked, so an operation compiled code leaves to the VM ends the run with a failure that says so. Builtins
//! reach the host only through what the launch record grants.

mod boundary;
pub mod layout;

use boundary::Core;
pub use boundary::Extension;

use std::ffi::{c_char, c_int};
use std::io::Write;

use wizexec::authority::record::{ForeignPolicy, LaunchRecord};
use wizexec::execution::{
    CallAdmission, CallDepth, CallableIdentity, FailureCause, FailureSite, ResourceLimit, TaskKey,
};
use wizexec::foreign::native::dispatch::{self, Natives};
use wizexec::interp::builtins::{CapabilityState, Host};
use wizexec::interp::report::{entry_args, finished, main_outcome, root_value};
use wizexec::interp::value::{Value, load_literal};
use wizexec::interp::{ConstantCache, Panic, RunOutcome, StackEntry};
use wizexec::native::cleanup::NativeExecution;
use wizexec::native::{BoundaryEvents, CompiledProgram, NativeHost, NativeState, facts, scheduler};
use wizexec::runtime::host::signals;
use wizexec::runtime::{ProductionDriver, RuntimeDriver, fresh_seed};
use wizir::code::{BodyId, Program, Reg};
use wizir::ids::{MainEntry, ModuleId};
use wizir::run_world::RunWorld;
use wizir::span::Span;

use layout::Embedded;

const NEEDS_VM: &str = "this executable cannot run this operation: compiled code hands it to the bytecode VM, which an executable does not contain";

/// The executable's process entry, which the program object's C `main` calls.
///
/// # Safety
///
/// `argv` holds `argc` NUL-terminated strings, and the three addresses satisfy [`Embedded::read`] for the whole
/// process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizbin_main(
    argc: c_int,
    argv: *const *const c_char,
    entries: *const u64,
    image: *const u64,
    launch: *const u64,
) -> c_int {
    // SAFETY: both entry points forward exactly the process arguments and embedded addresses.
    unsafe { entry::<Core>(argc, argv, entries, image, launch) }
}

/// Shared process setup for each runtime archive.
///
/// # Safety
///
/// The arguments and static data have the same requirements as [`wizbin_main`].
pub unsafe fn entry<E: Extension>(
    argc: c_int,
    argv: *const *const c_char,
    entries: *const u64,
    image: *const u64,
    launch: *const u64,
) -> c_int {
    let mut stderr = std::io::stderr();
    // SAFETY: the caller passes `main`'s own arguments.
    let args = match unsafe { arguments(argc, argv) } {
        Ok(args) => args,
        Err(error) => return refused(&mut stderr, error),
    };
    // SAFETY: the caller passes the object's symbols, which live as long as the process.
    let embedded = match unsafe { Embedded::read(entries, image, launch) } {
        Ok(embedded) => embedded,
        Err(error) => return refused(&mut stderr, error),
    };
    if let Err(error) = signals::install() {
        return refused(
            &mut stderr,
            &format!("signal handlers: {}", wizexec::io::io_reason(&error)),
        );
    }
    let mut stdout = std::io::stdout();
    let code = run_with::<E>(&embedded, args, &mut stdout, &mut stderr);
    let _ = stdout.flush();
    c_int::from(code)
}

/// The program's arguments, the first naming the executable as it was invoked.
#[cfg(unix)]
unsafe fn arguments(argc: c_int, argv: *const *const c_char) -> Result<Vec<String>, &'static str> {
    let count = usize::try_from(argc).map_err(|_| "a negative argument count")?;
    (0..count)
        .map(|index| {
            // SAFETY: `argv` holds `argc` NUL-terminated strings, as the caller guarantees.
            let argument = unsafe { std::ffi::CStr::from_ptr(*argv.add(index)) };
            argument
                .to_str()
                .map(str::to_string)
                .map_err(|_| "an argument is not UTF-8")
        })
        .collect()
}

/// The program's arguments as the host's wide command line holds them, which `argv` would hold in the ANSI code page.
#[cfg(windows)]
unsafe fn arguments(_: c_int, _: *const *const c_char) -> Result<Vec<String>, &'static str> {
    std::env::args_os()
        .map(|argument| {
            argument
                .into_string()
                .map_err(|_| "an argument is not UTF-8")
        })
        .collect()
}

fn refused(stderr: &mut dyn Write, error: &str) -> c_int {
    let _ = writeln!(stderr, "error: {error}");
    1
}

/// Runs the embedded program's `main` with `args`, writing its output and its failure as `wzi run` does; the
/// process exit status.
pub fn run(
    embedded: &Embedded<'_>,
    args: Vec<String>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    run_with::<Core>(embedded, args, stdout, stderr)
}

fn run_with<E: Extension>(
    embedded: &Embedded<'_>,
    args: Vec<String>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let outcome = {
        let mut driver = ProductionDriver::new(args, fresh_seed(), stdout, &mut *stderr);
        launched::<E>(embedded, &mut driver)
    };
    if let Some(error) = &outcome.entry_error {
        let _ = writeln!(stderr, "{error}");
    }
    if let Some(failure) = &outcome.failure {
        let _ = write!(stderr, "{failure}");
    }
    outcome.code
}

fn launched<E: Extension>(embedded: &Embedded<'_>, driver: &mut dyn RuntimeDriver) -> RunOutcome {
    let loaded = load::<E>(embedded);
    let (program, native, record) = match loaded {
        Ok(loaded) => loaded,
        Err(error) => return finished(driver, RunOutcome::failed(format!("error: {error}"))),
    };
    let Some(main) = program.main else {
        return finished(
            driver,
            RunOutcome::failed("error: the program has no `fn main()`".to_string()),
        );
    };
    match run_main::<E>(&program, &native, &record, main, driver) {
        Ok(result) => main_outcome(
            result,
            &program.world,
            &program.locations,
            driver,
            main.function,
        ),
        Err(error) => finished(
            driver,
            RunOutcome::failed(format!("error: native runtime: {error}")),
        ),
    }
}

/// The verified program, its compiled code and its launch; an executable does not run an image the verifier refuses.
fn load<E: Extension>(
    embedded: &Embedded<'_>,
) -> Result<(Program, CompiledProgram, LaunchRecord), String> {
    let program = wizir::image::decode(embedded.image).map_err(|error| error.to_string())?;
    if E::COMPONENTS == program.components.is_empty() {
        return Err("the selected runtime does not match the component declarations".into());
    }
    let record = if program.bindings.is_empty() && program.components.is_empty() {
        LaunchRecord::decode(embedded.launch)
    } else {
        let exe = std::env::current_exe()
            .map_err(|error| format!("cannot locate executable: {error}"))?;
        let root = exe.parent().ok_or("cannot locate executable directory")?;
        let policy = if cfg!(target_env = "musl") {
            ForeignPolicy::ComponentsOnly
        } else {
            ForeignPolicy::BindingsAndComponents
        };
        LaunchRecord::decode_for_image(embedded.launch, embedded.image, root, policy)
    }
    .map_err(|error| error.to_string())?;
    let parts = facts::decode(embedded.facts)?;
    // SAFETY: `Embedded::read`'s caller vouched that each entry is code compiled from this image's body with these
    // facts, executable while the embedded parts live, which outlive this program.
    let native =
        unsafe { CompiledProgram::new(&program, parts, embedded.entries.clone(), Box::new(())) }?;
    Ok((program, native, record))
}

fn run_main<E: Extension>(
    program: &Program,
    native: &CompiledProgram,
    record: &LaunchRecord,
    main: MainEntry,
    driver: &mut dyn RuntimeDriver,
) -> Result<Result<Value, Box<Panic>>, String> {
    let entry = program.world.fn_info(main.function);
    let body = *program
        .fns
        .get(main.function.0 as usize)
        .ok_or("the image's `main` has no body")?;
    let extension = E::prepare(program, record)?;
    let mut natives = Natives::default();
    if !program.bindings.is_empty() {
        natives
            .link(program, &record.launch, driver)
            .map_err(|refusal| format!("error[{}]: {}", refusal.code, refusal.message))?;
    }
    let mut root = Machine {
        program,
        native,
        extension,
        natives,
        task: TaskKey::ROOT,
        cancelling: false,
        events: BoundaryEvents::default(),
        stack: vec![StackEntry {
            name: entry.name.as_str().into(),
            module: entry.module,
            span: entry.span,
        }],
        driver,
        capability_state: CapabilityState::default(),
        root: root_value(program.world.caps, &record.launch),
        literals: vec![None; program.strings.len()],
        constants: ConstantCache::new(program.consts.len()),
        depth: CallDepth::new(record.profile),
    };
    let admission = match root.depth.enter(CallAdmission::Guest) {
        Ok(admission) => admission,
        Err(refusal) => {
            let cause = refusal.at(TaskKey::ROOT, FailureSite::HostEntry, root.identity(body));
            return Ok(Err(root.resource_limit(body, cause)));
        }
    };
    let args = entry_args(program.world.caps, main, &record.launch);
    let Some(mut state) = start(native, body, args) else {
        let info = program.body(body);
        return Ok(Err(root.panic(
            info.module,
            info.span,
            NEEDS_VM.to_string(),
        )));
    };
    let body = program.body(body);
    state.box_parameters(&body.cells, body.param_count());
    let execution = NativeExecution::new(state, std::mem::take(&mut root.stack));
    scheduler::run(native, &mut root, execution, admission)
}

/// `main`'s native state with its arguments in its first registers, when compiled code enters the body at its start.
fn start(native: &CompiledProgram, body: BodyId, args: Vec<Value>) -> Option<NativeState> {
    if !native.supports_region(body, 0) {
        return None;
    }
    let mut state = native.start_region(body).ok()?;
    for (reg, value) in args.into_iter().enumerate() {
        state.write_value(Reg::try_from(reg).ok()?, value);
    }
    Some(state)
}

/// The root task's machine: its stack, which a failure carries as the VM's does, and what its
/// builtins reach of the host, all from the launch record.
pub struct Machine<'run, E> {
    native: &'run CompiledProgram,
    extension: E,
    natives: Natives,
    task: TaskKey,
    cancelling: bool,
    events: BoundaryEvents,
    program: &'run Program,
    stack: Vec<StackEntry>,
    driver: &'run mut dyn RuntimeDriver,
    capability_state: CapabilityState,
    root: Value,
    literals: Vec<Option<Value>>,
    constants: ConstantCache,
    depth: CallDepth,
}

impl<E> Host for Machine<'_, E> {
    fn world(&self) -> &RunWorld {
        &self.program.world
    }

    fn driver(&mut self) -> &mut dyn RuntimeDriver {
        &mut *self.driver
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        self.panic(module, span, self.capability_state.redact(message))
    }

    fn capability_state(&mut self) -> &mut CapabilityState {
        &mut self.capability_state
    }

    fn root(&self) -> Value {
        self.root.clone()
    }
}

impl<E: Extension> NativeHost for Machine<'_, E> {
    fn program(&self) -> &Program {
        self.program
    }

    fn redact(&self, message: String) -> String {
        self.capability_state.redact(message)
    }

    fn literal(&mut self, index: u32) -> Value {
        load_literal(
            &mut self.literals[index as usize],
            &self.program.strings[index as usize],
        )
    }

    fn constants(&mut self) -> &mut ConstantCache {
        &mut self.constants
    }

    fn depth(&mut self) -> &mut CallDepth {
        &mut self.depth
    }

    fn select_task(&mut self, key: TaskKey, cancelling: bool) {
        self.task = key;
        self.cancelling = cancelling;
    }

    fn take_boundary_events(&mut self) -> BoundaryEvents {
        std::mem::take(&mut self.events)
    }

    fn foreign(
        &mut self,
        kind: wizir::builtin::Builtin,
        args: &[Value],
        module: ModuleId,
        span: Span,
    ) -> wizexec::interp::builtins::Outcome {
        if wizexec::interp::builtins::component_operation(kind) {
            E::component(self, kind, args, module, span)
        } else {
            dispatch::dispatch(self, kind, args, dispatch::Site { module, span })
        }
    }

    fn schedules_native_tasks(&self) -> bool {
        true
    }
}

impl<E> Machine<'_, E> {
    fn identity(&self, body: BodyId) -> CallableIdentity {
        let info = self.program.body(body);
        CallableIdentity {
            module: info.module,
            span: info.span,
            name: info.name.clone(),
        }
    }

    fn panic(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic::new(
            message,
            FailureCause::Panic,
            module,
            span,
            self.stack.clone(),
        ))
    }

    fn resource_limit(&self, body: BodyId, cause: ResourceLimit) -> Box<Panic> {
        let info = self.program.body(body);
        let (module, span) = match cause.site {
            FailureSite::Source { module, span } => (module, span),
            FailureSite::HostEntry => (info.module, info.span),
        };
        let mut failure = self.panic(module, span, cause.to_string());
        failure.cause = FailureCause::ResourceLimit(cause);
        failure.unwind_module = info.module;
        failure.unwind_span = info.span;
        failure
    }
}
