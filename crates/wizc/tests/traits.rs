//! `Show`, `Eq`, `Ord`, `Hash`, `Transfer`, `Copy`: derived structurally, asked for by bound.

use wizc::project;

const SINK: &str = include_str!("fixtures/embedded/programs/interfaces/sink-01.wzi");

const DRIVER: &str = include_str!("fixtures/embedded/programs/interfaces/driver-01.wzi");

const ERRORS: &str = include_str!(
    "fixtures/embedded/programs/interfaces/a_try_converts_across_modules_and_import_aliases-04.wzi"
);

const SHAPES: &str = include_str!(
    "fixtures/embedded/programs/interfaces/one_conformance_per_pair_per_package_graph-04.wzi"
);

struct BackendOutcome {
    backend: &'static str,
    code: u8,
    failure: Option<String>,
    stdout: String,
    native: Option<wizc::native::NativeTransitions>,
}

fn codes(source: &str) -> Vec<&'static str> {
    codes_in_modules(
        vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()],
        0,
    )
}

fn codes_in_modules(modules: Vec<project::ModuleData>, entry: usize) -> Vec<&'static str> {
    let modules = project::with_prelude(modules).unwrap();
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(
            diagnostics.is_empty(),
            "syntax in {}: {diagnostics:?}",
            module.path
        );
    }
    project::check_modules(&modules, entry)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect()
}

fn clean(source: &str) {
    let found = codes(source);
    assert!(found.is_empty(), "expected clean, got {found:?}\n{source}");
}

fn rejects(source: &str, code: &str) {
    let found = codes(source);
    assert!(
        found.contains(&code),
        "expected [{code}], got {found:?}\n{source}"
    );
}

fn output(source: &str) -> String {
    std::thread::spawn({
        let source = source.to_string();
        move || {
            let modules = project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", source).unwrap(),
            ])
            .unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            for table in checked.module_tables() {
                assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
            }
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let mut output = Vec::new();
            wizc::interp::run_main(
                &checked,
                &units,
                vec!["main".into()],
                wizc::interp::eval::TEST_SEED,
                &mut output,
            )
            .expect("runs");
            String::from_utf8(output).expect("utf-8")
        }
    })
    .join()
    .expect("no panic")
}

/// Loads `main` with the named modules beside it.
fn group(main: &str, modules: &[(&str, &str)]) -> Vec<project::ModuleData> {
    let mut loaded = vec![project::analyze_source("main", "main.wzi", main.to_string()).unwrap()];
    for (name, source) in modules {
        loaded.push(
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap(),
        );
    }
    loaded
}

/// The one answer `main` gives on the tree walker, the VM, and the VM with its native tier.
fn agreed_output(main: &str, modules: &[(&str, &str)]) -> String {
    attributed_output(main, modules).0
}

/// `run_everywhere`, with the transitions the native tier's run counted.
fn attributed_output(
    main: &str,
    modules: &[(&str, &str)],
) -> (String, wizc::native::NativeTransitions) {
    let main = main.to_string();
    let modules: Vec<(String, String)> = modules
        .iter()
        .map(|(name, source)| (name.to_string(), source.to_string()))
        .collect();
    std::thread::spawn(move || {
        let named: Vec<(&str, &str)> = modules
            .iter()
            .map(|(name, source)| (name.as_str(), source.as_str()))
            .collect();
        let loaded = project::with_prelude(group(&main, &named)).unwrap();
        let checked = project::check_modules(&loaded, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
        let mut walked = Vec::new();
        wizc::interp::run_main(
            &checked,
            &units,
            vec!["main".into()],
            wizc::interp::eval::TEST_SEED,
            &mut walked,
        )
        .expect("the tree walker runs it");
        let mut compiled = Vec::new();
        wizc::vm::run_main(
            &checked,
            &units,
            vec!["main".into()],
            wizc::interp::eval::TEST_SEED,
            &mut compiled,
        )
        .expect("the VM runs it");
        assert_eq!(walked, compiled, "the tree walker and the VM agree");
        let program = wizc::vm::compile(&checked, &units).expect("the program compiles");
        let native = wizc::native::NativeProgram::compile(&program).expect("it lowers natively");
        let launch = wizc::authority::Launch::unflagged(&checked);
        let mut driver = wizc::runtime::SimulationDriver::new(wizc::interp::eval::TEST_SEED);
        driver.strategy = wizc::runtime::ScheduleStrategy::Fifo;
        wizc::native::reset_transitions();
        let outcome = wizc::vm::run_main_on(
            &checked,
            &units,
            &launch,
            &mut driver,
            wizc::execution::ExecutionProfile::default(),
            Some(wizc::vm::NativeTier {
                program: &program,
                native: &native,
            }),
        );
        let transitions = wizc::native::transitions();
        assert_eq!((outcome.code, outcome.failure), (0, None));
        let walked = String::from_utf8(walked).expect("utf-8");
        assert_eq!(driver.stdout, walked, "the native tier agrees");
        (walked, transitions)
    })
    .join()
    .expect("no panic")
}

/// The diagnostics `main` draws with the named modules beside it, each module's in order.
fn refusals(main: &str, modules: &[(&str, &str)]) -> Vec<(&'static str, String)> {
    let loaded = project::with_prelude(group(main, modules)).unwrap();
    let checked = project::check_modules(&loaded, 0).unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .map(|diagnostic| (diagnostic.code, diagnostic.message.clone()))
        .collect()
}

/// One refusal, with its code and a phrase of its message.
fn refused_once(main: &str, modules: &[(&str, &str)], code: &str, says: &str) {
    let found = refusals(main, modules);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, code, "{found:?}");
    assert!(found[0].1.contains(says), "{}", found[0].1);
}

fn tests_pass_everywhere(main: &str) {
    let main = main.to_string();
    std::thread::spawn(move || {
        let loaded = project::with_prelude(group(&main, &[])).unwrap();
        let checked = project::check_modules(&loaded, 0).unwrap();
        let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
        let walked = wizc::interp::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
            .expect("the tree walker runs the tests");
        let compiled = wizc::vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
            .expect("the VM runs the tests");
        for outcome in [walked, compiled] {
            assert!(!outcome.tests.is_empty());
            for test in outcome.tests {
                assert_eq!(test.failure, None, "{}", test.name);
            }
        }
    })
    .join()
    .expect("no panic");
}

/// Every diagnostic of a single-module program: syntax, lowering and checking alike.
fn all_refusals(main: &str) -> Vec<(&'static str, String)> {
    let module = project::analyze_source("main", "main.wzi", main.to_string()).unwrap();
    let mut found: Vec<_> = module
        .syntax_diagnostics()
        .into_iter()
        .map(|diagnostic| (diagnostic.code, diagnostic.message))
        .collect();
    found.extend(refusals(main, &[]));
    found
}

