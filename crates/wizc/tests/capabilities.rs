//! The root capability: one unforgeable value, handed to `main` by an authorized launch.

use wizc::authority::{Allowance, Launch};
use wizc::check::types::Ty;
use wizc::check::{Checked, MainAbi};
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::runtime::{RuntimeDriver, SimulationDriver};
use wizc::vm;

const AMBIENT: &str = include_str!(
    "fixtures/embedded/programs/capabilities/the_entry_takes_nothing_or_the_root_capability-01.wzi"
);
const AMBIENT_RESULT: &str = include_str!(
    "fixtures/embedded/programs/capabilities/the_entry_takes_nothing_or_the_root_capability-02.wzi"
);
const ROOT: &str = include_str!(
    "fixtures/embedded/programs/capabilities/the_entry_takes_nothing_or_the_root_capability-03.wzi"
);
const ROOT_RESULT: &str = include_str!(
    "fixtures/embedded/programs/capabilities/the_entry_takes_nothing_or_the_root_capability-04.wzi"
);
const CARRIED: &str = include_str!(
    "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-01.wzi"
);

const READS: &str =
    include_str!("fixtures/embedded/programs/capabilities/a_launch_grants_least_authority-01.wzi");

const PRINTS_THROUGH_THE_ROOT: &str = include_str!(
    "fixtures/embedded/programs/capabilities/native_execution_carries_the_root_capability-01.wzi"
);

fn analyzed(source: &str) -> Vec<ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap()
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(ModuleData::unit).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, Checked) {
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    let found: Vec<&wizc::diagnostics::Diagnostic> = checked
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .collect();
    assert!(found.is_empty(), "fixture must check: {found:?}");
    (modules, checked)
}

fn codes(source: &str) -> Vec<String> {
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| {
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.to_string())
        })
        .collect()
}

fn assert_clean(source: &str) {
    let found = codes(source);
    assert!(found.is_empty(), "expected clean, got {found:?}\n{source}");
}

fn assert_code(source: &str, code: &str) {
    let found = codes(source);
    assert!(
        found.iter().any(|candidate| candidate == code),
        "expected [{code}], got {found:?}\n{source}"
    );
}

fn granted(source: &str, allow: &[&str], deny_all: bool) -> Result<Vec<String>, Vec<String>> {
    let (_modules, checked) = checked(source);
    let flags: Vec<String> = allow.iter().map(|grant| (*grant).to_string()).collect();
    let allowance =
        Allowance::parse(checked.world(), &flags, deny_all).expect("the flags are effect names");
    match Launch::authorize(&checked, &allowance) {
        Ok(launch) => Ok(launch.root().effects().to_vec()),
        Err(wizc::authority::LaunchRefusal { withheld }) => Err(withheld.effects),
    }
}

fn run(source: &str, tree_walk: bool) -> (u8, String, String) {
    let (modules, checked) = checked(source);
    let launch = Launch::unflagged(&checked);
    let units = units(&modules);
    let mut driver = SimulationDriver::new(wizc::interp::eval::TEST_SEED);
    let outcome = if tree_walk {
        interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
    } else {
        vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
    };
    (
        outcome.code,
        driver.stdout.clone(),
        outcome.failure.unwrap_or_default(),
    )
}

#[test]
fn the_entry_takes_nothing_or_the_root_capability() {
    for (source, abi) in [
        (AMBIENT, MainAbi::Ambient),
        (AMBIENT_RESULT, MainAbi::Ambient),
        (ROOT, MainAbi::RootCaps),
        (ROOT_RESULT, MainAbi::RootCaps),
    ] {
        assert_clean(source);
        let (_modules, checked) = checked(source);
        assert_eq!(checked.main_entry().expect("an entry").abi, abi, "{source}");
    }
}

#[test]
fn every_other_entry_signature_is_refused() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capabilities/every_other_entry_signature_is_refused-07.wzi"
        ),
    ] {
        assert_code(source, "main-signature");
        let modules = analyzed(source);
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.main_entry().is_none(),
            "a refused signature keeps its ABI unguessed:\n{source}"
        );
    }
}

