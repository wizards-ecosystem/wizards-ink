use wizc::authority::Launch;
use wizc::execution::ExecutionProfile;
use wizc::interp::{self, RunOutcome};
use wizc::project::{self, ModuleData};
use wizc::runtime::{ScheduleStrategy, SimulationDriver};
use wizc::vm;

#[derive(PartialEq, Eq, Debug)]
struct Observed {
    stdout: String,
    stderr: String,
    outcome: RunOutcome,
}

fn modules(source: &str) -> Vec<ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap()
}

fn agree(source: &'static str, native_body: Option<&'static str>) -> Observed {
    std::thread::spawn(move || {
        let modules = modules(source);
        let checked = project::check_modules(&modules, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked);
        let profile = ExecutionProfile::default();
        let driver = || {
            let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
            driver.strategy = ScheduleStrategy::Fifo;
            driver
        };
        let mut walked = driver();
        let outcome =
            interp::run_main_with_profile(&checked, &units, &launch, &mut walked, profile);
        let walked = Observed {
            stdout: walked.stdout,
            stderr: walked.stderr,
            outcome,
        };
        let mut compiled = driver();
        let outcome = vm::run_main_with_profile(&checked, &units, &launch, &mut compiled, profile);
        let compiled = Observed {
            stdout: compiled.stdout,
            stderr: compiled.stderr,
            outcome,
        };
        assert_eq!(walked, compiled, "tree and VM observations");
        #[cfg(not(target_family = "wasm"))]
        {
            let program = vm::compile(&checked, &units).unwrap();
            let native = wizc::native::NativeProgram::compile(&program).unwrap();
            if let Some(name) = native_body {
                let body = program
                    .bodies()
                    .iter()
                    .position(|body| body.name == name)
                    .map(|index| vm::code::BodyId(index as u32))
                    .expect("the function exists");
                assert!(
                    (0..program.body(body).code.len()).any(|pc| native.supports_region(body, pc)),
                    "{name} has no native region"
                );
            }
            let mut executed = driver();
            wizc::native::reset_transitions();
            let outcome = vm::run_main_on(
                &checked,
                &units,
                &launch,
                &mut executed,
                profile,
                Some(vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            );
            if native_body.is_some() {
                assert!(wizc::native::transitions().region_starts > 0);
            }
            assert_eq!(
                compiled,
                Observed {
                    stdout: executed.stdout,
                    stderr: executed.stderr,
                    outcome,
                },
                "VM and native-enabled observations"
            );
        }
        compiled
    })
    .join()
    .expect("the runtime does not panic the host")
}

fn succeeds(source: &'static str, native_body: Option<&'static str>, expected: &str) {
    let observed = agree(source, native_body);
    assert_eq!(observed.stdout, expected);
    assert!(observed.stderr.is_empty());
    assert_eq!(observed.outcome.code, 0);
}

fn panics(source: &'static str, expected_stdout: &str, message: &str) {
    let observed = agree(source, None);
    assert_eq!(observed.stdout, expected_stdout);
    assert_ne!(observed.outcome.code, 0);
    let failure = observed.outcome.failure.unwrap();
    assert!(failure.contains(message), "{failure}");
}

fn codes(source: &'static str) -> Vec<&'static str> {
    std::thread::spawn(move || {
        let checked = project::check_modules(&modules(source), 0).unwrap();
        checked.module_tables()[0]
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect()
    })
    .join()
    .unwrap()
}

#[test]
fn a_reversed_range_walks_down_from_its_last_value() {
    succeeds(
        include_str!(
            "fixtures/embedded/programs/stride/a_reversed_range_walks_down_from_its_last_value-01.wzi"
        ),
        Some("count"),
        "[4 3 2 1 ]\n[5 4 3 2 1 ]\n[]\n[3 ]\n[]\n[]\n\
         [9223372036854775807 9223372036854775806 9223372036854775805 ]\n\
         [-9223372036854775806 -9223372036854775807 -9223372036854775808 ]\n\
         [-9223372036854775807 -9223372036854775808 ]\n[]\n[-9223372036854775808 ]\n\
         3 2 0 1
10
210100
",
    );
}

#[test]
fn a_stride_is_refused_where_a_range_is_a_window() {
    let sliced = codes(include_str!(
        "fixtures/embedded/programs/stride/a_stride_is_refused_where_a_range_is_a_window-01.wzi"
    ));
    assert!(sliced.contains(&"type-mismatch"), "{sliced:?}");
    let sealed = codes(include_str!(
        "fixtures/embedded/programs/stride/a_stride_is_sealed_outside_the_prelude-01.wzi"
    ));
    assert!(sealed.contains(&"sealed-representation"), "{sealed:?}");
    assert!(sealed.contains(&"unknown-name"), "{sealed:?}");
}

#[test]
fn the_small_library_gaps_close() {
    succeeds(
        include_str!("fixtures/embedded/programs/stride/the_small_library_gaps_close-01.wzi"),
        None,
        "[1, 4, 9, 16] [\"n1\", \"n2\", \"n3\"] []\n\
         1024 -27 1 1 0 1 -1\n\
         4611686018427387904 -9223372036854775808 9223372030926249001\n\
         20 10 40 [30]\n\
         [\"b\"] [\"a\", \"b\"]\n\
         [\"fig\", \"apple\", \"pear\"] []\n",
    );
}

#[test]
fn a_panicking_map_callback_stops_the_walk() {
    panics(
        include_str!(
            "fixtures/embedded/programs/stride/a_panicking_map_callback_stops_the_walk-01.wzi"
        ),
        "visited 1\nvisited 2\n",
        "callback failed at 3",
    );
}

#[test]
fn pow_traps_on_overflow_and_refuses_a_negative_exponent() {
    panics(
        include_str!("fixtures/embedded/programs/stride/pow_traps_on_overflow-01.wzi"),
        "4611686018427387904\n",
        "overflow",
    );
    panics(
        include_str!("fixtures/embedded/programs/stride/pow_refuses_a_negative_exponent-01.wzi"),
        "",
        "pow exponent -1 is negative",
    );
}

#[test]
fn remove_fails_like_indexing_out_of_range() {
    panics(
        include_str!(
            "fixtures/embedded/programs/stride/remove_fails_like_indexing_out_of_range-01.wzi"
        ),
        "2\n",
        "index 2 is out of bounds (length 2)",
    );
}
