use wizc::authority::{Allowance, AllowanceError, Launch, LaunchRefusal};
use wizc::project::{self, ModuleData};
use wizc::runtime::{RuntimeDriver, SimulationDriver};

const DEPUTY: &str =
    include_str!("fixtures/embedded/programs/capability_threats/higher_order_deputy.wzi");
const RETAINED: &str =
    include_str!("fixtures/embedded/programs/capability_threats/retained_callable.wzi");
const PURE: &str = include_str!("fixtures/embedded/programs/capability_threats/pure_control.wzi");

fn analyzed(source: &str) -> (Vec<ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    assert!(modules[0].syntax_diagnostics().is_empty());
    let checked = project::check_modules(&modules, 0).unwrap();
    (modules, checked)
}

fn clean(source: &str) -> (Vec<ModuleData>, wizc::check::Checked) {
    let (modules, checked) = analyzed(source);
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    (modules, checked)
}

fn execute(
    checked: &wizc::check::Checked,
    modules: &[ModuleData],
    launch: &Launch,
    vm: bool,
) -> (u8, String, String, usize) {
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let mut driver = SimulationDriver::new(wizc::interp::eval::TEST_SEED);
    let result = if vm {
        wizc::vm::run_main_with_driver(checked, &units, launch, &mut driver)
    } else {
        wizc::interp::run_main_with_driver(checked, &units, launch, &mut driver)
    };
    (
        result.code,
        driver.stdout.clone(),
        result.failure.unwrap_or_default(),
        driver.effect_trace().len(),
    )
}

#[test]
fn callbacks_cannot_launder_authority_past_the_launch_filter() {
    for (source, output) in [(DEPUTY, "permitted\n"), (RETAINED, "retained\n")] {
        let (modules, checked) = clean(source);
        let denied = Allowance::parse(checked.world(), &[], true).unwrap();
        assert_eq!(
            Launch::authorize(&checked, &denied),
            Err(LaunchRefusal {
                withheld: vec!["io".to_string()]
            })
        );
        for flags in [
            vec!["io".to_string()],
            vec!["io".to_string(), "io".to_string()],
        ] {
            let allowance = Allowance::parse(checked.world(), &flags, false).unwrap();
            let launch = Launch::authorize(&checked, &allowance).unwrap();
            assert_eq!(launch.root().effects(), ["io"]);
            for vm in [false, true] {
                let result = execute(&checked, &modules, &launch, vm);
                assert_eq!(
                    (result.0, result.1.as_str(), result.2.as_str()),
                    (0, output, "")
                );
                assert!(result.3 > 0);
            }
        }
    }
}

#[test]
fn unsupported_target_grants_are_refused_before_execution() {
    let (_, checked) = clean(PURE);
    for flag in ["fs.read:./data", "net:api.example.com"] {
        assert!(matches!(
            Allowance::parse(checked.world(), &[flag.to_string()], false),
            Err(AllowanceError::Scoped(_))
        ));
    }
}

#[test]
fn capabilities_cannot_cross_a_data_channel() {
    let (_, refused) = analyzed(include_str!(
        "fixtures/embedded/programs/capability_threats/capabilities_cannot_cross_a_data_channel-01.wzi"
    ));
    let diagnostics: Vec<_> = refused
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .collect();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, "missing-bound");
    assert_eq!(
        diagnostics[0].message,
        "`Caps` must cross between tasks here: `Channel` needs it, but it does not"
    );
    let (modules, checked) = clean(PURE);
    let denied = Allowance::parse(checked.world(), &[], true).unwrap();
    let launch = Launch::authorize(&checked, &denied).unwrap();
    assert!(launch.root().effects().is_empty());
    assert_eq!(
        execute(&checked, &modules, &launch, true),
        (0, String::new(), String::new(), 0)
    );
    let walked = execute(&checked, &modules, &launch, false);
    assert_ne!(walked.0, 0);
    assert!(
        walked
            .2
            .contains("structured concurrency needs the bytecode VM")
    );
    assert_eq!(walked.3, 0);
}

#[test]
fn substituted_execution_units_are_refused_without_driver_effects() {
    let (modules, checked) = clean(DEPUTY);
    let (other_modules, _) = clean(RETAINED);
    let launch = Launch::unflagged(&checked);
    for vm in [false, true] {
        let refused = execute(&checked, &other_modules, &launch, vm);
        assert_ne!(refused.0, 0);
        assert!(refused.1.is_empty());
        assert!(!refused.2.is_empty());
        assert_eq!(refused.3, 0);
        let allowed = execute(&checked, &modules, &launch, vm);
        assert_eq!(allowed.0, 0);
        assert_eq!(allowed.1, "permitted\n");
    }
}

#[test]
fn cleanup_runs_once_on_success_and_panic() {
    for (source, expected, failure) in [
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/cleanup_runs_once_on_success_and_panic-01.wzi"
            ),
            "closed permit\n",
            "",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/cleanup_runs_once_on_success_and_panic-02.wzi"
            ),
            "closed permit\n",
            "stop",
        ),
    ] {
        let (modules, checked) = clean(source);
        let denied = Allowance::parse(checked.world(), &[], true).unwrap();
        assert_eq!(
            Launch::authorize(&checked, &denied),
            Err(LaunchRefusal {
                withheld: vec!["io".to_string()]
            })
        );
        let allowance = Allowance::parse(checked.world(), &["io".to_string()], false).unwrap();
        let launch = Launch::authorize(&checked, &allowance).unwrap();
        let walked = execute(&checked, &modules, &launch, false);
        let compiled = execute(&checked, &modules, &launch, true);
        assert_eq!(walked, compiled);
        assert_eq!(walked.1, expected);
        if failure.is_empty() {
            assert_eq!(walked.0, 0);
            assert!(walked.2.is_empty());
        } else {
            assert_ne!(walked.0, 0);
            assert!(walked.2.contains(failure), "{}", walked.2);
        }
    }
}

#[test]
fn vm_cancellation_shields_suspending_cleanup() {
    let (modules, checked) = clean(include_str!(
        "fixtures/embedded/programs/resources/cancellation_runs_shielded_cleanup_that_may_suspend-01.wzi"
    ));
    let launch = Launch::unflagged(&checked);
    let result = execute(&checked, &modules, &launch, true);
    assert_ne!(result.0, 0);
    assert_eq!(result.1, "closed sibling\n");
    assert!(result.2.contains("boom"), "{}", result.2);
    let walked = execute(&checked, &modules, &launch, false);
    assert_ne!(walked.0, 0);
    assert!(
        walked
            .2
            .contains("structured concurrency needs the bytecode VM")
    );
    assert!(walked.1.is_empty());
    assert_eq!(walked.3, 0);
}
