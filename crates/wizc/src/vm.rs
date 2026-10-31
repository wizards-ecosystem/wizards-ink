//! The bytecode backend: compile the typed AST once, then run it.
//!
//! The VM and the tree-walker are two backends over one meaning. The spec plus
//! the decided designs define what a program does; a backend only changes how
//! fast it does it ([docs/design/compiler-architecture.md]). That pledge is
//! kept by a differential gate, not by hope: the shared non-concurrent corpus
//! and semantics probes must produce byte-identical output on both. VM-only
//! concurrency must run there while the tree walker refuses it explicitly.

pub mod code;
mod compile;
pub mod coverage;
pub mod exec;
pub mod fault_matrix;
pub(crate) mod memory;
mod testing;
mod verify;

use std::io::Write;

use crate::check::Checked;
use crate::interp::ModuleUnit;

pub use code::Program;
pub use compile::compile;
pub use exec::Vm;
pub use testing::{
    ObservedTestOutcome, TestMatrix, run_tests, run_tests_observed, run_tests_with_profile,
};

/// Runs `fn main()` on the VM, writing guest stdout to `out`.
///
/// The returned error is the rendered entry error, panic report, explicit
/// nonzero exit, or captured guest stderr explaining a failed run. Use
/// [`run_main_with_driver`] when the host needs the complete outcome and
/// separate output streams.
///
/// `seed` fixes every draw `std.random` makes; scheduling is deterministic
/// already, so a seeded program is reproducible from it
/// ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).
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

/// A program compiled from the checked program being launched, with its
/// native lowering: the tier [`run_main_on`] runs it on.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug)]
pub struct NativeTier<'program> {
    pub program: &'program Program,
    pub native: &'program crate::native::NativeProgram,
}

/// The one launcher of `fn main()`: validation, the entry's arguments, the
/// `Launch`'s root capability and the exit code are the same on either tier.
/// Without a native tier it compiles the program and runs it on the VM.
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
        return crate::interp::RunOutcome {
            code: 1,
            entry_error: None,
            failure_detail: None,
            configuration_error: None,
            failure: Some(format!("error: {error}")),
        };
    }
    let entry = checked.entry;
    let Some(main) = checked.main_entry() else {
        driver.finish();
        return crate::interp::RunOutcome {
            code: 1,
            entry_error: None,
            failure_detail: None,
            configuration_error: None,
            failure: Some(format!(
                "error: `{}` has no `fn main()`",
                units[entry.0 as usize - crate::check::world::STD_MODULES].path
            )),
        };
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
                return crate::interp::RunOutcome {
                    code: 1,
                    entry_error: None,
                    failure_detail: None,
                    configuration_error: None,
                    failure: Some(format!("error: {error}")),
                };
            }
        },
    };
    let machine = match native {
        #[cfg(not(target_family = "wasm"))]
        Some(tier) => Vm::new_native_with_profile(program, checked, driver, tier.native, profile),
        _ => Vm::new_with_profile(program, checked, driver, profile),
    };
    let prepared = machine.map(|mut vm| {
        let args = crate::interp::entry_args(checked, main, launch);
        vm.call_named_fn_with(main.function, args)
    });
    match prepared {
        Ok(result) => crate::interp::main_outcome(result, checked, units, driver),
        Err(error) => {
            driver.finish();
            match error {
                crate::interp::ExecutionError::Configuration(error) => {
                    crate::interp::RunOutcome::configuration_refusal(error)
                }
                error => crate::interp::RunOutcome {
                    code: 1,
                    entry_error: None,
                    failure: Some(format!("error: {error}")),
                    failure_detail: None,
                    configuration_error: None,
                },
            }
        }
    }
}
