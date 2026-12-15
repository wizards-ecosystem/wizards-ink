use wizexec::authority::Launch;
use wizexec::execution::ExecutionProfile;
use wizexec::interp::report::{entry_args, finished, main_outcome};
use wizexec::interp::{ExecutionError, RunOutcome};
use wizexec::runtime::RuntimeDriver;
use wizir::code::Program;

use crate::Vm;
use crate::matrix::MatrixOptions;

/// `fn main()` of a program already compiled, which a caller runs on many inputs without compiling it again.
pub fn run_compiled_main(
    program: &Program,
    launch: &Launch,
    driver: &mut dyn RuntimeDriver,
    profile: ExecutionProfile,
) -> RunOutcome {
    if program.main.is_none() {
        return finished(
            driver,
            RunOutcome::failed("error: the program has no `fn main()`".to_string()),
        );
    }
    launch_main(program, launch, driver, profile, None).0
}

/// `fn main()` of a compiled program on the VM within `steps` instructions, and whether it reached that bound: the
/// fuel an image nobody vouches for runs under.
pub fn run_compiled_main_within(
    program: &Program,
    launch: &Launch,
    driver: &mut dyn RuntimeDriver,
    profile: ExecutionProfile,
    steps: u64,
) -> (RunOutcome, bool) {
    if program.main.is_none() {
        return (
            finished(
                driver,
                RunOutcome::failed("error: the program has no `fn main()`".to_string()),
            ),
            false,
        );
    }
    launch_main(program, launch, driver, profile, Some(steps))
}

fn launch_main(
    program: &Program,
    launch: &Launch,
    driver: &mut dyn RuntimeDriver,
    profile: ExecutionProfile,
    steps: Option<u64>,
) -> (RunOutcome, bool) {
    let main = program.main.expect("a launched program has a `main`");
    let prepared = Vm::start(program, driver, profile).map(|mut vm| -> Result<_, String> {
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
        Ok(Err(refusal)) => (finished(driver, RunOutcome::failed(refusal)), false),
        Err(error) => {
            let outcome = match error {
                ExecutionError::Configuration(error) => RunOutcome::configuration_refusal(error),
                error => RunOutcome::failed(format!("error: {error}")),
            };
            (finished(driver, outcome), false)
        }
    }
}
