//! The start of every Wizzy executable ([ADR-0230] items 4 and 8): the object's `main` hands over its embedded
//! image, launch record and entry table, and `main` runs as compiled code on the wizexec runtime. No bytecode VM
//! is linked, so an operation compiled code leaves to the VM ends the run with a failure that says so. Builtins
//! reach the host only through what the launch record grants.

pub mod layout;

use std::ffi::{c_char, c_int};
use std::io::Write;

use wizexec::authority::record::LaunchRecord;
use wizexec::execution::{
    CallAdmission, CallDepth, CallableIdentity, FUEL, FailureCause, FailureSite, ResourceLimit,
    TaskKey,
};
use wizexec::interp::builtins::{CapabilityState, Host};
use wizexec::interp::report::{entry_args, finished, main_outcome, root_value};
use wizexec::interp::value::{Value, load_literal};
use wizexec::interp::{ConstantCache, Panic, RunOutcome, StackEntry};
use wizexec::native::hosted::release_resources;
use wizexec::native::{CompiledProgram, NativeChunk, NativeHost, NativeSlot, NativeState, facts};
use wizexec::runtime::host::{HostSignal, signals};
use wizexec::runtime::{ProductionDriver, RuntimeDriver, fresh_seed};
use wizir::code::resume_plan;
use wizir::code::{BodyId, Op, Program, Reg};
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
    let code = run(&embedded, args, &mut stdout, &mut stderr);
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
    let outcome = {
        let mut driver = ProductionDriver::new(args, fresh_seed(), stdout, &mut *stderr);
        launched(embedded, &mut driver)
    };
    if let Some(error) = &outcome.entry_error {
        let _ = writeln!(stderr, "{error}");
    }
    if let Some(failure) = &outcome.failure {
        let _ = write!(stderr, "{failure}");
    }
    outcome.code
}