/// The exit code, failure and output of `source` on every backend, each run under `profile`.
fn outcomes_everywhere(
    source: &'static str,
    profile: wizc::execution::ExecutionProfile,
) -> Vec<BackendOutcome> {
    std::thread::spawn(move || {
        let loaded = project::with_prelude(group(source, &[])).unwrap();
        let checked = project::check_modules(&loaded, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
        let launch = wizc::authority::Launch::unflagged(&checked);
        let program = wizc::vm::compile(&checked, &units).expect("the program compiles");
        let native = wizc::native::NativeProgram::compile(&program).expect("it lowers natively");
        let complete_bodies: Vec<_> = program
            .bodies()
            .iter()
            .enumerate()
            .filter(|(index, body)| {
                body.module == checked.entry()
                    && native.supports(wizc::vm::code::BodyId(*index as u32))
            })
            .map(|(_, body)| body.name.as_str())
            .collect();
        eprintln!("native whole-body candidates: {complete_bodies:?}");
        let mut outcomes = Vec::new();
        for backend in ["tree walker", "VM", "native tier"] {
            wizc::native::reset_transitions();
            let mut driver = wizc::runtime::SimulationDriver::with_profile(
                wizc::interp::eval::TEST_SEED,
                profile,
            );
            driver.strategy = wizc::runtime::ScheduleStrategy::Fifo;
            let outcome = match backend {
                "tree walker" => wizc::interp::run_main_with_profile(
                    &checked,
                    &units,
                    &launch,
                    &mut driver,
                    profile,
                ),
                "VM" => {
                    wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
                }
                _ => wizc::vm::run_main_on(
                    &checked,
                    &units,
                    &launch,
                    &mut driver,
                    profile,
                    Some(wizc::vm::NativeTier {
                        program: &program,
                        native: &native,
                    }),
                ),
            };
            let native = (backend == "native tier").then(wizc::native::transitions);
            outcomes.push(BackendOutcome {
                backend,
                code: outcome.code,
                failure: outcome.failure,
                stdout: driver.stdout,
                native,
            });
        }
        outcomes
    })
    .join()
    .expect("no panic")
}

/// The checks the converting-`try` programs share, whose cleanup records into a channel the tree walker refuses.
fn conversion_outcomes(source: &'static str, code: u8, stdout: &str) -> Vec<BackendOutcome> {
    let outcomes = outcomes_everywhere(source, wizc::execution::ExecutionProfile::default());
    for outcome in &outcomes {
        let backend = outcome.backend;
        if backend == "tree walker" {
            assert_eq!(
                (outcome.code, outcome.stdout.as_str()),
                (1, ""),
                "{backend}"
            );
            assert!(
                outcome
                    .failure
                    .as_deref()
                    .unwrap()
                    .starts_with(&format!("panic: {}\n", wizc::interp::VM_ONLY)),
                "{backend}: {:?}",
                outcome.failure
            );
            continue;
        }
        assert_eq!(outcome.code, code, "{backend}: {:?}", outcome.failure);
        assert_eq!(outcome.stdout, stdout, "{backend}");
        if let Some(native) = &outcome.native {
            eprintln!("{backend}: {native:?}");
        }
    }
    outcomes
}

fn messages(source: &str) -> Vec<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    project::check_modules(&modules, 0).unwrap().module_tables()[0]
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
        .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
        .collect()
}

#[test]
fn interpolation_needs_a_text_form() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/interpolation_needs_a_text_form-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/interpolation_needs_a_text_form-02.wzi"),
        "not-displayable",
    );
    // A struct is only showable if every field is.
    rejects(
        include_str!("fixtures/embedded/programs/traits/interpolation_needs_a_text_form-03.wzi"),
        "not-displayable",
    );
}

#[test]
fn a_generic_needs_a_show_bound_to_interpolate() {
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-01.wzi"
        ),
        "not-displayable",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-02.wzi"
    ));
}

#[test]
fn equality_is_structural_and_derived() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/equality_is_structural_and_derived-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/equality_is_structural_and_derived-02.wzi"),
        "missing-bound",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/equality_is_structural_and_derived-03.wzi"),
        "missing-bound",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/equality_is_structural_and_derived-04.wzi"
    ));
}

#[test]
fn an_ord_bound_induces_eq() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/an_ord_bound_induces_eq-01.wzi"
    ));
}

#[test]
fn ordering_covers_every_structural_type() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-01.wzi"
    ));
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-02.wzi"
        ),
        "missing-bound",
    );
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-03.wzi"
        ),
        "missing-bound",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/ordering_covers_every_structural_type-04.wzi"
    ));
}

#[test]
fn sort_needs_an_order_and_gets_one() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-01.wzi"
        )),
        "[1, 2, 3]\n"
    );
    // Structs sort field by field, enums by variant then payload.
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-02.wzi"
        )),
        "[P(x: 1, y: 2), P(x: 1, y: 9), P(x: 2, y: 1)]\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-03.wzi"
        )),
        "[Some(1), Some(2), None]\n"
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/sort_needs_an_order_and_gets_one-04.wzi"),
        "missing-bound",
    );
}

/// Numeric order ties the signed zeros; stable sort preserves their Show representations.
#[test]
fn floats_sort_stably_by_numeric_order() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/floats_sort_stably_by_numeric_order-01.wzi"
        )),
        "[-1.0, 0.0, -0.0, 1.0]\n"
    );
}

#[test]
fn desc_traits_follow_the_payload() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/desc_traits_follow_the_payload-01.wzi"
    ));
    rejects(
        include_str!("fixtures/embedded/programs/traits/desc_traits_follow_the_payload-02.wzi"),
        "map-key-type",
    );
}

#[test]
fn any_hashable_type_is_a_map_key() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/any_hashable_type_is_a_map_key-01.wzi"
        )),
        "6\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/any_hashable_type_is_a_map_key-02.wzi"
        )),
        "here\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/any_hashable_type_is_a_map_key-03.wzi"
        )),
        "7\n"
    );
}

#[test]
fn a_float_can_never_be_a_map_key() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_float_can_never_be_a_map_key-01.wzi"),
        "map-key-type",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_float_can_never_be_a_map_key-02.wzi"),
        "map-key-type",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_float_can_never_be_a_map_key-03.wzi"),
        "map-key-type",
    );
}

#[test]
fn a_generic_key_needs_a_hash_bound() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/a_generic_key_needs_a_hash_bound-01.wzi"),
        "map-key-type",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/a_generic_key_needs_a_hash_bound-02.wzi"
    ));
}

/// The rule a map's `==` already follows.
#[test]
fn map_keys_ignore_insertion_order() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/traits/map_keys_ignore_insertion_order-01.wzi"
        )),
        "same\n"
    );
}

#[test]
fn a_bound_is_checked_where_the_generic_is_used() {
    let ordered = include_str!(
        "fixtures/embedded/programs/traits/a_bound_is_checked_where_the_generic_is_used-01.wzi"
    );
    clean(&format!(
        "{ordered}\nfn f(xs: List<Int>) -> Int {{\n    largest(xs, 0)\n}}\n"
    ));
    rejects(
        &format!(
            "{ordered}\nfn f(ms: List<Map<String, Int>>, empty: Map<String, Int>) -> Map<String, Int> {{\n    largest(ms, empty)\n}}\n"
        ),
        "missing-bound",
    );
}

