//! The bytecode backend: compile the typed AST once, then run it.

mod compile;
pub mod fault_matrix;
#[cfg(test)]
mod seeds;
mod testing;

pub use compile::{
    compile, compile_every, compile_mono, compile_mono_unpropagated, compile_unpropagated,
};
pub(crate) use compile::{compile_session, intern_type};
pub use testing::{
    ObservedTestOutcome, TestMatrix, run_tests, run_tests_launched, run_tests_observed_image,
    run_tests_observed_launched,
};

use crate::authority::CheckedLaunch;
use std::io::Write;
use wizexec::interp::report::finished;
use wizir::code::{self, Program};

use crate::check::Checked;
use crate::interp::ModuleUnit;
use wizexec::execution::ExecutionProfile;
use wizexec::interp::ExecutionError;
use wizvm::{MainState, Vm};

pub use wizvm::{run_compiled_main, run_compiled_main_within};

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
    let launch = wizexec::authority::Launch::unflagged(checked, units)
        .map_err(|error| format!("error: {error}"))?;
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
    let program = match compile(checked, units) {
        Ok(program) => program,
        Err(error) => {
            return finished(
                driver,
                wizexec::interp::RunOutcome::failed(format!("error: {error}")),
            );
        }
    };
    run_compiled_main(&program, launch, driver, profile)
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

#[cfg(test)]
mod verify {
    mod tests;
}