#[test]
fn a_root_capability_is_carried_but_never_opened() {
    assert_clean(CARRIED);
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-02.wzi"
            ),
            "unknown-name",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-03.wzi"
            ),
            "sealed-representation",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-04.wzi"
            ),
            "not-displayable",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-05.wzi"
            ),
            "missing-bound",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-06.wzi"
            ),
            "map-key-type",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-07.wzi"
            ),
            "sealed-representation",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-08.wzi"
            ),
            "missing-bound",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-09.wzi"
            ),
            "reserved-type-name",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capabilities/a_root_capability_is_carried_but_never_opened-10.wzi"
            ),
            "missing-bound",
        ),
    ] {
        assert_code(source, code);
    }
}

#[test]
fn a_launch_grants_least_authority() {
    let exact = vec!["fs.read".to_string(), "io".to_string()];
    assert_eq!(granted(READS, &[], false), Ok(exact.clone()), "no flags");
    assert_eq!(
        granted(READS, &["fs.read", "io"], false),
        Ok(exact.clone()),
        "exact leaves"
    );
    assert_eq!(
        granted(READS, &["fs", "io"], false),
        Ok(exact.clone()),
        "namespace grant"
    );
    assert_eq!(
        granted(READS, &["io", "fs", "io", "fs.read"], false),
        Ok(exact),
        "redundant and reordered flags"
    );
    assert_eq!(
        granted(READS, &["fs.read"], false),
        Err(vec!["io".to_string()]),
        "a withheld effect refuses the launch"
    );
    assert_eq!(
        granted(READS, &[], true),
        Err(vec!["fs.read".to_string(), "io".to_string()]),
        "--deny-all refuses an effectful entry"
    );
    assert_eq!(
        granted(ROOT, &[], true),
        Ok(Vec::new()),
        "--deny-all admits an authority-free entry with an empty root"
    );
    assert_eq!(
        granted(ROOT, &[], false),
        Ok(Vec::new()),
        "an authority-free entry gets nothing even unflagged"
    );
}

#[test]
fn both_backends_transport_the_same_root() {
    for source in [CARRIED, PRINTS_THROUGH_THE_ROOT] {
        let walked = run(source, true);
        let compiled = run(source, false);
        assert_eq!(walked, compiled);
        assert_eq!(walked.0, 0, "{}", walked.2);
    }
    assert_eq!(run(PRINTS_THROUGH_THE_ROOT, true).1, "3\n");
}

#[test]
fn portable_bytecode_refuses_the_capability_entry() {
    let (modules, program) = checked(ROOT);
    let units = units(&modules);
    let error = wizc::artifact::build(&program, &units).expect_err("a capability entry is refused");
    assert!(
        matches!(
            error,
            wizc::artifact::BuildError::UnsupportedEntryCapability
        ),
        "{error}"
    );
    let message = error.to_string();
    assert!(message.contains("portable bytecode v1"), "{message}");
    assert!(message.contains("`wzi run`"), "{message}");
}

fn simulated(source: &str, world: &str, vm: bool) -> (u8, String, String, Vec<String>) {
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked);
    let world = wizc::vm::fault_matrix::SimulationWorld::from_json(world).unwrap();
    let mut driver = world.driver(
        wizc::interp::eval::TEST_SEED,
        wizc::execution::ExecutionProfile::default(),
    );
    let outcome = if vm {
        vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
    } else {
        interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
    };
    let trace = wizc::runtime::RuntimeDriver::effect_trace(&driver)
        .iter()
        .map(|event| event.operation.to_string())
        .collect();
    (
        outcome.code,
        driver.stdout.clone(),
        outcome.failure.unwrap_or_default(),
        trace,
    )
}

const WORLD: &str = r#"{"directories":["/data"],"files":{"/data/metrics.csv":"a,b"},"roots":["/data"],"env":{"HOME":"/h","PATH":"/p"}}"#;

const ATTENUATIONS: &str =
    include_str!("fixtures/embedded/programs/capability_values/attenuations-01.wzi");

#[test]
fn a_handle_opening_attenuation_is_one_trace_event_and_pure_narrowing_is_none() {
    let walked = simulated(ATTENUATIONS, WORLD, false);
    let compiled = simulated(ATTENUATIONS, WORLD, true);
    assert_eq!(walked, compiled, "the backends disagreed");
    assert_eq!(walked.2, "");
    assert_eq!(walked.1, "Some(\"/h\") None 0 1\ntrue\n");
    let opens = walked
        .3
        .iter()
        .filter(|operation| operation.starts_with("fs.open_dir"))
        .count();
    assert_eq!(opens, 2, "{:?}", walked.3);
    let others = walked
        .3
        .iter()
        .filter(|operation| !operation.starts_with("stdout:"))
        .count();
    assert_eq!(others, 7, "{:?}", walked.3);
}