#[test]
fn generic_parameters_say_whether_they_take_a_resource() {
    let diagnostics = |source: &str| {
        let loaded = project::with_prelude(group(source, &[])).unwrap();
        project::check_modules(&loaded, 0).unwrap().module_tables()[0]
            .diagnostics
            .clone()
    };
    let wrapped = diagnostics(include_str!(
        "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-01.wzi"
    ));
    let [refusal] = wrapped.as_slice() else {
        panic!("one refusal: {wrapped:?}")
    };
    assert_eq!(refusal.code, "copyable-type-argument");
    assert_eq!(
        refusal.message,
        "`wrap` takes copyable values, and `Handle` is a resource"
    );
    assert_eq!(
        refusal.fixits[0].message,
        "if `wrap` uses each value exactly once, its author can write `<resource T>`"
    );

    let bounded = include_str!(
        "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-02.wzi"
    );
    let [refusal] = diagnostics(bounded).try_into().unwrap();
    assert_eq!(refusal.code, "copy-bound");
    let fixed = wizc::diagnostics::apply(bounded, &refusal.fixits[0].edits)
        .unwrap()
        .unwrap();
    assert!(fixed.starts_with("fn twice<T: Show>(x: T)"), "{fixed}");
    clean(&fixed);

    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-03.wzi"
        )),
        ["resource-with-copy-bound", "resource-type-parameter"]
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-05.wzi"
        )),
        ["linear-slice"]
    );
    for close in [
        include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-07.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-09.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-10.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-11.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-14.wzi"
        ),
    ] {
        assert_eq!(codes(close), ["close-signature"], "{close}");
    }
    let bounded = diagnostics(include_str!(
        "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-08.wzi"
    ));
    let [refusal] = bounded.as_slice() else {
        panic!("one refusal: {bounded:?}")
    };
    assert_eq!(refusal.code, "close-signature");
    assert_eq!(
        refusal.fixits[0].message,
        "write `fn close<T: Eq>(value: Box<T>)`"
    );
    let concrete = include_str!(
        "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-13.wzi"
    );
    let [refusal] = diagnostics(concrete).try_into().unwrap();
    assert_eq!(
        refusal.fixits[0].message,
        "write `fn close<T: Eq>(value: Box<T>)`"
    );
    clean(&concrete.replace("fn close(b: Box<Int>)", "fn close<T: Eq>(b: Box<T>)"));
    let beside = include_str!(
        "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-12.wzi"
    );
    let mut codes_beside = codes(beside);
    codes_beside.sort_unstable();
    assert_eq!(codes_beside, ["copyable-type-argument", "missing-bound"]);
    assert_eq!(
        codes(&beside.replace(
            "both(File(fd: 1), File(fd: 2))",
            "both<File, Int>(File(fd: 1), 2)"
        )),
        ["missing-bound"]
    );
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/traits/generic_parameters_say_whether_they_take_a_resource-04.wzi"
            ),
            &[]
        ),
        "4\n"
    );
}

#[test]
fn a_bound_flows_through_a_generic_struct() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/a_bound_flows_through_a_generic_struct-01.wzi"
    ));
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/a_bound_flows_through_a_generic_struct-02.wzi"
        ),
        "missing-bound",
    );
}

#[test]
fn signature_trait_checks_ignore_declaration_order() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/traits/signature_trait_checks_ignore_declaration_order-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/signature_trait_checks_ignore_declaration_order-02.wzi"
        ),
    ] {
        assert_eq!(
            codes(source),
            vec!["map-key-type", "set-element-type", "missing-bound"]
        );
    }
}

#[test]
fn signature_trait_checks_see_imported_nominal_bodies_in_either_module_order() {
    const MAIN: &str = include_str!(
        "fixtures/embedded/programs/traits/signature_trait_checks_see_imported_nominal_bodies_in_either_module_order-01.wzi"
    );
    const KEYS: &str = include_str!(
        "fixtures/embedded/programs/traits/signature_trait_checks_see_imported_nominal_bodies_in_either_module_order-02.wzi"
    );

    for keys_first in [false, true] {
        let main = project::analyze_source("main", "main.wzi", MAIN.to_string()).unwrap();
        let keys = project::analyze_source("keys", "keys.wzi", KEYS.to_string()).unwrap();
        let (modules, entry) = if keys_first {
            (vec![keys, main], 1)
        } else {
            (vec![main, keys], 0)
        };
        assert_eq!(
            codes_in_modules(modules, entry),
            vec!["map-key-type", "set-element-type", "missing-bound"]
        );
    }
}

#[test]
fn recursive_derivation_tracks_transformed_arguments_without_expanding_them() {
    rejects(
        include_str!(
            "fixtures/embedded/programs/traits/recursive_derivation_tracks_transformed_arguments_without_expanding_them-01.wzi"
        ),
        "map-key-type",
    );
    clean(include_str!(
        "fixtures/embedded/programs/traits/recursive_derivation_tracks_transformed_arguments_without_expanding_them-02.wzi"
    ));
}

#[test]
fn data_is_not_a_source_bound() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/data_is_not_a_source_bound-01.wzi"),
        "unknown-trait",
    );
    rejects(
        include_str!("fixtures/embedded/programs/traits/data_is_not_a_source_bound-02.wzi"),
        "missing-bound",
    );
}

#[test]
fn pure_recursive_data_can_cross_identity_boundaries() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/pure_recursive_data_can_cross_identity_boundaries-01.wzi"
    ));
}

#[test]
fn identity_owned_payloads_reject_transitive_identities() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/traits/identity_owned_payloads_reject_transitive_identities-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/identity_owned_payloads_reject_transitive_identities-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/identity_owned_payloads_reject_transitive_identities-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/identity_owned_payloads_reject_transitive_identities-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/traits/identity_owned_payloads_reject_transitive_identities-05.wzi"
        ),
    ] {
        assert_eq!(codes(source), vec!["missing-bound"], "{source}");
    }
}

#[test]
fn identities_can_still_live_in_ordinary_value_collections() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/identities_can_still_live_in_ordinary_value_collections-01.wzi"
    ));
}

#[test]
fn an_unknown_trait_name_is_an_error() {
    rejects(
        include_str!("fixtures/embedded/programs/traits/an_unknown_trait_name_is_an_error-01.wzi"),
        "unknown-trait",
    );
}

/// `interface` and `conform` are keywords, and using either as a name says which record took the word.
#[test]
fn a_reserved_spelling_names_its_record() {
    for source in [
        include_str!(
            "fixtures/embedded/syntax-errors/interfaces/a_reserved_spelling_names_its_record-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/interfaces/a_reserved_spelling_names_its_record-02.wzi"
        ),
    ] {
        let parsed = wizc::syntax::parse(source).expect("the parser never panics");
        assert!(!parsed.diagnostics.is_empty(), "{source}");
        for diagnostic in &parsed.diagnostics {
            assert_eq!(diagnostic.code, "keyword-name", "{source}");
            assert!(
                diagnostic.message.contains("ADR-0133"),
                "{}",
                diagnostic.message
            );
        }
    }
}