fn launched(embedded: &Embedded<'_>, driver: &mut dyn RuntimeDriver) -> RunOutcome {
    let loaded = load(embedded);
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
    match run_main(&program, &native, &record, main, driver) {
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
fn load(embedded: &Embedded<'_>) -> Result<(Program, CompiledProgram, LaunchRecord), String> {
    let program = wizir::image::decode(embedded.image).map_err(|error| error.to_string())?;
    let record = LaunchRecord::decode(embedded.launch).map_err(|error| error.to_string())?;
    let parts = facts::decode(embedded.facts)?;
    // SAFETY: `Embedded::read`'s caller vouched that each entry is code compiled from this image's body with these
    // facts, executable while the embedded parts live, which outlive this program.
    let native =
        unsafe { CompiledProgram::new(&program, parts, embedded.entries.clone(), Box::new(())) }?;
    Ok((program, native, record))
}

fn run_main(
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
    let mut root = Machine {
        program,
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
    loop {
        let (chunk, _) = native.run_chunk(&mut state, &mut root, TaskKey::ROOT, FUEL)?;
        match chunk {
            NativeChunk::Returned(register) => {
                let value = state
                    .take_value(register)
                    .ok_or("native return has no value")?;
                admission.retire(&mut root.depth);
                return Ok(Ok(value));
            }
            NativeChunk::Yielded => {
                if let Some(signal) = root.driver.signal() {
                    let (module, span) = root.current(&state);
                    let failure = match signal {
                        HostSignal::Interrupt => {
                            root.driver.request_exit(signals::INTERRUPT_EXIT);
                            let mut failure = root.panic(module, span, "interrupted".to_string());
                            failure.cause = FailureCause::Termination(signals::INTERRUPT_EXIT);
                            failure
                        }
                        HostSignal::Terminate => {
                            let mut failure =
                                root.panic(module, span, "task cancelled".to_string());
                            failure.cause = FailureCause::Cancellation;
                            failure
                        }
                    };
                    return Ok(Err(root.finish_panic(state, failure)));
                }
            }
            NativeChunk::Trapped(trap) => {
                let info = program.body(trap.body);
                let span = *info
                    .spans
                    .get(trap.pc as usize)
                    .ok_or("a trap at an instruction its body lacks")?;
                let panic = root.panic(info.module, span, trap.kind.message().to_string());
                return Ok(Err(root.finish_panic(state, panic)));
            }
            NativeChunk::Raised(panic) => {
                return Ok(Err(root.finish_panic(state, panic)));
            }
            NativeChunk::ResourceLimit(cause) => {
                let (body, _) = state.current();
                root.unwound(state, None);
                return Ok(Err(root.resource_limit(body, cause)));
            }
            NativeChunk::VmFallback | NativeChunk::GuardFailed | NativeChunk::Spawn { .. } => {
                let (module, span) = root.current(&state);
                root.unwound(state, None);
                return Ok(Err(root.panic(module, span, NEEDS_VM.to_string())));
            }
        }
    }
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
struct Machine<'run> {
    program: &'run Program,
    stack: Vec<StackEntry>,
    driver: &'run mut dyn RuntimeDriver,
    capability_state: CapabilityState,
    root: Value,
    literals: Vec<Option<Value>>,
    constants: ConstantCache,
    depth: CallDepth,
}

impl Host for Machine<'_> {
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

impl NativeHost for Machine<'_> {
    fn program(&self) -> &Program {
        self.program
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
}

impl Machine<'_> {
    fn identity(&self, body: BodyId) -> CallableIdentity {
        let info = self.program.body(body);
        CallableIdentity {
            module: info.module,
            span: info.span,
            name: info.name.clone(),
        }
    }

    fn current(&self, state: &NativeState) -> (ModuleId, Span) {
        let (body, pc) = state.current();
        let info = self.program.body(body);
        (
            info.module,
            info.spans.get(pc as usize).copied().unwrap_or(info.span),
        )
    }

    fn finish_panic(&mut self, state: NativeState, mut panic: Box<Panic>) -> Box<Panic> {
        self.unwound(state, Some(&panic));
        panic.stack.clone_from(&self.stack);
        panic
    }

    /// Adds a frame for each call compiled code had entered when it stopped, named by its callee at its call site.
    fn unwound(&mut self, state: NativeState, panic: Option<&Panic>) {
        let continuation = state.into_continuation();
        let mut frames = continuation.frames;
        for frame in &frames {
            if let Some(caller) = frame.caller {
                let site = self.program.body(caller.body);
                match site.code.get(caller.call_pc as usize) {
                    Some(Op::CallDefault(..)) => continue,
                    Some(Op::ConstRef(_, id)) => {
                        if let Some(panic) = panic {
                            self.constants.remember_panic(*id, panic);
                        }
                        continue;
                    }
                    _ => {}
                }
                self.stack.push(StackEntry {
                    name: self.program.body(frame.body).name.as_str().into(),
                    module: site.module,
                    span: site
                        .spans
                        .get(caller.call_pc as usize)
                        .copied()
                        .unwrap_or(site.span),
                });
            }
        }
        let mut caller = None;
        let mut return_unwind = continuation.return_unwind;
        let program = self.program;
        while let Some(mut frame) = frames.pop() {
            let body = program.body(frame.body);
            let suspended = caller.take();
            let pc = suspended.unwrap_or(frame.pc) as usize;
            let mut plan = body.unwind.get(pc).copied().unwrap_or(0);
            if suspended.is_some() {
                plan = resume_plan(&program.cleanups, plan);
            }
            let plan = &program.cleanups[return_unwind.take().unwrap_or(plan) as usize];
            let span = body.spans.get(pc).copied().unwrap_or(body.span);
            for entry in &plan.entries {
                if entry.holds_resource
                    && let NativeSlot::Owned(value) =
                        std::mem::replace(&mut frame.slots[entry.slot as usize], NativeSlot::Uninit)
                {
                    release_resources(self, value.into_value(), &entry.moved, body.module, span);
                }
            }
            caller = frame.caller.map(|site| site.call_pc);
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
