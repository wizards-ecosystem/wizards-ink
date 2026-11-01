use wizc::check::Checked;
use wizc::execution::{
    ConfigurationError, ExecutionOptions, ExecutionProfile, FailureCause, FailureSite,
    ResourceLimit, TaskKey,
};
use wizc::interp::{ExecutionError, Panic};
use wizc::project;
use wizc::runtime::{ProductionDriver, RuntimeDriver, SimulationDriver};
use wizc::vm::{Program, Vm};

const SOURCE: &str = include_str!(
    "fixtures/embedded/programs/guest_depth_vm/child_depth_failure_keeps_waiting_cleanup_failure_and_replays_after_quiescence-01.wzi"
);
const OUTPUT: &str = "closed failing\nclosed waiting\nclosed root\n";

struct Backend<'program> {
    program: &'program Program,
    #[cfg(not(target_family = "wasm"))]
    native: Option<&'program wizc::native::NativeProgram>,
}

fn profile(max_call_depth: u32) -> ExecutionProfile {
    ExecutionOptions { max_call_depth }
        .validate()
        .expect("supported fixture profile")
}

fn run(
    backend: &Backend<'_>,
    checked: &Checked,
    driver: &mut dyn RuntimeDriver,
    requested: ExecutionProfile,
) -> Result<Box<Panic>, ExecutionError> {
    let prepared = {
        #[cfg(not(target_family = "wasm"))]
        let machine = match backend.native {
            None => Vm::new_with_profile(backend.program, checked, driver, requested),
            Some(native) => {
                Vm::new_native_with_profile(backend.program, checked, driver, native, requested)
            }
        };
        #[cfg(target_family = "wasm")]
        let machine = Vm::new_with_profile(backend.program, checked, driver, requested);
        machine.map(|mut machine| {
            machine
                .call_named_fn(checked.main_entry().expect("main entry").function)
                .expect_err("the failing child exceeds its depth allowance")
        })
    };
    driver.finish();
    prepared
}

fn limit<'failure>(
    failure: &'failure Panic,
    program: &Program,
    name: &str,
) -> &'failure ResourceLimit {
    let FailureCause::ResourceLimit(limit) = &failure.cause else {
        panic!("expected a resource limit: {failure:?}");
    };
    assert_eq!(limit.limit, 2);
    assert_eq!(limit.attempted, 3);
    assert_ne!(limit.task, TaskKey::ROOT);
    assert_eq!(failure.message, limit.to_string());
    assert_eq!(limit.callee.name, name);
    let body = program
        .bodies()
        .iter()
        .find(|body| body.name == name)
        .expect("fixture callee");
    assert_eq!(limit.callee.module, body.module);
    assert_eq!(limit.callee.span, body.span);
    let FailureSite::Source { module, span } = limit.site else {
        panic!("the refusal occurs at a guest call");
    };
    assert_eq!(module, body.module);
    assert_eq!(span.text(SOURCE), format!("{name}()"));
    limit
}

fn failures(failure: &Panic, program: &Program) {
    let primary = limit(failure, program, "leaf");
    assert_eq!(failure.suppressed.len(), 1, "{failure:?}");
    let later = &failure.suppressed[0];
    let cleanup = limit(later, program, "cleanup_leaf");
    assert_ne!(primary.task, cleanup.task);
    assert!(later.suppressed.is_empty(), "{later:?}");
}

#[test]
fn child_depth_failure_keeps_waiting_cleanup_failure_and_replays_after_quiescence() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&checked, &units).expect("checked child cleanup fixture");
    #[cfg(not(target_family = "wasm"))]
    let native = wizc::native::NativeProgram::compile(&program).expect("native fixture regions");
    #[cfg(not(target_family = "wasm"))]
    {
        for name in ["trigger", "leaf", "helper", "cleanup_leaf"] {
            let index = program
                .bodies()
                .iter()
                .position(|body| body.name == name)
                .expect("fixture helper body");
            assert!(native.supports(wizc::vm::code::BodyId(index as u32)));
        }
    }
    #[cfg(not(target_family = "wasm"))]
    let backends = [
        Backend {
            program: &program,
            native: None,
        },
        Backend {
            program: &program,
            native: Some(&native),
        },
    ];
    #[cfg(target_family = "wasm")]
    let backends = [Backend { program: &program }];
    for backend in backends {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let production = {
            let mut driver = ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
            run(&backend, &checked, &mut driver, profile(2)).expect("matching production profile")
        };
        failures(&production, &program);
        assert_eq!(stdout, OUTPUT.as_bytes());
        assert!(stderr.is_empty());
        for seed in [41, 1234] {
            let mut recorded = SimulationDriver::with_profile(seed, profile(2));
            let failure = run(&backend, &checked, &mut recorded, profile(2))
                .expect("matching simulation profile");
            failures(&failure, &program);
            assert_eq!(recorded.stdout, OUTPUT);
            assert!(recorded.stderr.is_empty());
            assert!(recorded.divergence().is_none());
            let recording = recorded.recording();
            assert!(!recording.decisions.is_empty());
            assert_eq!(recording.profile(), profile(2));

            let mut replay = SimulationDriver::replay(recording.clone());
            let replayed = run(&backend, &checked, &mut replay, profile(2))
                .expect("the recorded profile is unchanged");
            assert_eq!(replayed, failure);
            assert_eq!(replay.stdout, OUTPUT);
            assert!(replay.stderr.is_empty());
            assert_eq!(replay.recording(), recording);
            assert!(replay.divergence().is_none());

            let mut refused = SimulationDriver::replay(recording);
            let error = run(&backend, &checked, &mut refused, profile(1))
                .expect_err("a changed replay profile is a host refusal");
            assert_eq!(
                error,
                ExecutionError::Configuration(ConfigurationError::ReplayCallDepth {
                    recorded: 2,
                    requested: 1,
                })
            );
            assert_eq!(refused.profile(), profile(2));
            assert!(refused.stdout.is_empty() && refused.stderr.is_empty());
            assert!(refused.effect_trace().is_empty());
            assert!(refused.decisions().is_empty());
            assert!(refused.divergence().is_none());
        }
    }
}