#[test]
fn trait_and_impl_point_at_interfaces() {
    for (source, keyword) in [
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/one_mistake_is_reported_once-01.wzi"
            ),
            "interface",
        ),
        (
            include_str!(
                "fixtures/embedded/syntax-errors/resilience/one_mistake_is_reported_once-02.wzi"
            ),
            "conform",
        ),
    ] {
        let parsed = wizc::syntax::parse(source).expect("the parser never panics");
        let refusal = parsed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "no-user-traits")
            .expect("a `trait` or `impl` item is refused");
        assert!(
            refusal.message.contains(&format!("`{keyword}`")),
            "{}",
            refusal.message
        );
    }
}

/// No explanation still says a declaration is refused.
#[test]
fn every_interface_code_is_explained() {
    for code in [
        "no-user-traits",
        "requirement-body",
        "expected-requirement",
        "expected-implementation",
        "pub-conformance",
        "requirement-receiver",
        "generic-requirement",
        "requirement-default",
        "reserved-interface-name",
        "interface-as-type",
        "not-an-interface",
        "conformance-target",
        "missing-requirement",
        "unknown-requirement",
        "duplicate-implementation",
        "requirement-mismatch",
        "ceiling-exceeded",
        "duplicate-conformance",
        "foreign-conformance",
        "missing-conversion",
        "ambiguous-conversion",
        "interface-bound-place",
        "bounded-fn-value",
        "bounded-close",
    ] {
        let explanation = wizc::explain::explain(code).expect("an explanation");
        assert!(!explanation.contains("unchecked-interface"), "{code}");
    }
    assert!(wizc::explain::explain("unchecked-interface").is_none());
    assert!(wizc::explain::explain("unexecuted-bound").is_none());
}

/// The first runs because its call through a bound sits in a closure.
#[test]
fn the_formatter_programs_check_and_run() {
    clean(include_str!(
        "fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi"
    ));
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
            ),
            &[]
        ),
        "(1, 2)\n"
    );
}

#[test]
fn a_raw_float_conforms_like_any_built_in_type() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_raw_float_conforms_like_any_built_in_type-01.wzi"
            ),
            &[]
        ),
        "f32\nf64\nf32\nf64\nfloat\n"
    );
}

/// A standard type conformed to the prelude's interface belongs to neither, and is refused.
#[test]
fn a_conformance_lives_with_the_type_or_the_interface() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_conformance_lives_with_the_type_or_the_interface-01.wzi"
            ),
            &[]
        ),
        "(1, 2)\n#7\n3 items\n(3, 4)\n"
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/interfaces/a_conformance_lives_with_the_type_or_the_interface-02.wzi"
        )),
        ["foreign-conformance"]
    );
}

/// A function with a requirement's shape and no conformance does not make its type conform.
#[test]
fn a_serializer_and_decoder_conform_explicitly() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi"
            ),
            &[]
        ),
        "3,4\n[1;2;3]\n[3,4;5,6]\ndecoded (3, 4)\ntwo fields expected in `7`\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-02.wzi"
        ),
        &[],
        "missing-bound",
        "no conformance of `Point` to `Serialize` holds",
    );
    // The derived codecs answer the same program through `std.json`, keeping each optional layer apart ([ADR-0159]).
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-03.wzi"
            ),
            &[]
        ),
        concat!(
            "{\"x\":3,\"y\":4}\n",
            "[{\"x\":3,\"y\":4},{\"x\":5,\"y\":6}]\n",
            "decoded (3, 4)\n",
            "null\n",
            "{\"Some\":null}\n",
            "{\"Some\":1}\n",
            "true\n",
            "expected Point, found Int\n",
        )
    );
}

/// Compares a derived codec's output with a handwritten document, then reads it back to the same value ([ADR-0159]).
#[test]
fn a_derived_codec_writes_one_encoding_and_reads_it_back() {
    let output = agreed_output(
        include_str!(
            "fixtures/embedded/programs/json/a_derived_codec_writes_one_encoding_and_reads_it_back-01.wzi"
        ),
        &[],
    );
    let expected = [
        r#"user: {"id":7,"user_name":"Ada","email":null,"roles":[{"Admin":null},{"Member":{"team_name":"core"}},{"Guest":3},{"Pair":[1,true]}]}"#,
        r#"team: {"users":[{"id":7,"user_name":"Ada","email":"ada@example.org","roles":[]}]}"#,
        r#"tree: {"value":"root","children":[{"value":"leaf","children":[]}]}"#,
        r#"low: {"small":-128,"tiny":0,"word":0,"count":-9223372036854775808,"wide":-170141183460469231731687303715884105728,"widest":0}"#,
        r#"high: {"small":127,"tiny":255,"word":4294967295,"count":9223372036854775807,"wide":170141183460469231731687303715884105727,"widest":340282366920938463463374607431768211455}"#,
        r#"unset: {"one":null,"two":null,"three":null}"#,
        r#"inner: {"one":null,"two":{"Some":null},"three":{"Some":{"Some":null}}}"#,
        r#"set: {"one":1,"two":{"Some":2},"three":{"Some":{"Some":3}}}"#,
        "none: null",
        r#"some none: {"Some":null}"#,
        r#"some one: {"Some":1}"#,
        r#"sample: {"celsius":-0.0,"labels":{"b":[1,2],"a":[]}}"#,
        "floats: [0.5,1e21,5e-324]",
        r#"bytes: {"header":[0,137,255]}"#,
        r#"text: "quote \" slash \\ line \n tab \t bell \u0007 accent é""#,
    ];
    assert_eq!(output.lines().collect::<Vec<_>>(), expected);
}

/// A path for a value, a line and column for malformed text; unknown fields are ignored, a missing optional is `None`.
#[test]
fn a_document_that_does_not_fit_is_refused_at_its_path() {
    let output = agreed_output(
        include_str!(
            "fixtures/embedded/programs/json/a_document_that_does_not_fit_is_refused_at_its_path-01.wzi"
        ),
        &[],
    );
    let expected = [
        r#"unknown fields: User(id: 1, name: "a", email: None, roles: [])"#,
        "mismatch: users[1].user_name: expected String, found Int",
        "missing: id: missing",
        "overflow: tiny: 256 does not fit in Uint8",
        "wide overflow: wide: 170141183460469231731687303715884105728 does not fit in Int128",
        "negative unsigned: word: -1 does not fit in Uint32",
        "fraction: tiny: expected Uint8, found 1.5",
        "whole exponents: Limits(small: -128, tiny: 255, word: 1000, count: 0, wide: 1, widest: 340282366920938463463374607431768211455)",
        "malformed tag: two: expected null or a one-key object `Some`, found object",
        "untagged inner: two: expected null or a one-key object `Some`, found Int",
        "missing optionals: Layers(one: None, two: None, three: None)",
        "unknown variant: roles[0]: `Owner` is not a variant of Role",
        "short payload: roles[0].Pair: expected an array of 2, found array",
        "two keys: roles[0]: expected a one-key object naming a Role variant, found object",
        "unit payload: roles[0].Admin: expected null, found Int",
        "labeled payload: roles[0].Member.team_name: missing",
        "trailing comma: line 1, column 4: unexpected `]` where a value belongs",
        "unfinished: line 1, column 6: the document ends inside an array",
        "after the document: line 1, column 5: unexpected `x` after the document",
        "on the second line: line 2, column 3: unexpected `@` where a value belongs",
        "repeated key: line 1, column 10: the key `a` appears twice in one object",
        "escapes: é😀 /",
        "bad escape: line 1, column 3: `\\q` is not an escape",
        "lone surrogate: line 1, column 8: a surrogate escape must be a high one followed by a low one",
        "raw control: line 1, column 3: a control character must be escaped inside a string",
        "leading zero: line 1, column 3: expected `,` or `]` in an array",
        "deep: line 1, column 514: the document nests deeper than 512 levels",
        "float range: 1e400 does not fit in Float",
        "float: -0.0025",
        "bytes: Packet(header: Bytes[01 02 03])",
        "byte range: header[1]: 256 does not fit in Uint8",
        "byte element: header[1]: expected Uint8, found String",
    ];
    assert_eq!(output.lines().collect::<Vec<_>>(), expected);
}

