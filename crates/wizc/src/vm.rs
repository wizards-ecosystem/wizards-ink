//! The bytecode backend: compile the typed AST once, then run it.

mod checked_image;
mod compile;
pub mod fault_matrix;
mod seeds;
mod testing;
#[cfg(test)]
mod verify {
    mod tests;
}

pub use checked_image::{CheckedImageError, decode_for};
pub use compile::{compile, compile_mono, compile_unpropagated};
pub(crate) use compile::intern_type;
pub(crate) use compile::{compile_every, compile_session};
pub use seeds::{compile_source, malformed_image_seeds};
pub use testing::{
    ObservedTestOutcome, TestMatrix, run_tests, run_tests_launched, run_tests_observed_launched,
};

use crate::authority::CheckedLaunch;
use std::io::Write;
use wizexec::interp::report::{entry_args, finished, main_outcome};
use wizir::code::{self, Program};

use crate::check::Checked;
use crate::interp::ModuleUnit;
use wizexec::execution::ExecutionProfile;
use wizexec::interp::ExecutionError;
use wizvm::matrix::MatrixOptions;
use wizvm::{MainState, Vm};

/// A program and its native lowering: the tier [`run_main_on`] runs it on.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug)]
pub struct NativeTier<'program> {
    pub program: &'program Program,
    pub native: &'program wizexec::native::CompiledProgram,
}

/// `fn main()` on the VM with guest stdout in `out`; `seed` fixes every `std.random` draw
/// ([ADR-0030]).
pub fn run_main(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    args: Vec<String>,
    seed: u64,
    out: &mut dyn Write,
) -> Result<(), String> {
    let mut stderr = Vec::new();
    let launch = wizexec::authority::Launch::unflagged(checked);
    let mut driver = wizexec::runtime::ProductionDriver::new(args, seed, out, &mut stderr);
    let outcome = run_main_with_driver(checked, units, &launch, &mut driver);
    drop(driver);
    crate::interp::production_result(outcome, &stderr)
}

pub fn run_main_with_driver(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
) -> wizexec::interp::RunOutcome {
    run_main_with_profile(
        checked,
        units,
        launch,
        driver,
        wizexec::execution::ExecutionProfile::default(),
    )
}

pub fn run_main_with_profile(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
    profile: wizexec::execution::ExecutionProfile,
) -> wizexec::interp::RunOutcome {
    run_main_on(checked, units, launch, driver, profile, None)
}

/// The one launcher of `fn main()` on either tier; without a native tier it compiles for the VM.
pub fn run_main_on(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
    profile: wizexec::execution::ExecutionProfile,
    #[cfg(not(target_family = "wasm"))] native: Option<NativeTier<'_>>,
    #[cfg(target_family = "wasm")] native: Option<std::convert::Infallible>,
) -> wizexec::interp::RunOutcome {
    if let Err(error) = crate::interp::validate_execution(checked, units) {
        return finished(
            driver,
            wizexec::interp::RunOutcome::failed(format!("error: {error}")),
        );
    }
    if checked.main_entry().is_none() {
        return finished(
            driver,
            wizexec::interp::RunOutcome::failed(format!(
                "error: `{}` has no `fn main()`",
                units[checked.entry.0 as usize - wizir::language::std_modules()].path
            )),
        );
    }
    let compiled;
    let program = match native {
        #[cfg(not(target_family = "wasm"))]
        Some(tier) => tier.program,
        #[cfg(target_family = "wasm")]
        Some(never) => match never {},
        None => match compile(checked, units) {
            Ok(program) => {
                compiled = program;
                &compiled
            }
            Err(error) => {
                return finished(
                    driver,
                    wizexec::interp::RunOutcome::failed(format!("error: {error}")),
                );
            }
        },
    };
    if !belongs_to(program, checked) {
        return finished(
            driver,
            wizexec::interp::RunOutcome::failed(format!(
                "error: {}",
                wizexec::interp::ExecutionError::ProgramMismatch
            )),
        );
    }
    launch_main(program, launch, driver, profile, native, None).0
}

/// A machine for `program`, which must have been compiled from this check.
pub fn machine<'program>(
    program: &'program Program,
    checked: &'program Checked,
    driver: &'program mut dyn wizexec::runtime::RuntimeDriver,
    profile: ExecutionProfile,
) -> Result<Vm<'program>, ExecutionError> {
    if !belongs_to(program, checked) {
        return Err(ExecutionError::ProgramMismatch);
    }
    Vm::start(program, driver, profile)
}

/// [`machine`] on the native tier lowered from the same program.
#[cfg(not(target_family = "wasm"))]
pub fn native_machine<'program>(
    program: &'program Program,
    checked: &'program Checked,
    driver: &'program mut dyn wizexec::runtime::RuntimeDriver,
    native: &'program wizexec::native::CompiledProgram,
    profile: ExecutionProfile,
) -> Result<Vm<'program>, ExecutionError> {
    if !belongs_to(program, checked) {
        return Err(ExecutionError::ProgramMismatch);
    }
    Vm::start_native(program, driver, native, profile)
}

