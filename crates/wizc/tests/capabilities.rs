//! The root capability: one unforgeable value, handed to `main` by a launch
//! that was authorized to hand it over.

use wizc::authority::{Allowance, Launch};
use wizc::check::{Checked, MainAbi};
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::runtime::{RuntimeDriver, SimulationDriver};
use wizc::vm;

fn analyzed(source: &str) -> Vec<ModuleData> {
    project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )])
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(ModuleData::unit).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, Checked) {
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0);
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
    let checked = project::check_modules(&modules, 0);
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|d| d.code.to_string()))
        .collect()
}

fn assert_clean(source: &str) {
    let found = codes(source);
    assert!(found.is_empty(), "expected clean, got {found:?}\n{source}");
}

fn assert_code(source: &str, code: &str) {
    let found = codes(source);
    assert!(
        found.iter().any(|c| c == code),
        "expected [{code}], got {found:?}\n{source}"
    );
}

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

// ---- the entry ABI ----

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
        let checked = project::check_modules(&modules, 0);
        assert!(
            checked.main_entry().is_none(),
            "a refused signature keeps its ABI unguessed:\n{source}"
        );
    }
}

// ---- what opacity seals ----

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

// ---- what a launch grants ----

const READS: &str =
    include_str!("fixtures/embedded/programs/capabilities/a_launch_grants_least_authority-01.wzi");

fn granted(source: &str, allow: &[&str], deny_all: bool) -> Result<Vec<String>, Vec<String>> {
    let (_modules, checked) = checked(source);
    let flags: Vec<String> = allow.iter().map(|grant| (*grant).to_string()).collect();
    let allowance =
        Allowance::parse(checked.world(), &flags, deny_all).expect("the flags are effect names");
    match Launch::authorize(&checked, &allowance) {
        Ok(launch) => Ok(launch.root().effects().to_vec()),
        Err(wizc::authority::LaunchRefusal::Withheld(missing)) => Err(missing),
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
    // A namespace on the command line does not leave a namespace in the root:
    // `fs.write` was never checked, so nothing granted it.
    assert_eq!(
        granted(READS, &["fs", "io"], false),
        Ok(exact.clone()),
        "namespace grant"
    );
    assert_eq!(
        granted(READS, &["io", "fs", "io", "fs.read"], false),
        Ok(exact.clone()),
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
fn a_scoped_grant_is_still_refused() {
    let (_modules, checked) = checked(READS);
    let scoped = vec!["net:api.example.com".to_string()];
    assert!(
        matches!(
            Allowance::parse(checked.world(), &scoped, false),
            Err(wizc::authority::AllowanceError::Scoped(_))
        ),
        "narrowing to one target is a capability value, not a flag"
    );
}

// ---- what the backends do with it ----

fn run(source: &str, launch: &Launch, tree_walk: bool) -> (u8, String, String) {
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0);
    let units = units(&modules);
    let mut driver = SimulationDriver::new(wizc::interp::eval::TEST_SEED);
    let outcome = if tree_walk {
        interp::run_main_with_driver(&checked, &units, launch, &mut driver)
    } else {
        vm::run_main_with_driver(&checked, &units, launch, &mut driver)
    };
    (
        outcome.code,
        driver.stdout.clone(),
        outcome.failure.unwrap_or_default(),
    )
}

#[test]
fn both_backends_transport_the_same_root() {
    let (_modules, program) = checked(CARRIED);
    let launch = Launch::unflagged(&program);
    let walked = run(CARRIED, &launch, true);
    let compiled = run(CARRIED, &launch, false);
    assert_eq!(walked, compiled);
    assert_eq!(walked.0, 0, "{}", walked.2);
}

// ---- what minting the root is not ----

#[test]
fn minting_the_root_is_not_a_driver_operation() {
    let (_modules, program) = checked(ROOT);
    let launch = Launch::unflagged(&program);
    let modules = analyzed(ROOT);
    let checked = project::check_modules(&modules, 0);
    let units = units(&modules);
    let mut driver = SimulationDriver::new(wizc::interp::eval::TEST_SEED);
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    assert_eq!(outcome.code, 0);
    assert!(
        driver.effect_trace().is_empty(),
        "handing over the root is launch input, not a guest operation: {:?}",
        driver.effect_trace()
    );
}

// ---- what portable bytecode says about it ----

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