/// No program writes a `Json` conformance, external names are plain and distinct, only `std.json` calls the requirements.
#[test]
fn a_part_without_an_encoding_is_named() {
    let refusals = [
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-01.wzi"
            ),
            "missing-bound",
            "but `App.run` is a function, which has no JSON encoding",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-02.wzi"
            ),
            "missing-bound",
            "but `Reading.celsius` is a raw float, which has no JSON encoding until it is converted to a finite `Float`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-03.wzi"
            ),
            "missing-bound",
            "but the payload of `Shape.Line` is a tuple",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-04.wzi"
            ),
            "missing-bound",
            "but `Index.pages` has keys that are not `String`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-05.wzi"
            ),
            "missing-bound",
            "but `Conn` is a resource, which is not data and has no JSON encoding",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-06.wzi"
            ),
            "missing-bound",
            "but `Mailbox.inbox` is a channel, which has no JSON encoding",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-07.wzi"
            ),
            "missing-bound",
            "but `T` is a type parameter without a `Json` bound",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-08.wzi"
            ),
            "derived-conformance",
            "`Point` cannot be conformed to `Json` by hand",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-09.wzi"
            ),
            "duplicate-external-name",
            "`name` and `id` would both be written as `id`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-10.wzi"
            ),
            "duplicate-external-name",
            "`x` and `y` would both be written as `at`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-11.wzi"
            ),
            "external-name",
            "an external name is not empty",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-12.wzi"
            ),
            "unknown-name",
            "cannot find `emits_null`",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-13.wzi"
            ),
            "missing-bound",
            "but `fn() -> Int` is a function, which has no JSON encoding",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-14.wzi"
            ),
            "missing-bound",
            "but `Handler.run` is a function, which has no JSON encoding",
        ),
    ];
    let geometry =
        include_str!("fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-16.wzi");
    let found = self::refusals(
        include_str!("fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-15.wzi"),
        &[("geometry", geometry)],
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "missing-bound");
    assert!(
        found[0]
            .1
            .contains("`Point` is declared in module `geometry`, which does not import `std.json`"),
        "{}",
        found[0].1
    );
    for (program, code, says) in refusals {
        let found = all_refusals(program);
        assert_eq!(found.len(), 1, "{found:?}\n{program}");
        assert_eq!(found[0].0, code, "{found:?}");
        assert!(found[0].1.contains(says), "{}", found[0].1);
    }
}

/// Without the import a module lowers no codec source and pays exactly its own bill.
#[test]
fn a_program_without_std_json_derives_nothing() {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};
    let analyze = |source: &str| {
        let request = CompilerRequest::new(CompilerProfile::default());
        let module = project::analyze_source_with_request(
            &request,
            &wizc::RootDatabase::default(),
            "main",
            "main.wzi",
            source.to_string(),
        )
        .unwrap();
        (module, request.usage())
    };
    let (_, empty_bill) = analyze("");
    let (plain, bill) = analyze(include_str!(
        "fixtures/embedded/programs/json/a_program_without_std_json_derives_nothing-01.wzi"
    ));
    assert!(plain.ast().derived.is_none());
    assert_eq!(
        (
            bill.work - empty_bill.work,
            bill.storage - empty_bill.storage
        ),
        (6_983, 81_647)
    );
    let (importing, importing_bill) = analyze(include_str!(
        "fixtures/embedded/programs/json/a_program_without_std_json_derives_nothing-02.wzi"
    ));
    assert!(importing.ast().derived.is_some());
    assert!(importing_bill.work > bill.work);

    let derived = |module: project::ModuleData| {
        let loaded = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&loaded, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        checked
            .world()
            .conformances
            .iter()
            .filter(|info| info.derived)
            .count()
    };
    assert_eq!(derived(plain), 0);
    assert_eq!(derived(importing), 2);
}

/// One sink prints, one keeps lines without authority, and one that writes files is refused at its conformance.
#[test]
fn a_logger_sink_keeps_its_authority_ceiling() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_logger_sink_keeps_its_authority_ceiling-01.wzi"
            ),
            &[("sink", SINK)]
        ),
        "> started\n> stopped\nkept, quiet\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_logger_sink_keeps_its_authority_ceiling-02.wzi"
        ),
        &[("sink", SINK)],
        "ceiling-exceeded",
        "`write` uses fs.write, outside the ceiling `Sink.write` declares",
    );
}

/// Each driver changes the caller's through `inout`; a substitute must have the requirement's signature exactly.
#[test]
fn a_database_driver_is_swapped_by_conformance() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_database_driver_is_swapped_by_conformance-01.wzi"
            ),
            &[("driver", DRIVER)]
        ),
        "execute create users\nexecute create posts\napplied 2\napplied 2\nrejected drop users\n2 2\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_database_driver_is_swapped_by_conformance-02.wzi"
        ),
        &[("driver", DRIVER)],
        "requirement-mismatch",
        "returns `Result<Int, DbError>`",
    );
}

/// A program's own `Iterator` wins, and one whose `next` cannot advance its caller's state is refused.
#[test]
fn an_iterator_is_a_conformance_not_a_privilege() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-03.wzi"
        ),
    ] {
        assert_eq!(
            agreed_output(source, &[]),
            "10 0\niterators are conformances 0\n"
        );
    }
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-02.wzi"
        ),
        &[],
        "requirement-mismatch",
        "its parameter `counter` is `inout` in only one of them",
    );
}

/// A conversion exercising authority is refused because the requirement has no `uses` clause; an `Ok` never reaches it.
#[test]
fn an_error_converts_through_the_prelude_interface() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi"
            ),
            &[]
        ),
        "started 8084\nmissing setting `host`\n`four` is not a number\n\
         a count must be a whole number\nstarted 8080\n`x` is not a number\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-02.wzi"
        ),
        &[],
        "ceiling-exceeded",
        "`ConvertsTo.convert` has no `uses` clause, so it admits none",
    );
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-03.wzi"
            ),
            &[]
        ),
        "Ok(3) Ok(3) Err(Bad)\n"
    );
}

