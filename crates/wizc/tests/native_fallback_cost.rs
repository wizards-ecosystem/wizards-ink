#![cfg(not(target_family = "wasm"))]

use wizc::execution::ExecutionProfile;
use wizc::native::NativeProgram;
use wizc::native::NativeTransitions;

fn costs(source: &'static str, expected: u32) {
    let mut rows = Vec::new();
    for native_backend in [false, true] {
        let phases = std::thread::spawn(move || {
            let modules = wizc::project::with_prelude(vec![
                wizc::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
            ])
            .unwrap();
            let checked = wizc::project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors());
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let program = wizc::vm::compile(&checked, &units).unwrap();
            let native = NativeProgram::compile(&program).unwrap();
            let distinct = program
                .bodies()
                .iter()
                .position(|body| body.name == "distinct")
                .unwrap();
            let distinct = wizc::vm::code::BodyId(distinct as u32);
            assert!(!native.supports(distinct));
            let launch = wizc::authority::Launch::unflagged(&checked);
            let mut phases = Vec::new();
            for phase in ["fresh-thread", "warmed-thread"] {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                wizc::native::reset_transitions();
                wizc::memory::reset_runtime_counters();
                let outcome = {
                    let mut driver = wizc::runtime::ProductionDriver::new(
                        Vec::new(),
                        wizc::interp::eval::TEST_SEED,
                        &mut stdout,
                        &mut stderr,
                    );
                    wizc::vm::run_main_on(
                        &checked,
                        &units,
                        &launch,
                        &mut driver,
                        ExecutionProfile::default(),
                        native_backend.then_some(wizc::vm::NativeTier {
                            program: &program,
                            native: &native,
                        }),
                    )
                };
                let counters = wizc::memory::runtime_counters();
                wizc::memory::stop_runtime_counters();
                let transitions = wizc::native::transitions();
                assert_eq!(stdout, format!("{expected}\n").as_bytes());
                assert!(stderr.is_empty());
                assert_eq!(outcome.code, 0);
                assert!(outcome.failure.is_none());
                assert!(outcome.failure_detail.is_none());
                assert!(outcome.entry_error.is_none());
                assert!(outcome.configuration_error.is_none());
                assert_eq!(counters.live, 0);
                assert_eq!(counters.deferred, 0);
                assert_eq!(counters.pooled, 0);
                if native_backend {
                    assert!(transitions.region_starts > 0);
                    assert!(transitions.vm_fallbacks > 0);
                } else {
                    assert_eq!(transitions, NativeTransitions::default());
                }
                phases.push(serde_json::json!({
                    "backend": if native_backend { "native" } else { "vm" },
                    "phase": phase,
                    "expected": expected,
                    "stdout": String::from_utf8(stdout).unwrap(),
                    "code": outcome.code,
                    "distinctBody": distinct.0,
                    "completeDistinctAdmission": native.supports(distinct),
                    "distinctEntryAdmission": native.supports_region(distinct, 0),
                    "counters": counters,
                    "regionStarts": transitions.region_starts,
                    "exports": transitions.exports,
                    "vmFallbacks": transitions.vm_fallbacks,
                }));
            }
            phases
        })
        .join()
        .unwrap();
        rows.extend(phases);
    }
    println!("{}", serde_json::to_string(&rows).unwrap());
    for row in rows {
        assert_eq!(row["counters"]["cow_clones"], 0, "{row}");
    }
}

#[test]
fn list_to_set32_keeps_readonly_native_iteration_without_cow() {
    costs(
        include_str!("fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"),
        32,
    );
}

#[test]
fn list_to_set64_keeps_readonly_native_iteration_without_cow() {
    costs(
        include_str!(
            "fixtures/embedded/programs/native_fallback_cost/list_to_set64_keeps_readonly_native_iteration_without_cow-01.wzi"
        ),
        64,
    );
}
