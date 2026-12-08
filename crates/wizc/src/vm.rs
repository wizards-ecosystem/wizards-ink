//! The bytecode backend: compile the typed AST once, then run it.

mod checked_image;
mod compile;
pub mod coverage;
pub mod exec;
pub mod fault_matrix;
mod seeds;
mod testing;
mod verify {
    pub(crate) use wizir::verify::*;

    #[cfg(test)]
    mod tests;
}

pub(super) use wizir::memory;
pub use wizir::{code, image};

pub use checked_image::{CheckedImageError, decode_for};
pub use code::Program;
pub use compile::{compile, compile_mono, compile_unpropagated};
pub(crate) use compile::{compile_every, compile_session};
pub use exec::Vm;
pub use seeds::{compile_source, malformed_image_seeds};
pub use testing::{
    ObservedTestOutcome, TestMatrix, run_tests, run_tests_launched, run_tests_observed_launched,
};

use crate::authority::CheckedLaunch;
use std::io::Write;

use crate::check::Checked;
use crate::interp::ModuleUnit;

/// A program and its native lowering: the tier [`run_main_on`] runs it on.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug)]
pub struct NativeTier<'program> {
    pub program: &'program Program,
    pub native: &'program crate::native::NativeProgram,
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
    let launch = crate::authority::Launch::unflagged(checked);
    let mut driver = crate::runtime::ProductionDriver::new(args, seed, out, &mut stderr);
    let outcome = run_main_with_driver(checked, units, &launch, &mut driver);
    drop(driver);
    crate::interp::production_result(outcome, &stderr)
}

pub fn run_main_with_driver(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
) -> crate::interp::RunOutcome {
    run_main_with_profile(
        checked,
        units,
        launch,
        driver,
        crate::execution::ExecutionProfile::default(),
    )
}

pub fn run_main_with_profile(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: crate::execution::ExecutionProfile,
) -> crate::interp::RunOutcome {
    run_main_on(checked, units, launch, driver, profile, None)
}

/// The one launcher of `fn main()` on either tier; without a native tier it compiles for the VM.
pub fn run_main_on(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: crate::execution::ExecutionProfile,
    #[cfg(not(target_family = "wasm"))] native: Option<NativeTier<'_>>,
    #[cfg(target_family = "wasm")] native: Option<std::convert::Infallible>,
) -> crate::interp::RunOutcome {
    if let Err(error) = crate::interp::validate_execution(checked, units) {
        return crate::interp::finished(
            driver,
            crate::interp::RunOutcome::failed(format!("error: {error}")),
        );
    }
    if checked.main_entry().is_none() {
        return crate::interp::finished(
            driver,
            crate::interp::RunOutcome::failed(format!(
                "error: `{}` has no `fn main()`",
                units[checked.entry.0 as usize - crate::check::world::std_modules()].path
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
                return crate::interp::finished(
                    driver,
                    crate::interp::RunOutcome::failed(format!("error: {error}")),
                );
            }
        },
    };
    if !belongs_to(program, checked) {
        return crate::interp::finished(
            driver,
            crate::interp::RunOutcome::failed(format!(
                "error: {}",
                crate::interp::ExecutionError::ProgramMismatch
            )),
        );
    }
    launch_main(program, launch, driver, profile, native, None).0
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
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: crate::execution::ExecutionProfile,
) -> crate::interp::RunOutcome {
    if program.main.is_none() {
        return crate::interp::finished(
            driver,
            crate::interp::RunOutcome::failed("error: the program has no `fn main()`".to_string()),
        );
    }
    launch_main(program, launch, driver, profile, None, None).0
}

/// `fn main()` of a compiled program on the VM within `steps` instructions, and whether it reached that bound: the
/// fuel an image nobody vouches for runs under.
pub fn run_compiled_main_within(
    program: &Program,
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: crate::execution::ExecutionProfile,
    steps: u64,
) -> (crate::interp::RunOutcome, bool) {
    if program.main.is_none() {
        return (
            crate::interp::finished(
                driver,
                crate::interp::RunOutcome::failed(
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
    native: &crate::native::NativeProgram,
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: crate::execution::ExecutionProfile,
) -> crate::interp::RunOutcome {
    if program.main.is_none() {
        return crate::interp::finished(
            driver,
            crate::interp::RunOutcome::failed("error: the program has no `fn main()`".to_string()),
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
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: crate::execution::ExecutionProfile,
    #[cfg(not(target_family = "wasm"))] native: Option<NativeTier<'_>>,
    #[cfg(target_family = "wasm")] native: Option<std::convert::Infallible>,
    steps: Option<u64>,
) -> (crate::interp::RunOutcome, bool) {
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
            vm.bound_matrix(fault_matrix::MatrixOptions {
                steps_per_phase: steps,
                max_fault_cases: fault_matrix::MatrixOptions::DEFAULT_MAX_FAULT_CASES,
                aggregate_steps_per_phase: fault_matrix::MatrixOptions::DEFAULT_AGGREGATE_STEPS,
                max_report_bytes: fault_matrix::MatrixOptions::DEFAULT_REPORT_BYTES,
            })?;
        }
        #[cfg(not(target_family = "wasm"))]
        vm.link(launch)
            .map_err(|refusal| format!("error[{}]: {}", refusal.code, refusal.message))?;
        let args = crate::interp::entry_args(program.world.caps, main, launch);
        let result = vm.call_named_fn_with(main.function, args);
        Ok((result, vm.matrix_refusal().is_some()))
    });
    match prepared {
        Ok(Ok((result, exhausted))) => (
            crate::interp::main_outcome(
                result,
                &program.world,
                &program.locations,
                driver,
                main.function,
            ),
            exhausted,
        ),
        Ok(Err(refusal)) => (
            crate::interp::finished(driver, crate::interp::RunOutcome::failed(refusal)),
            false,
        ),
        Err(error) => {
            let outcome = match error {
                crate::interp::ExecutionError::Configuration(error) => {
                    crate::interp::RunOutcome::configuration_refusal(error)
                }
                error => crate::interp::RunOutcome::failed(format!("error: {error}")),
            };
            (crate::interp::finished(driver, outcome), false)
        }
    }
}