/// Without a conformance `try` is `missing-conversion`; with two it is `ambiguous-conversion`, naming both.
#[test]
fn a_try_converts_across_modules_and_import_aliases() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_try_converts_across_modules_and_import_aliases-01.wzi"
            ),
            &[("errors", ERRORS)]
        ),
        "the settings file cannot be read\nline 1 is never closed\n6 characters\n"
    );
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_try_converts_across_modules_and_import_aliases-02.wzi"
        ),
        &[("errors", ERRORS)],
    );
    let codes: Vec<_> = found.iter().map(|(code, _)| *code).collect();
    assert_eq!(
        codes,
        [
            "foreign-conformance",
            "foreign-conformance",
            "missing-conversion"
        ]
    );
    assert!(
        found[0]
            .1
            .contains("neither `Error` nor `ConvertsTo<String>`")
    );
    assert!(found[1].1.contains("`ConvertsTo<List<AppError>>`"));
    assert_eq!(
        found[2].1,
        "`try` propagates a `ParseError` out of a function whose error type is `AppError`, and \
         `ParseError` does not conform to `ConvertsTo<AppError>`: declare `conform ParseError \
         to ConvertsTo<AppError>`, or handle the error here"
    );
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_try_converts_across_modules_and_import_aliases-03.wzi"
        ),
        &[(
            "errors",
            include_str!(
                "fixtures/embedded/programs/interfaces/a_try_converts_across_modules_and_import_aliases-05.wzi"
            ),
        )],
    );
    let codes: Vec<_> = found.iter().map(|(code, _)| *code).collect();
    assert_eq!(codes, ["duplicate-conformance", "ambiguous-conversion"]);
    assert_eq!(
        found[1].1,
        "`try` could convert this error through two conformances, `ParseError` to \
         `ConvertsTo<AppError>` in module `main` and `ParseError` to `ConvertsTo<AppError>` in \
         module `errors`: a type converts into another through one conformance, so remove one \
         of them"
    );
}

/// A layer that keeps the handler it was lent is refused.
#[test]
fn http_middleware_composes_through_an_interface() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/http_middleware_composes_through_an_interface-01.wzi"
            ),
            &[]
        ),
        "-> /home\n<- 200\n200 page /home\n-> /admin\n<- 401\n401 denied\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/http_middleware_composes_through_an_interface-02.wzi"
        ),
        &[],
        "requirement-mismatch",
        "its parameter `next` is a function the requirement lends for the call",
    );
}

/// A requirement lends only a parameter it types as a function, so an implementation is held to no other lending.
#[test]
fn a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it-01.wzi"
            ),
            &[]
        ),
        "3\n"
    );
}

/// A mock must supply the requirement by its name.
#[test]
fn a_mock_conforms_beside_the_real_implementation() {
    let source = include_str!(
        "fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi"
    );
    assert_eq!(
        agreed_output(source, &[]),
        "smtp mail.example: ada: welcome\n1 sent\n2 recorded\nada: welcome; lin: welcome\n"
    );
    tests_pass_everywhere(source);
    assert_eq!(
        refusals(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-02.wzi"
            ),
            &[]
        ),
        [
            ("unknown-requirement", "`Mailer` has no requirement `record`: a `conform` block holds only the functions its interface requires, and a helper goes at the top level of the module".to_string()),
            ("missing-requirement", "this conformance supplies no `send`, which `Mailer` requires: write it in the block with the requirement's signature, `Self` read as the conforming type".to_string())
        ]
    );
}

#[test]
fn a_conditional_generic_conformance_needs_its_bound() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi"
            ),
            &[]
        ),
        "<(1, 2) (3, 4)>\n<#1 #2>, <#3 #4>\n<<(1, 2) (1, 2)> <(1, 2) (1, 2)>>\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-02.wzi"
        ),
        &[],
        "missing-bound",
        "`Label` must conform to `Describe` here",
    );
}

/// Every crucible enters the native tier and nearly every region falls back, so a moved pin means the tier moved.
#[test]
fn interface_crucibles_attribute_their_backends() {
    let counts = |source: &str, modules: &[(&str, &str)]| {
        let (_, transitions) = attributed_output(source, modules);
        (transitions.region_starts, transitions.vm_fallbacks)
    };
    for (name, found, expected) in [
        (
            "serializer",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi"
                ),
                &[],
            ),
            (32, 32),
        ),
        (
            "derived serializer",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-03.wzi"
                ),
                &[],
            ),
            (1134, 1126),
        ),
        (
            "logger sink",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/a_logger_sink_keeps_its_authority_ceiling-01.wzi"
                ),
                &[("sink", SINK)],
            ),
            (10, 10),
        ),
        (
            "database driver",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/a_database_driver_is_swapped_by_conformance-01.wzi"
                ),
                &[("driver", DRIVER)],
            ),
            (25, 25),
        ),
        (
            "prelude iterator",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-01.wzi"
                ),
                &[],
            ),
            (38, 37),
        ),
        (
            "own iterator",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-03.wzi"
                ),
                &[],
            ),
            (38, 37),
        ),
        (
            "error conversion",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi"
                ),
                &[],
            ),
            (35, 35),
        ),
        (
            "generic error conversion",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-03.wzi"
                ),
                &[],
            ),
            (3, 3),
        ),
        (
            "http middleware",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/http_middleware_composes_through_an_interface-01.wzi"
                ),
                &[],
            ),
            (36, 36),
        ),
        (
            "mock",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi"
                ),
                &[],
            ),
            (12, 12),
        ),
        (
            "conditional conformance",
            counts(
                include_str!(
                    "fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi"
                ),
                &[],
            ),
            (34, 34),
        ),
    ] {
        assert_eq!(found, expected, "{name}");
    }
}

/// By dot, by name, with a label, through a generic, in closures, on an `inout` receiver and returning `Self`.
#[test]
fn an_interface_bound_dispatches_on_every_backend() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
            ),
            &[]
        ),
        "(1, 2) (1, 2) (1, 2)\n#7 #7 #7\n<<(1, 2) (1, 2)> <(1, 2) (1, 2)>>\n<#1 #2>, <#3 #4>\n<(1, 2) (3, 4)>\n6 6\n(1, 2)\n12 abababab\n"
    );
    refused_once(
        include_str!(
            "fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-02.wzi"
        ),
        &[],
        "bounded-fn-value",
        "`show` has an interface bound, so it can only be called directly",
    );
}

