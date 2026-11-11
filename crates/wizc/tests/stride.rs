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

fn agree(source: &'static str, native_bodies: &[&'static str]) -> Observed {
    let native_bodies = native_bodies.to_vec();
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
            for name in &native_bodies {
                let body = program
                    .bodies()
                    .iter()
                    .position(|body| body.name == *name)
                    .map(|index| vm::code::BodyId(index as u32))
                    .expect("the function exists");
                let edges: Vec<_> = program
                    .body(body)
                    .code
                    .iter()
                    .enumerate()
                    .filter_map(|(pc, op)| match op {
                        vm::code::Op::Jump(target) if (*target as usize) < pc => {
                            Some((pc, *target as usize))
                        }
                        _ => None,
                    })
                    .collect();
                assert!(!edges.is_empty(), "{name} has no loop back edge");
                for (edge, header) in edges {
                    assert!(
                        native.supports_region(body, header),
                        "{name}: the loop from {header} to its back edge at {edge} is not a native region"
                    );
                }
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
            if !native_bodies.is_empty() {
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

fn succeeds(source: &'static str, native_bodies: &[&'static str], expected: &str) {
    let observed = agree(source, native_bodies);
    assert_eq!(observed.stdout, expected);
    assert!(observed.stderr.is_empty());
    assert_eq!(observed.outcome.code, 0);
}

fn panics(source: &'static str, expected_stdout: &str, message: &str) {
    let observed = agree(source, &[]);
    assert_eq!(observed.stdout, expected_stdout);
    assert_ne!(observed.outcome.code, 0);
    let failure = observed.outcome.failure.unwrap();
    assert!(failure.contains(message), "{failure}");
}

fn diagnostics(source: &'static str) -> Vec<(&'static str, String)> {
    std::thread::spawn(move || {
        let checked = project::check_modules(&modules(source), 0).unwrap();
        checked.module_tables()[0]
            .diagnostics
            .iter()
            .map(|diagnostic| (diagnostic.code, diagnostic.message.clone()))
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
        &["count", "literal_total"],
        "[4 3 2 1 ]\n[5 4 3 2 1 ]\n[]\n[3 ]\n[]\n[]\n\
         [9223372036854775807 9223372036854775806 9223372036854775805 ]\n\
         [9223372036854775806 9223372036854775805 ]\n\
         [-9223372036854775806 -9223372036854775807 -9223372036854775808 ]\n\
         [-9223372036854775807 -9223372036854775808 ]\n[]\n[-9223372036854775808 ]\n\
         3 2 0 1\n\
         [3 2 1 4 3 2 1 ] [9223372036854775806 9223372036854775805 9223372036854775807 \
         9223372036854775806 9223372036854775805 ] [-9223372036854775808 ] []\n\
         3214321 0 9223372036854775807
10
210100
",
    );
}

#[test]
fn a_stride_is_refused_where_a_range_is_a_window() {
    let sliced = diagnostics(include_str!(
        "fixtures/embedded/programs/stride/a_stride_is_refused_where_a_range_is_a_window-01.wzi"
    ));
    assert!(
        sliced.iter().any(|(code, _)| *code == "type-mismatch"),
        "{sliced:?}"
    );
    let sealed = diagnostics(include_str!(
        "fixtures/embedded/programs/stride/a_stride_is_sealed_outside_the_prelude-01.wzi"
    ));
    let sealed_reads: Vec<_> = sealed
        .iter()
        .filter(|(code, _)| *code == "sealed-representation")
        .map(|(_, message)| message.as_str())
        .collect();
    assert_eq!(sealed_reads.len(), 1, "{sealed:?}");
    assert!(
        sealed_reads[0].starts_with("`Stride` has a sealed"),
        "{sealed:?}"
    );
    assert!(
        sealed.contains(&("unknown-name", "cannot find `Stride`".to_string())),
        "{sealed:?}"
    );
}

#[test]
fn the_small_library_gaps_close() {
    succeeds(
        include_str!("fixtures/embedded/programs/stride/the_small_library_gaps_close-01.wzi"),
        &[],
        "[1, 4, 9, 16] [\"n1\", \"n2\", \"n3\"] []\n\
         1024 -27 1 1 0 1 -1\n\
         4611686018427387904 -9223372036854775808 9223372030926249001\n\
         Some(4611686018427387904) None Some(-9223372036854775808) Some(1) Some(-1)\n\
         0 -420491770248316829 9223372036854775807 9223372036854775807 -9223372036854775808 \
         1000000000000000000\n\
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
    panics(
        include_str!(
            "fixtures/embedded/programs/stride/checked_pow_refuses_a_negative_exponent-01.wzi"
        ),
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

#[test]
fn remove_takes_a_list_of_resources() {
    succeeds(
        include_str!("fixtures/embedded/programs/stride/remove_takes_a_list_of_resources-01.wzi"),
        &[],
        "b a d 1\n",
    );
}

#[test]
fn a_local_interface_shadows_a_prelude_type() {
    let shadowed = diagnostics(include_str!(
        "fixtures/embedded/programs/stride/a_local_interface_shadows_a_prelude_type-01.wzi"
    ));
    assert!(
        shadowed
            .iter()
            .any(|(code, _)| *code == "interface-as-type"),
        "{shadowed:?}"
    );
}

#[derive(Clone, Copy)]
enum Engine {
    Tree,
    Vm,
    Native,
}

fn driver_output(source: &str, input: &str, engine: Engine) -> String {
    let source = source.to_owned();
    let input = input.to_owned();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let modules = project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", source).unwrap(),
            ])
            .unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            for table in checked.module_tables() {
                assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
            }
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let launch = Launch::unflagged(&checked);
            let scratch = std::env::temp_dir().join(format!(
                "wizzy-stride-{}-{:?}.txt",
                std::process::id(),
                std::thread::current().id()
            ));
            std::fs::write(&scratch, format!("{input}\n")).unwrap();
            let args = vec!["main.wzi".to_string(), scratch.display().to_string()];
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut production =
                wizc::runtime::ProductionDriver::new(args, 0, &mut stdout, &mut stderr);
            let outcome = match engine {
                Engine::Tree => {
                    interp::run_main_with_driver(&checked, &units, &launch, &mut production)
                }
                Engine::Vm => vm::run_main_with_driver(&checked, &units, &launch, &mut production),
                Engine::Native => {
                    let program = vm::compile(&checked, &units).unwrap();
                    let native = wizc::native::NativeProgram::compile(&program).unwrap();
                    vm::run_main_on(
                        &checked,
                        &units,
                        &launch,
                        &mut production,
                        ExecutionProfile::default(),
                        Some(vm::NativeTier {
                            program: &program,
                            native: &native,
                        }),
                    )
                }
            };
            drop(production);
            let _ = std::fs::remove_file(&scratch);
            assert!(
                outcome.code == 0 && outcome.failure.is_none(),
                "{outcome:?}"
            );
            String::from_utf8(stdout).unwrap()
        })
        .unwrap()
        .join()
        .expect("the runtime does not panic the host")
}

fn drops_its_subtraction(rewritten: &str, original: &str, input: &str, expected: &str) {
    let original = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(original),
    )
    .unwrap();
    let oracle = driver_output(&original, input, Engine::Vm);
    assert_eq!(oracle, expected, "the corpus program");
    for engine in [Engine::Tree, Engine::Vm, Engine::Native] {
        assert_eq!(driver_output(rewritten, input, engine), oracle);
    }
}

#[test]
fn lc10_and_lc238_drop_their_subtraction_on_every_backend() {
    drops_its_subtraction(
        include_str!("fixtures/embedded/programs/stride/lc0010_without_subtraction-01.wzi"),
        "evals/leetcode/comparisons/dynamic-tables/lc0010_regular_expression_matching/main.wzi",
        "0 2 97 97 2 97 42",
        "R 1\n",
    );
    drops_its_subtraction(
        include_str!("fixtures/embedded/programs/stride/lc0238_without_subtraction-01.wzi"),
        "evals/leetcode/comparisons/arrays/lc0238_product_of_array_except_self/main.wzi",
        "0 1 2 3 4",
        "R 24 12 8 6\n",
    );
}
