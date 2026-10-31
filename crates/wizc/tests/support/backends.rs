//! One program launched on the tree walker, the VM, and the VM with the native
//! tier, on the deterministic simulation driver.

use wizc::{interp, project, vm};

/// What one launch of `main` printed, its exit status, and the panic it ended
/// with, if any.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Launched {
    pub stdout: String,
    pub code: u8,
    pub failure: Option<String>,
}

/// A program that checks without errors; warnings are the caller's business.
pub(crate) fn checked(source: &str) -> (Vec<project::ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "{diagnostics:?}\n{source}");
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        let errors: Vec<_> = tables
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{source}");
    }
    (modules, checked)
}

pub(crate) fn launch_everywhere(source: &str) -> Vec<(&'static str, Launched)> {
    launch_everywhere_with(source, wizc::execution::ExecutionProfile::default())
}

pub(crate) fn launch_everywhere_with(
    source: &str,
    profile: wizc::execution::ExecutionProfile,
) -> Vec<(&'static str, Launched)> {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = wizc::authority::Launch::unflagged(&checked);
        let driver = || {
            let mut driver =
                wizc::runtime::SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
            driver.strategy = wizc::runtime::ScheduleStrategy::Fifo;
            driver
        };
        let mut runs = Vec::new();
        let mut tree = driver();
        let outcome = interp::run_main_with_profile(&checked, &units, &launch, &mut tree, profile);
        runs.push((
            "tree",
            Launched {
                stdout: tree.stdout,
                code: outcome.code,
                failure: outcome.failure,
            },
        ));
        let mut bytecode = driver();
        let outcome = vm::run_main_with_profile(&checked, &units, &launch, &mut bytecode, profile);
        runs.push((
            "VM",
            Launched {
                stdout: bytecode.stdout,
                code: outcome.code,
                failure: outcome.failure,
            },
        ));
        #[cfg(not(target_family = "wasm"))]
        {
            let program = vm::compile(&checked, &units).expect("an executable program");
            let native = wizc::native::NativeProgram::compile(&program).expect("a native program");
            let mut machine = driver();
            let outcome = vm::run_main_on(
                &checked,
                &units,
                &launch,
                &mut machine,
                profile,
                Some(vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            );
            runs.push((
                "native",
                Launched {
                    stdout: machine.stdout,
                    code: outcome.code,
                    failure: outcome.failure,
                },
            ));
        }
        runs
    })
    .join()
    .expect("the backends finish")
}

/// Every backend prints `expected`, line for line, and ends as `failure` says,
/// with status 1 exactly when it panics.
pub(crate) fn assert_everywhere(source: &str, expected: &str, failure: Option<&str>) {
    for (backend, launched) in launch_everywhere(source) {
        assert_eq!(launched.failure.as_deref(), failure, "{backend}");
        assert_eq!(
            launched.code,
            u8::from(failure.is_some()),
            "{backend} status"
        );
        let lines: Vec<_> = launched.stdout.lines().collect();
        let wanted: Vec<_> = expected.lines().collect();
        assert_eq!(lines.len(), wanted.len(), "{backend} output length");
        for (index, (line, wanted)) in lines.iter().zip(&wanted).enumerate() {
            assert_eq!(line, wanted, "{backend} line {}", index + 1);
        }
    }
}

/// Every backend prints nothing and panics with `message` at `line`.
pub(crate) fn traps_everywhere(source: &str, message: &str, line: usize) {
    for (backend, launched) in launch_everywhere(source) {
        assert_eq!(launched.stdout, "", "{backend}: {source}");
        let failure = launched.failure.unwrap_or_default();
        assert!(
            failure.starts_with(&format!("panic: {message}\n")),
            "{backend}: {source}\n{failure}"
        );
        assert!(
            failure.contains(&format!("--> main.wzi:{line}:")),
            "{backend}: {failure}"
        );
    }
}