#[test]
fn requirement_resource_error_writes_back_on_both_returns() {
    let outcomes = outcomes_everywhere(
        include_str!(
            "fixtures/embedded/programs/interfaces/requirement_resource_error_writes_back_on_both_returns-01.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    );
    for BackendOutcome {
        backend,
        code,
        failure,
        stdout,
        native,
    } in outcomes
    {
        assert_eq!(code, 0, "{backend}: {failure:?}");
        assert_eq!(failure, None, "{backend}");
        assert_eq!(
            stdout,
            "Ok(1)\naccepted has 1\nclosed accepted: 1\nErr(\"rejected\")\nrejected has 1\nclosed rejected: 1\n",
            "{backend}"
        );
        if let Some(native) = native {
            eprintln!("requirement_resource_error native tier: {native:?}");
        }
    }
}

#[test]
fn requirement_resource_panic_closes_the_active_receiver_once() {
    let outcomes = outcomes_everywhere(
        include_str!(
            "fixtures/embedded/programs/interfaces/requirement_resource_panic_closes_the_active_receiver_once-01.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    );
    for BackendOutcome {
        backend,
        code,
        failure,
        stdout,
        native,
    } in &outcomes
    {
        assert_eq!(*code, 1, "{backend}");
        assert_eq!(
            stdout, "1 1\nclosed accepted: 1\nclosed failing: 1\nclosed guard: 0\n",
            "{backend}"
        );
        let failure = failure.as_deref().expect("the requirement panics");
        assert!(
            failure.starts_with("panic: requirement failed\n"),
            "{backend}: {failure}"
        );
        let frames: Vec<_> = failure
            .lines()
            .filter_map(|line| line.strip_prefix("  in "))
            .map(|frame| frame.split(" at ").next().unwrap_or(frame))
            .collect();
        assert_eq!(frames, ["record", "invoke", "relay", "main"], "{backend}");
        assert_eq!(Some(failure), outcomes[0].failure.as_deref(), "{backend}");
        if let Some(native) = native {
            eprintln!("requirement_resource_panic native tier: {native:?}");
        }
    }
}

#[test]
fn requirement_resource_cancellation_closes_the_suspended_receiver_once() {
    let outcomes = outcomes_everywhere(
        include_str!(
            "fixtures/embedded/programs/interfaces/requirement_resource_cancellation_closes_the_suspended_receiver_once-01.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    );
    for BackendOutcome {
        backend,
        code,
        failure,
        stdout,
        native,
    } in &outcomes
    {
        assert_eq!(*code, 1, "{backend}");
        if *backend == "tree walker" {
            assert_eq!(stdout, "", "{backend}");
            assert!(
                failure
                    .as_deref()
                    .unwrap()
                    .starts_with(&format!("panic: {}\n", wizc::interp::VM_ONLY)),
                "{backend}: {failure:?}"
            );
            continue;
        }
        assert_eq!(
            stdout,
            "closed completed: 1\nclosed guard-completed: 0\n9\nclosed cancelled: 1\nclosed guard-cancelled: 0\n",
            "{backend}"
        );
        let failure = failure.as_deref().expect("the sibling panics");
        assert!(
            failure.starts_with("panic: sibling failed\n"),
            "{backend}: {failure}"
        );
        assert_eq!(Some(failure), outcomes[1].failure.as_deref(), "{backend}");
        if let Some(native) = native {
            eprintln!("requirement_resource_cancellation native tier: {native:?}");
        }
    }
}

/// Closed by its caller after it comes back, and by the callable's frame when the call panics or is cancelled waiting.
#[test]
fn a_stored_callable_closes_what_it_is_handed_once() {
    let cases = [
        (
            include_str!(
                "fixtures/embedded/programs/effects/a_stored_callable_closes_what_it_is_handed_once-01.wzi"
            ),
            0,
            "recorded 1\nrecorded 2\nclosed kept: 2\nclosed guard: 0\n",
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/effects/a_stored_callable_closes_what_it_is_handed_once-02.wzi"
            ),
            1,
            "recorded 1\nclosed failing: 2\nclosed guard: 0\n",
            Some("panic: entry 9 is over 5\n"),
        ),
    ];
    for (source, expected_code, expected, panic) in cases {
        for BackendOutcome {
            backend,
            code,
            failure,
            stdout,
            ..
        } in outcomes_everywhere(source, wizc::execution::ExecutionProfile::default())
        {
            assert_eq!(code, expected_code, "{backend}: {failure:?}");
            assert_eq!(stdout, expected, "{backend}");
            match panic {
                Some(panic) => assert!(
                    failure.as_deref().unwrap_or_default().starts_with(panic),
                    "{backend}: {failure:?}"
                ),
                None => assert_eq!(failure, None, "{backend}"),
            }
        }
    }

    for BackendOutcome {
        backend,
        code,
        failure,
        stdout,
        ..
    } in outcomes_everywhere(
        include_str!(
            "fixtures/embedded/programs/effects/a_stored_callable_closes_what_it_is_handed_once-03.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
    ) {
        assert_eq!(code, 1, "{backend}");
        let failure = failure.unwrap_or_default();
        if backend == "tree walker" {
            assert_eq!(stdout, "", "{backend}");
            assert!(
                failure.starts_with(&format!("panic: {}\n", wizc::interp::VM_ONLY)),
                "{backend}: {failure}"
            );
            continue;
        }
        assert_eq!(
            stdout,
            "recorded 1\nclosed completed: 1\nclosed guard-completed: 0\n\
             closed cancelled: 0\nclosed guard-cancelled: 0\n",
            "{backend}"
        );
        assert!(
            failure.starts_with("panic: sibling failed\n"),
            "{backend}: {failure}"
        );
    }
}

/// The converted error carries the resource out, and the frame `try` leaves closes its own.
#[test]
fn a_converting_try_moves_its_error_once() {
    let outcomes = conversion_outcomes(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_converting_try_moves_its_error_once-01.wzi"
        ),
        0,
        "closed guard-kept\nok 1\nclosed guard-lost\nconverted\nclosed lost\n",
    );
    assert_eq!(outcomes[1].failure, None);
}

/// Unwinding closes it in the conversion's frame, before the frame `try` was leaving.
#[test]
fn a_panicking_conversion_closes_its_error_once() {
    let outcomes = conversion_outcomes(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_panicking_conversion_closes_its_error_once-01.wzi"
        ),
        1,
        "closed lost\nclosed guard\n",
    );
    for outcome in &outcomes[1..] {
        let failure = outcome.failure.as_deref().expect("the conversion panics");
        assert!(
            failure.starts_with("panic: conversion failed\n"),
            "{}: {failure}",
            outcome.backend
        );
        let frames: Vec<_> = failure
            .lines()
            .filter_map(|line| line.strip_prefix("  in "))
            .map(|frame| frame.split(" at ").next().unwrap_or(frame))
            .collect();
        assert_eq!(frames, ["convert", "step", "main"], "{}", outcome.backend);
    }
}

/// The frame `try` was leaving closes its own after it.
#[test]
fn a_cancelled_conversion_closes_its_error_once() {
    let outcomes = conversion_outcomes(
        include_str!(
            "fixtures/embedded/programs/interfaces/a_cancelled_conversion_closes_its_error_once-01.wzi"
        ),
        1,
        "closed waiting\nclosed guard\n",
    );
    for outcome in &outcomes[1..] {
        let failure = outcome.failure.as_deref().expect("the sibling panics");
        assert!(
            failure.starts_with("panic: sibling failed\n"),
            "{}: {failure}",
            outcome.backend
        );
    }
}

/// At a limit of five the refused call is inside an implementation reached through a bound, whose frame the trace shows.
#[test]
fn a_call_through_a_bound_meets_the_depth_limit_like_any_call() {
    for (limit, output, frames) in [
        (2, "", &["describe", "twice", "main"][..]),
        (
            5,
            "(1, 2) (1, 2) (1, 2)\n#7 #7 #7\n",
            &[
                "describe", "describe", "wrapped", "wrapped", "wrapped", "main",
            ][..],
        ),
    ] {
        let profile = wizc::execution::ExecutionOptions {
            max_call_depth: limit,
        }
        .validate()
        .unwrap();
        let outcomes = outcomes_everywhere(
            include_str!(
                "fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
            ),
            profile,
        );
        for BackendOutcome {
            backend,
            code,
            failure,
            stdout,
            ..
        } in &outcomes
        {
            assert_eq!(*code, 1, "{backend}");
            assert_eq!(stdout, output, "{backend}");
            let failure = failure.as_deref().expect("a failure");
            assert!(
                failure.contains(&format!(
                    "resource limit reached: guest-call-depth (limit {limit}, attempted {})",
                    limit + 1
                )),
                "{backend}: {failure}"
            );
            let traced: Vec<&str> = failure
                .lines()
                .filter_map(|line| line.strip_prefix("  in "))
                .map(|frame| frame.split(" at ").next().unwrap_or(frame))
                .collect();
            assert_eq!(traced, frames, "{backend}: {failure}");
            assert_eq!(Some(failure), outcomes[0].failure.as_deref(), "{backend}");
        }
    }
}

/// The host passes no conformances, so the VM's host entry, also the native tier's, refuses such a function.
#[test]
fn the_vms_host_entry_refuses_a_function_with_an_interface_bound() {
    std::thread::spawn(|| {
        let source = include_str!(
            "fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
        );
        let loaded = project::with_prelude(group(source, &[])).unwrap();
        let checked = project::check_modules(&loaded, 0).unwrap();
        let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
        let twice = checked
            .world()
            .fns
            .iter()
            .position(|info| info.name == "twice")
            .expect("`twice` is declared");
        let twice = wizc::check::types::FnId(twice as u32);
        assert!(!checked.world().fn_info(twice).witnesses.is_empty());
        let program = wizc::vm::compile(&checked, &units).expect("the program compiles");
        let native = wizc::native::NativeProgram::compile(&program).expect("it lowers natively");
        for tier in ["VM", "native tier"] {
            let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut driver =
                    wizc::runtime::SimulationDriver::new(wizc::interp::eval::TEST_SEED);
                let mut machine = match tier {
                    "VM" => wizc::vm::Vm::new(&program, &checked, &mut driver),
                    _ => wizc::vm::Vm::new_native(&program, &checked, &mut driver, &native),
                }
                .expect("a machine for the checked program");
                let _ = machine.call_named_fn(twice);
            }))
            .expect_err("the host entry refuses `twice`");
            let message = refused
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| refused.downcast_ref::<String>().map(String::as_str))
                .unwrap_or_default();
            assert!(
                message.starts_with("the host enters no function with an interface bound"),
                "{tier}: {message}"
            );
        }
    })
    .join()
    .expect("no panic outside the host entries");
}

