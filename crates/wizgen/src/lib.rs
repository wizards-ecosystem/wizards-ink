mod link;
pub mod lower;
mod object;
mod report;

pub use link::{Target, Toolchain, link};
pub use lower::object;
pub use object::NativeObject;

use std::mem;
use std::ops::DerefMut;

use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::default_libcall_names;
use cranelift::prelude::{Configurable, settings};
use wizexec::authority::record::LaunchRecord;
use wizexec::compiled::foreign::{Extension, Support};
use wizexec::execution::{ExecutionOptions, ExecutionProfile};
use wizexec::interp::RunOutcome;
use wizexec::runtime::RuntimeDriver;
use wizir::code::Program;

/// A frame's return address, saved frame pointer and alignment beyond what Cranelift reports.
const NATIVE_FRAME_SETUP: usize = 64;

/// A JIT module that frees its code when dropped, from the moment it is made.
struct JitCode(mem::ManuallyDrop<JITModule>);

impl Drop for JitCode {
    fn drop(&mut self) {
        // SAFETY: Only the owning executable can enter its code. No code address
        // escapes the borrow of that executable or the unfinished builder.
        unsafe { mem::ManuallyDrop::take(&mut self.0).free_memory() };
    }
}

impl std::ops::Deref for JitCode {
    type Target = JITModule;

    fn deref(&self) -> &JITModule {
        &self.0
    }
}

impl DerefMut for JitCode {
    fn deref_mut(&mut self) -> &mut JITModule {
        &mut self.0
    }
}

/// The program supplies source locations for structured diagnostics.
#[derive(Debug)]
pub struct Loaded<'program> {
    program: &'program Program,
    executable: lower::Executable,
    profile: ExecutionProfile,
}

impl Loaded<'_> {
    pub fn run(&self, driver: &mut dyn RuntimeDriver) -> RunOutcome {
        self.execute(driver, None)
    }

    pub fn run_with<E: Extension>(&self, driver: &mut dyn RuntimeDriver) -> RunOutcome {
        self.execute(driver, Some(Support::of::<E>()))
    }

    fn execute(&self, driver: &mut dyn RuntimeDriver, support: Option<Support>) -> RunOutcome {
        let result = self.executable.run_with(
            self.profile,
            ExecutionOptions::DEFAULT_MAX_MEMORY,
            driver,
            support,
        );
        report::outcome(self.program, &self.executable, result)
    }
}

/// Run the standalone lowering in process with a caller-supplied driver.
pub fn load<'program>(
    program: &'program Program,
    record: &LaunchRecord,
) -> Result<Loaded<'program>, String> {
    load_at(program, record, true)
}

pub fn load_unoptimized<'program>(
    program: &'program Program,
    record: &LaunchRecord,
) -> Result<Loaded<'program>, String> {
    load_at(program, record, false)
}

fn load_at<'program>(
    program: &'program Program,
    record: &LaunchRecord,
    optimized: bool,
) -> Result<Loaded<'program>, String> {
    Ok(Loaded {
        program,
        executable: lower::load(program, &record.launch, optimized)?,
        profile: record.profile,
    })
}

fn jit_module(optimized: bool) -> Result<JITModule, String> {
    let isa = cranelift::native::builder()?
        .finish(settings::Flags::new(isa_flags(optimized, false)?))
        .map_err(|error| error.to_string())?;
    let mut jit = JITBuilder::with_isa(isa, default_libcall_names());
    lower::register(&mut jit);
    Ok(JITModule::new(jit))
}

fn isa_flags(optimized: bool, pic: bool) -> Result<settings::Builder, String> {
    let mut flags = settings::builder();
    flags
        .set("enable_multi_ret_implicit_sret", "true")
        .map_err(|error| error.to_string())?;
    flags
        .set("use_colocated_libcalls", "false")
        .map_err(|error| error.to_string())?;
    flags
        .set("is_pic", if pic { "true" } else { "false" })
        .map_err(|error| error.to_string())?;
    let (opt_level, regalloc) = if optimized {
        ("speed", "backtracking")
    } else {
        ("none", "single_pass")
    };
    flags
        .set("opt_level", opt_level)
        .map_err(|error| error.to_string())?;
    flags
        .set("regalloc_algorithm", regalloc)
        .map_err(|error| error.to_string())?;
    // A frame larger than a guard page touches each page so the platform commits or reports overflow.
    flags
        .set("enable_probestack", "true")
        .map_err(|error| error.to_string())?;
    flags
        .set("probestack_strategy", "inline")
        .map_err(|error| error.to_string())?;
    // The invariant check on emitted code, kept in release builds too.
    flags
        .set("enable_verifier", "true")
        .map_err(|error| error.to_string())?;
    // regalloc2's symbolic checker proves each allocation keeps the dataflow; it costs compile time, so test builds only.
    if cfg!(debug_assertions) {
        flags
            .set("regalloc_checker", "true")
            .map_err(|error| error.to_string())?;
    }
    Ok(flags)
}
