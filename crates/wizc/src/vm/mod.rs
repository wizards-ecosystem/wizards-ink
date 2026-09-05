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
pub mod exec;
pub(crate) mod memory;
mod verify;

use std::io::Write;

use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome, render_panic};

pub use code::Program;
pub use compile::compile;
pub use exec::Vm;

/// Runs `fn main()` on the VM, writing guest stdout to `out`.
///
/// The returned error is the rendered entry error, panic report, explicit
/// nonzero exit, or captured guest stderr explaining a failed run. Use
/// [`run_main_with_driver`] when the host needs the complete outcome and
/// separate output streams.
///
/// `seed` fixes every draw `std.random` makes; scheduling is deterministic
/// already, so a seeded program is reproducible from it
/// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub fn run_main(
    checked: &Checked,
    units: &[ModuleUnit],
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
    units: &[ModuleUnit],
    launch: &crate::authority::Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
) -> crate::interp::RunOutcome {
    if let Err(error) = crate::interp::validate_execution(checked, units) {
        driver.finish();
        return crate::interp::RunOutcome {
            code: 1,
            entry_error: None,
            failure: Some(format!("error: {error}")),
        };
    }
    let entry = checked.entry;
    let Some(main) = checked.main_entry() else {
        driver.finish();
        return crate::interp::RunOutcome {
            code: 1,
            entry_error: None,
            failure: Some(format!(
                "error: `{}` has no `fn main()`",
                units[entry.0 as usize - crate::check::world::STD_MODULES].path
            )),
        };
    };
    let args = crate::interp::entry_args(checked, main, launch);
    let program = match compile(checked, units) {
        Ok(program) => program,
        Err(error) => {
            driver.finish();
            return crate::interp::RunOutcome {
                code: 1,
                entry_error: None,
                failure: Some(format!("error: {error}")),
            };
        }
    };
    let result = {
        let mut vm = Vm::new_validated(&program, checked, driver);
        vm.call_named_fn_with(main.function, args)
    };
    crate::interp::main_outcome(result, checked, units, driver)
}

/// Runs the selected `test` blocks on the VM.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit],
    seed: u64,
    filter: Option<&str>,
) -> Result<TestOutcome, crate::interp::ExecutionError> {
    let program = compile(checked, units)?;
    let mut tests = Vec::new();
    for index in crate::interp::selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
        let failure = {
            let mut vm = Vm::new(&program, checked, &mut driver)?;
            match vm.call_test(index) {
                Ok(()) => None,
                Err(panic) => Some(render_panic(&panic, units)),
            }
        };
        drop(driver);
        tests.push(crate::interp::TestRun {
            name,
            output: String::from_utf8_lossy(&captured).into_owned(),
            failure,
        });
    }
    Ok(TestOutcome { tests })
}