/// Two instances of an interface are two pairs; a second conformance of a pair is refused where it imports the first.
#[test]
fn one_conformance_per_pair_per_package_graph() {
    assert_eq!(
        agreed_output(
            include_str!(
                "fixtures/embedded/programs/interfaces/one_conformance_per_pair_per_package_graph-01.wzi"
            ),
            &[("shapes", SHAPES)]
        ),
        "(1, 2)\n[origin]\n3 1,2 kept\n"
    );
    for main in [
        include_str!(
            "fixtures/embedded/programs/interfaces/one_conformance_per_pair_per_package_graph-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/interfaces/one_conformance_per_pair_per_package_graph-03.wzi"
        ),
    ] {
        let modules = project::with_prelude(group(main, &[("shapes", SHAPES)])).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let tables = checked.module_tables();
        let found: Vec<_> = tables[0]
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        assert_eq!(found, ["duplicate-conformance"], "{main}");
        assert!(
            tables[0].diagnostics[0]
                .message
                .contains("in module `shapes`"),
            "{}",
            tables[0].diagnostics[0].message
        );
        assert!(
            tables[1].diagnostics.is_empty(),
            "{:?}",
            tables[1].diagnostics
        );
    }
}

/// A function, a handle, or an unbounded type parameter keeps a value on its task; the refusal names the part.
#[test]
fn transfer_is_derived_structurally() {
    clean(include_str!(
        "fixtures/embedded/programs/traits/transfer_is_derived_structurally-01.wzi"
    ));
    assert_eq!(
        messages(include_str!(
            "fixtures/embedded/programs/traits/transfer_is_derived_structurally-02.wzi"
        )),
        [
            "missing-bound: `Hook` must cross between tasks here: `Channel` needs it, but it does not",
            "missing-bound: `Hook` must cross between tasks here: `channel` needs it, but `fn() -> Int` is a function",
        ]
    );
    assert_eq!(
        messages(include_str!(
            "fixtures/embedded/programs/traits/transfer_is_derived_structurally-03.wzi"
        )),
        [
            "missing-bound: `Pipe` must cross between tasks here: a spawned task hands its result to whoever joins it, but `Channel<Int>` does not"
        ]
    );
    assert_eq!(
        messages(include_str!(
            "fixtures/embedded/programs/traits/transfer_is_derived_structurally-04.wzi"
        )),
        ["missing-bound: `T` must cross between tasks here: `Channel` needs it, but it does not"]
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/traits/transfer_is_derived_structurally-05.wzi"
        )),
        ["use-after-move"]
    );
}

/// A bare self-send never types: its element would be its own channel type.
#[test]
fn crossing_values_cannot_close_a_cycle() {
    for (source, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/traits/crossing_values_cannot_close_a_cycle-01.wzi"
            ),
            &[
                "missing-bound: `Channel<Int>` must cross between tasks here: `Channel` needs it, but it does not",
                "missing-bound: `Channel<Int>` must cross between tasks here: `channel` needs it, but `Channel<Int>` does not",
            ][..],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/traits/crossing_values_cannot_close_a_cycle-03.wzi"
            ),
            &[
                "missing-bound: `Loop` must cross between tasks here: `Channel` needs it, but it does not",
                "missing-bound: `Loop` must cross between tasks here: `Channel` needs it, but it does not",
                "missing-bound: `Loop` must cross between tasks here: `channel` needs it, but `Channel<Loop>` does not",
            ],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/traits/crossing_values_cannot_close_a_cycle-04.wzi"
            ),
            &[
                "missing-bound: `Task<Int>` must cross between tasks here: `Channel` needs it, but it does not",
                "missing-bound: `Task<Int>` must cross between tasks here: `channel` needs it, but `Task<Int>` does not",
            ],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/traits/crossing_values_cannot_close_a_cycle-05.wzi"
            ),
            &[
                "missing-bound: `Channel<Int>` must cross between tasks here: a spawned task hands its result to whoever joins it, but `Channel<Int>` does not",
            ],
        ),
    ] {
        assert_eq!(messages(source), expected, "{source}");
    }
}