#[test]
fn a_seeded_replay_of_two_attenuations_is_byte_equal() {
    let (modules, checked) = checked(ATTENUATIONS);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked);
    let world = wizc::vm::fault_matrix::SimulationWorld::from_json(WORLD).unwrap();
    let mut first = world.driver(41, wizc::execution::ExecutionProfile::default());
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut first);
    assert_eq!(outcome.failure, None);
    let mut replay = world.replay(first.recording());
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut replay);
    assert_eq!(outcome.failure, None);
    assert_eq!(replay.divergence(), None);
    assert_eq!(first.effect_trace(), replay.effect_trace());
}

#[test]
fn the_fault_matrix_reaches_directory_opens_and_file_reads() {
    use std::io::ErrorKind;
    use wizc::runtime::ScriptedFault;
    const READS: &str = include_str!("fixtures/embedded/programs/capability_values/reads-01.wzi");
    for (operation, expected) in [
        ("fs.open_dir", "dir failed\n"),
        ("fs.open", "open failed\n"),
        ("fs.read", "read failed\n"),
    ] {
        for use_vm in [false, true] {
            let (modules, checked) = checked(READS);
            let units = units(&modules);
            let launch = Launch::unflagged(&checked);
            let world = wizc::vm::fault_matrix::SimulationWorld::from_json(WORLD).unwrap();
            let mut driver = world.driver(1, wizc::execution::ExecutionProfile::default());
            driver.script_fault(ScriptedFault::new(
                operation,
                1,
                ErrorKind::PermissionDenied,
                "injected",
            ));
            let outcome = if use_vm {
                vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
            } else {
                interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
            };
            assert_eq!(outcome.failure, None, "{operation}");
            assert_eq!(driver.stdout, expected, "{operation} vm={use_vm}");
            assert_eq!(driver.applied_faults(), 1, "{operation}");
            assert_eq!(driver.open_files(), 0, "{operation}");
        }
    }
}

#[test]
fn a_test_block_receives_the_root_its_own_body_needs() {
    const TESTS: &str = include_str!("fixtures/embedded/programs/capability_values/tests-01.wzi");
    let (_modules, checked) = checked(TESTS);
    let found: Vec<Vec<String>> = (0..checked.world().tests.len())
        .map(|index| {
            Launch::for_test(&checked, index, &Allowance::default())
                .root()
                .effects()
                .to_vec()
        })
        .collect();
    assert_eq!(found, [vec!["fs.read".to_string()], Vec::new(), Vec::new()]);
    let bounded = Allowance::parse(checked.world(), &["fs.read:/data".to_string()], false).unwrap();
    let launch = Launch::for_test(&checked, 0, &bounded);
    assert_eq!(
        launch.root().bounds(),
        [wizc::authority::Bound {
            effect: "fs.read".to_string(),
            target: "/data".to_string()
        }]
    );
}

fn carries(ty: &Ty, capability: &dyn Fn(&Ty) -> bool) -> bool {
    match ty {
        Ty::Tuple(parts) => parts.iter().any(|part| carries(part, capability)),
        Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
            carries(inner, capability)
        }
        Ty::Map(key, value) => carries(key, capability) || carries(value, capability),
        Ty::Struct(_, args) | Ty::Enum(_, args) => {
            capability(ty) || args.iter().any(|arg| carries(arg, capability))
        }
        other => capability(other),
    }
}