/// The coverage `vm` collected, once its program is shown to be compiled from this check and these units.
pub fn take_coverage(
    vm: &mut Vm<'_>,
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Option<wizvm::coverage::Report>, ExecutionError> {
    if !belongs_to(vm.program(), checked) {
        return Err(ExecutionError::ProgramMismatch);
    }
    crate::interp::validate_execution(checked, units)?;
    Ok(vm.take_coverage(units))
}

/// One session entry of the checked `main` from instruction `from`.
pub(crate) fn resume_main(
    vm: &mut Vm<'_>,
    checked: &Checked,
    from: usize,
    state: &MainState,
) -> Result<MainState, Box<wizexec::interp::Panic>> {
    let Some(main) = checked.main_fn() else {
        unreachable!("a session compiles a `main`")
    };
    let info = checked.world.fn_info(main);
    let slots = checked.tables(info.module).bodies[&info.body].slots as usize;
    assert!(
        info.params.is_empty(),
        "a session renders its own ambient `main`, so nothing is passed to resume"
    );
    vm.resume_main(from, state, slots, info.module, info.span)
}

/// Whether `program` was compiled from this check.
pub(crate) fn belongs_to(program: &Program, checked: &Checked) -> bool {
    program
        .checked_identity
        .as_ref()
        .is_some_and(|identity| std::sync::Arc::ptr_eq(identity, checked.execution_identity()))
}

impl From<&crate::check::linear::Drop> for code::CleanupDrop {
    fn from(drop: &crate::check::linear::Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved.clone(),
            holds_resource: drop.holds_resource,
        }
    }
}

/// `fn main()` of a program already compiled, which a caller runs on many inputs without compiling it again.
pub fn run_compiled_main(
    program: &Program,
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
    profile: wizexec::execution::ExecutionProfile,
) -> wizexec::interp::RunOutcome {
    if program.main.is_none() {
        return finished(
            driver,
            wizexec::interp::RunOutcome::failed(
                "error: the program has no `fn main()`".to_string(),
            ),
        );
    }
    launch_main(program, launch, driver, profile, None, None).0
}

/// `fn main()` of a compiled program on the VM within `steps` instructions, and whether it reached that bound: the
/// fuel an image nobody vouches for runs under.
pub fn run_compiled_main_within(
    program: &Program,
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
    profile: wizexec::execution::ExecutionProfile,
    steps: u64,
) -> (wizexec::interp::RunOutcome, bool) {
    if program.main.is_none() {
        return (
            finished(
                driver,
                wizexec::interp::RunOutcome::failed(
                    "error: the program has no `fn main()`".to_string(),
                ),
            ),
            false,
        );
    }
    launch_main(program, launch, driver, profile, None, Some(steps))
}

/// `fn main()` of a compiled program on its native lowering.
#[cfg(not(target_family = "wasm"))]
pub fn run_compiled_main_native(
    program: &Program,
    native: &wizexec::native::CompiledProgram,
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
    profile: wizexec::execution::ExecutionProfile,
) -> wizexec::interp::RunOutcome {
    if program.main.is_none() {
        return finished(
            driver,
            wizexec::interp::RunOutcome::failed(
                "error: the program has no `fn main()`".to_string(),
            ),
        );
    }
    launch_main(
        program,
        launch,
        driver,
        profile,
        Some(NativeTier { program, native }),
        None,
    )
    .0
}

fn launch_main(
    program: &Program,
    launch: &wizexec::authority::Launch,
    driver: &mut dyn wizexec::runtime::RuntimeDriver,
    profile: wizexec::execution::ExecutionProfile,
    #[cfg(not(target_family = "wasm"))] native: Option<NativeTier<'_>>,
    #[cfg(target_family = "wasm")] native: Option<std::convert::Infallible>,
    steps: Option<u64>,
) -> (wizexec::interp::RunOutcome, bool) {
    let main = program.main.expect("a launched program has a `main`");
    let machine = match native {
        #[cfg(not(target_family = "wasm"))]
        Some(tier) => Vm::start_native(program, driver, tier.native, profile),
        #[cfg(target_family = "wasm")]
        Some(never) => match never {},
        None => Vm::start(program, driver, profile),
    };
    let prepared = machine.map(|mut vm| -> Result<_, String> {
        if let Some(steps) = steps {
            vm.bound_matrix(MatrixOptions {
                steps_per_phase: steps,
                max_fault_cases: MatrixOptions::DEFAULT_MAX_FAULT_CASES,
                aggregate_steps_per_phase: MatrixOptions::DEFAULT_AGGREGATE_STEPS,
                max_report_bytes: MatrixOptions::DEFAULT_REPORT_BYTES,
            })?;
        }
        #[cfg(not(target_family = "wasm"))]
        vm.link(launch)
            .map_err(|refusal| format!("error[{}]: {}", refusal.code, refusal.message))?;
        let args = entry_args(program.world.caps, main, launch);
        let result = vm.call_named_fn_with(main.function, args);
        Ok((result, vm.matrix_refusal().is_some()))
    });
    match prepared {
        Ok(Ok((result, exhausted))) => (
            main_outcome(
                result,
                &program.world,
                &program.locations,
                driver,
                main.function,
            ),
            exhausted,
        ),
        Ok(Err(refusal)) => (
            finished(driver, wizexec::interp::RunOutcome::failed(refusal)),
            false,
        ),
        Err(error) => {
            let outcome = match error {
                wizexec::interp::ExecutionError::Configuration(error) => {
                    wizexec::interp::RunOutcome::configuration_refusal(error)
                }
                error => wizexec::interp::RunOutcome::failed(format!("error: {error}")),
            };
            (finished(driver, outcome), false)
        }
    }
}
