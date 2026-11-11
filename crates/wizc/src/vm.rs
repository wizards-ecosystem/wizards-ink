//! The bytecode backend: compile the typed AST once, then run it.

pub mod code;
mod compile;
pub mod coverage;
pub mod exec;
pub mod fault_matrix;
pub(super) mod memory;
mod testing;
mod verify;

pub use code::Program;
pub use compile::compile;
pub use exec::Vm;
pub use testing::{
    ObservedTestOutcome, TestMatrix, run_tests, run_tests_launched, run_tests_observed,
    run_tests_observed_launched, run_tests_with_profile,
};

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
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("vm.run");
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
        driver.finish();
        return crate::interp::RunOutcome::failed(format!("error: {error}"));
    }
    let entry = checked.entry;
    let Some(main) = checked.main_entry() else {
        driver.finish();
        return crate::interp::RunOutcome::failed(format!(
            "error: `{}` has no `fn main()`",
            units[entry.0 as usize - crate::check::world::STD_MODULES].path
        ));
    };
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
                driver.finish();
                return crate::interp::RunOutcome::failed(format!("error: {error}"));
            }
        },
    };
    let machine = match native {
        #[cfg(not(target_family = "wasm"))]
        Some(tier) => Vm::new_native_with_profile(program, checked, driver, tier.native, profile),
        _ => Vm::new_with_profile(program, checked, driver, profile),
    };
    #[cfg(not(target_family = "wasm"))]
    let mut refused = None;
    let prepared = machine.map(|mut vm| {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(sources) = launch.components() {
                vm.set_components(sources.clone());
            }
            if let Err(refusal) = vm.link_bindings(launch.components()) {
                refused = Some(refusal);
                return None;
            }
        }
        let args = crate::interp::entry_args(checked, main, launch);
        Some(vm.call_named_fn_with(main.function, args))
    });
    #[cfg(not(target_family = "wasm"))]
    if let Some(refusal) = refused {
        driver.finish();
        return crate::interp::RunOutcome::failed(format!(
            "error[{}]: {}",
            refusal.code, refusal.message
        ));
    }
    match prepared {
        Ok(Some(result)) => crate::interp::main_outcome(result, checked, units, driver),
        Ok(None) => unreachable!("a refused launch returned above"),
        Err(error) => {
            driver.finish();
            match error {
                crate::interp::ExecutionError::Configuration(error) => {
                    crate::interp::RunOutcome::configuration_refusal(error)
                }
                error => crate::interp::RunOutcome::failed(format!("error: {error}")),
            }
        }
    }
}