#[test]
fn no_path_leads_from_an_absent_capability_to_an_effect() {
    use wizc::check::world::{
        Builtin, CHILD, CLOCK, CONSOLE, CapOp, DELEGATED, DIR, FILE, HOST, LISTENER, PIPE, REVOKER,
        RUNNER, SECRETS_SOURCE, SOCKET, SOURCE, VARS, builtin_effects,
    };

    let world = wizc::check::world::World::new();
    let capability = |ty: &Ty| match ty {
        Ty::Struct(id, _) => {
            *id == world.caps
                || [
                    DIR,
                    FILE,
                    VARS,
                    CLOCK,
                    SOURCE,
                    SECRETS_SOURCE,
                    CONSOLE,
                    DELEGATED,
                    REVOKER,
                    RUNNER,
                    CHILD,
                    PIPE,
                    HOST,
                    LISTENER,
                    SOCKET,
                ]
                .contains(id)
        }
        _ => false,
    };
    let ambient = |kind: Builtin| {
        matches!(
            kind,
            Builtin::Print
                | Builtin::FsReadText
                | Builtin::FsWriteText
                | Builtin::FsReadBytes
                | Builtin::FsWriteBytes
                | Builtin::FsExists
                | Builtin::FsListDir
                | Builtin::EnvArgs
                | Builtin::EnvVar
                | Builtin::IoReadLine
                | Builtin::IoEprint
                | Builtin::TimeNowMs
                | Builtin::TimeSleepMs
                | Builtin::RandomInt
                | Builtin::RandomFloat
                | Builtin::Exit
                | Builtin::Cap(
                    CapOp::SecretToken { source: false }
                        | CapOp::SecretBytes { source: false }
                        | CapOp::SecretInt { source: false }
                )
        )
    };
    let mut effectful = 0;
    let mut minting: Vec<&str> = Vec::new();
    for builtin in &world.builtins {
        let first_is_capability = builtin.params.first().is_some_and(capability);
        if !builtin_effects(builtin.kind).is_empty() {
            effectful += 1;
            assert!(
                ambient(builtin.kind) || first_is_capability,
                "{} carries an effect with no capability first",
                builtin.name
            );
        }
        if carries(&builtin.return_type, &capability) {
            minting.push(builtin.name);
            assert!(
                first_is_capability || builtin.name == "%test_root",
                "{} returns a capability without taking one",
                builtin.name
            );
        }
    }
    minting.sort_unstable();
    assert!(effectful > 30, "{effectful}");
    assert_eq!(
        minting,
        [
            "%test_root",
            "accept",
            "clock",
            "connect",
            "console",
            "create_new",
            "create_private",
            "delegate",
            "delegate",
            "delegate",
            "delegate",
            "delegate",
            "delegate",
            "delegate",
            "delegate",
            "delegate",
            "host",
            "host",
            "listen",
            "only",
            "open_append",
            "open_read",
            "open_write",
            "read_only",
            "read_only",
            "read_write",
            "read_write",
            "receive",
            "receive",
            "receive",
            "receive",
            "receive",
            "receive",
            "receive",
            "receive",
            "receive",
            "revocable",
            "revocable",
            "runner",
            "source",
            "source",
            "spawn",
            "take_stderr",
            "take_stdin",
            "take_stdout",
            "vars",
        ]
    );
}

#[test]
fn the_fault_matrix_runs_a_test_under_the_launch_flags() {
    const TESTS: &str = include_str!("fixtures/embedded/programs/capability_values/tests-01.wzi");
    let (modules, checked) = checked(TESTS);
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let world = wizc::vm::fault_matrix::SimulationWorld::from_json(WORLD).unwrap();
    let baseline_failed = |flags: &[&str]| {
        let flags: Vec<String> = flags.iter().map(|flag| (*flag).to_string()).collect();
        let allowance = Allowance::parse(checked.world(), &flags, false).unwrap();
        vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            vm::fault_matrix::MatrixRequest {
                test: 0,
                seed: 1,
                profile: wizc::execution::ExecutionProfile::default(),
                world: &world,
                options: vm::fault_matrix::MatrixOptions::default(),
                allowance: &allowance,
                assess_publication: None,
            },
        )
        .unwrap()
        .report
        .unwrap()
        .baseline
        .facts
        .failure
        .is_some()
    };
    assert!(!baseline_failed(&[]));
    assert!(!baseline_failed(&["fs.read:/data"]));
    assert!(baseline_failed(&["fs.read:/elsewhere"]));
}

#[test]
fn the_environment_trace_holds_only_the_names_the_capability_may_see() {
    const NAMES: &str =
        include_str!("fixtures/embedded/programs/capability_values/env_names-01.wzi");
    for use_vm in [false, true] {
        let (_, stdout, failure, trace) = simulated(NAMES, WORLD, use_vm);
        assert_eq!(failure, "");
        assert_eq!(stdout, "[\"HOME\"]\n", "vm={use_vm}");
        let listed: Vec<_> = trace
            .iter()
            .filter(|operation| operation.starts_with("env.names"))
            .collect();
        assert_eq!(listed, ["env.names=>[\"HOME\"]"], "vm={use_vm}");
    }
}
