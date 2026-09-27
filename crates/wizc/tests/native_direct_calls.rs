//! ADR-0137's permit and continuation controls on the native tier's direct
//! calls. Each control runs beside its success counterpart, natively, natively
//! with memory counters (which turn the tree arena off), and on the VM, and
//! all three must agree.
#![cfg(not(target_family = "wasm"))]

use wizc::execution::{ExecutionOptions, ExecutionProfile};
use wizc::native::{NativeProgram, NativeTransitions};
use wizc::project;

#[derive(Debug, PartialEq)]
struct Observed {
    stdout: String,
    failure: Option<String>,
}

/// The two native runs' transitions: with the tree arena, and counted.
struct Transitions {
    arena: NativeTransitions,
    counted: NativeTransitions,
}

fn profile(max_call_depth: u32) -> ExecutionProfile {
    ExecutionOptions { max_call_depth }
        .validate()
        .expect("a supported profile")
}

/// Runs `source` three ways, after checking that native code enters each
/// function in `native` at its first instruction, so its calls run natively.
fn agreed(source: &str, profile: ExecutionProfile, native: &[&str]) -> (Observed, Transitions) {
    agreed_on(source, profile, native, &mut |runs| runs())
}

/// `agreed`, with the three runs made by `on` once the program is compiled.
fn agreed_on(
    source: &str,
    profile: ExecutionProfile,
    native: &[&str],
    on: &mut dyn FnMut(&mut dyn FnMut()),
) -> (Observed, Transitions) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&checked, &units).expect("program compiles");
    let compiled = NativeProgram::compile(&program).expect("program lowers natively");
    for name in native {
        let body = program
            .bodies()
            .iter()
            .position(|body| body.name == *name)
            .expect("fixture function");
        assert!(
            compiled.supports_region(wizc::vm::code::BodyId(body as u32), 0),
            "{name} is entered natively"
        );
    }
    let native = compiled;
    let main = checked.main_fn().expect("program main");
    let observe = |native: Option<&NativeProgram>| {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let failure = {
            let mut driver = wizc::runtime::ProductionDriver::new(
                Vec::new(),
                wizc::interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            let mut machine = match native {
                Some(native) => wizc::vm::Vm::new_native_with_profile(
                    &program,
                    &checked,
                    &mut driver,
                    native,
                    profile,
                ),
                None => wizc::vm::Vm::new_with_profile(&program, &checked, &mut driver, profile),
            }
            .expect("a supported profile");
            machine
                .call_named_fn(main)
                .err()
                .map(|panic| wizc::interp::render_panic(&panic, &units))
        };
        assert!(stderr.is_empty());
        Observed {
            stdout: String::from_utf8(stdout).expect("utf-8 output"),
            failure,
        }
    };
    let mut runs = None;
    on(&mut || {
        let vm = observe(None);
        wizc::native::reset_transitions();
        let arena = observe(Some(&native));
        let arena_transitions = wizc::native::transitions();
        wizc::memory::reset_runtime_counters();
        wizc::native::reset_transitions();
        let counted = observe(Some(&native));
        let counted_transitions = wizc::native::transitions();
        wizc::memory::stop_runtime_counters();
        runs = Some((vm, arena, arena_transitions, counted, counted_transitions));
    });
    let (vm, arena, arena_transitions, counted, counted_transitions) =
        runs.expect("the runs were made");
    assert_eq!(arena, vm);
    assert_eq!(counted, vm);
    (
        vm,
        Transitions {
            arena: arena_transitions,
            counted: counted_transitions,
        },
    )
}

fn failure(observed: &Observed) -> &str {
    observed.failure.as_deref().expect("the run fails")
}

#[test]
fn depth_refusal_at_the_exact_limit_inside_a_nested_direct_call() {
    let exact = include_str!(
        "fixtures/embedded/programs/native_direct_calls/depth_refusal_at_the_exact_limit_inside_a_nested_direct_call-01.wzi"
    );
    let (observed, transitions) = agreed(exact, profile(64), &["down"]);
    assert_eq!(observed.stdout, "62\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.call_exits, 0);

    let (observed, transitions) = agreed(exact, profile(63), &["down"]);
    assert!(
        failure(&observed)
            .starts_with("resource limit reached: guest-call-depth (limit 63, attempted 64)\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.call_exits, 1);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/depth_refusal_at_the_exact_limit_inside_a_nested_direct_call-02.wzi"
        ),
        profile(64),
        &["down"],
    );
    assert!(
        failure(&observed)
            .starts_with("resource limit reached: guest-call-depth (limit 64, attempted 65)\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.call_exits, 1);
}

#[test]
fn a_yield_inside_a_nested_direct_call_resumes_with_the_same_permits() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_yield_inside_a_nested_direct_call_resumes_with_the_same_permits-01.wzi"
        ),
        profile(300),
        &["down", "spin"],
    );
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.region_starts, 1);
    assert!(
        transitions.arena.call_exits <= transitions.arena.yields,
        "{:?}",
        transitions.arena
    );

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_yield_inside_a_nested_direct_call_resumes_with_the_same_permits-02.wzi"
        ),
        profile(300),
        &["down", "spin"],
    );
    assert!(
        failure(&observed)
            .starts_with("resource limit reached: guest-call-depth (limit 300, attempted 301)\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.region_starts, 1);
    assert!(
        transitions.arena.call_exits <= transitions.arena.yields,
        "{:?}",
        transitions.arena
    );
}

#[test]
fn a_fallback_inside_a_nested_direct_call_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_fallback_inside_a_nested_direct_call_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
        &["outer"],
    );
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.call_exits, 0);
    assert!(transitions.counted.vm_fallbacks > 1);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_fallback_inside_a_nested_direct_call_matches_the_vm-02.wzi"
        ),
        ExecutionProfile::default(),
        &["outer"],
    );
    assert!(
        failure(&observed).starts_with("panic: Int overflow in `*`\n"),
        "{observed:?}"
    );
    assert!(transitions.counted.vm_fallbacks > 1);
}

#[test]
fn a_trap_inside_a_nested_direct_call_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_trap_inside_a_nested_direct_call_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
        &["scaled"],
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert_eq!(observed.stdout, "175\nclosed held\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.region_starts, 1);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_trap_inside_a_nested_direct_call_matches_the_vm-02.wzi"
        ),
        ExecutionProfile::default(),
        &["scaled"],
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert_eq!(observed.stdout, "closed held\n");
    assert!(
        failure(&observed).starts_with("panic: Int overflow in `*`\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.region_starts, 1);
}

#[test]
fn a_panic_inside_a_nested_direct_call_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_panic_inside_a_nested_direct_call_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
        &["ratio"],
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert_eq!(observed.stdout, "60\nclosed held\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.region_starts, 1);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_panic_inside_a_nested_direct_call_matches_the_vm-02.wzi"
        ),
        ExecutionProfile::default(),
        &["ratio"],
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert_eq!(observed.stdout, "closed held\n");
    assert!(
        failure(&observed).starts_with("panic: division by zero\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.region_starts, 1);
}

#[test]
fn cancellation_while_suspended_in_a_nested_direct_call_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/cancellation_while_suspended_in_a_nested_direct_call_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
        &["count"],
    );
    assert_eq!(observed.stdout, "16409\n");
    assert_eq!(observed.failure, None);
    assert!(transitions.arena.yields > 0, "{:?}", transitions.arena);
    assert_eq!(
        transitions.arena.call_exits, transitions.arena.yields,
        "{:?}",
        transitions.arena
    );

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/cancellation_while_suspended_in_a_nested_direct_call_matches_the_vm-02.wzi"
        ),
        ExecutionProfile::default(),
        &["count"],
    );
    assert_eq!(observed.stdout, "");
    assert!(
        failure(&observed).starts_with("panic: division by zero\n"),
        "{observed:?}"
    );
    assert!(transitions.arena.call_exits > 0, "{:?}", transitions.arena);
    assert_eq!(
        transitions.arena.call_exits, transitions.arena.yields,
        "{:?}",
        transitions.arena
    );
}

#[test]
fn cancellation_while_resident_at_a_yield_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/cancellation_while_resident_at_a_yield_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
        &["down", "spin"],
    );
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert!(transitions.arena.yields > 0, "{:?}", transitions.arena);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/cancellation_while_resident_at_a_yield_matches_the_vm-02.wzi"
        ),
        ExecutionProfile::default(),
        &["down", "spin"],
    );
    assert_eq!(observed.stdout, "");
    assert!(
        failure(&observed).starts_with("panic: division by zero\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert!(transitions.arena.yields > 0, "{:?}", transitions.arena);
}

#[test]
fn a_summarized_return_through_a_direct_call_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_summarized_return_through_a_direct_call_matches_the_vm-01.wzi"
        ),
        profile(52),
        &["count"],
    );
    assert_eq!(observed.stdout, "50\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.call_exits, 0);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_summarized_return_through_a_direct_call_matches_the_vm-02.wzi"
        ),
        profile(52),
        &["count"],
    );
    assert!(
        failure(&observed)
            .starts_with("resource limit reached: guest-call-depth (limit 52, attempted 53)\n"),
        "{observed:?}"
    );
    assert_eq!(transitions.arena.call_exits, 1);
}

#[test]
fn a_spawn_refused_at_zero_allowance_publishes_nothing() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_spawn_refused_at_zero_allowance_publishes_nothing-01.wzi"
        ),
        profile(1),
        &[],
    );
    assert_eq!(observed.stdout, "6\n");
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.spawn_exits, 0);
    assert!(
        transitions.arena.closure_starts > 0,
        "{:?}",
        transitions.arena
    );
}

/// A guest `panic` never runs inside a direct call: a body that can panic is
/// not a direct body, and a direct body calls only direct bodies. So the panic
/// is raised by the chain's native caller as the 40-deep chain returns, with
/// the caller's resource held; a VM-raised failure inside a nested chain is the
/// fallback control's counted run.
#[test]
fn a_guest_panic_inside_a_nested_direct_call_matches_the_vm() {
    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_guest_panic_inside_a_nested_direct_call_matches_the_vm-01.wzi"
        ),
        ExecutionProfile::default(),
        &["ratio"],
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert_eq!(observed.stdout, "60\nclosed held\n");
    assert_eq!(observed.failure, None);

    let (observed, transitions) = agreed(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/a_guest_panic_inside_a_nested_direct_call_matches_the_vm-02.wzi"
        ),
        ExecutionProfile::default(),
        &["ratio"],
    );
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
    assert_eq!(observed.stdout, "closed held\n");
    assert!(
        failure(&observed).starts_with("panic: ratio 30 is below its depth\n"),
        "{observed:?}"
    );
}

/// Recurses in 4 KiB frames until the stack pointer is at or below `stop`, then
/// calls `run` there.
#[inline(never)]
fn below(stop: usize, run: &mut dyn FnMut()) {
    let pad = [0_u8; 4096];
    let here = std::hint::black_box(&raw const pad) as usize;
    if here <= stop {
        run();
    } else {
        below(stop, run);
    }
    std::hint::black_box(&pad);
}

const DEEP: &str = include_str!(
    "fixtures/embedded/programs/native_direct_calls/deep_direct_recursion_with_large_frames_matches_the_vm-01.wzi"
);

/// The 256 register windows alone make at most one call exit per 256 calls:
/// three for 600. More exits than that are the stack floor's.
const WINDOWS_ALONE: u64 = 600_u64.div_ceil(256);

/// Runs `source` on a fresh 1 MiB thread, after compiling it there, with
/// `left` bytes of that stack remaining when the program starts, if given.
fn on_one_mib_thread(source: &'static str, left: Option<usize>) -> (Observed, Transitions) {
    const THREAD: usize = 1024 * 1024;
    std::thread::Builder::new()
        .stack_size(THREAD)
        .spawn(move || {
            let top = 0_u8;
            let top = std::hint::black_box(&raw const top) as usize;
            agreed_on(
                source,
                ExecutionProfile::default(),
                &["deep"],
                &mut |runs| match left {
                    Some(left) => below(top - (THREAD - left), runs),
                    None => runs(),
                },
            )
        })
        .expect("a 1 MiB thread")
        .join()
        .expect("the run stays on its host stack")
}

/// A recursion 600 deep with 1,000 values live across each call finishes as on
/// the VM on a fresh 1 MiB thread: direct calls stop at the entry's 256 KiB
/// budget, and the trampoline takes the rest. With small frames the whole
/// recursion stays direct.
#[test]
fn deep_direct_recursion_with_large_frames_matches_the_vm() {
    let (observed, transitions) = on_one_mib_thread(DEEP, None);
    assert_eq!(observed.stdout, "90841751000\n");
    assert_eq!(observed.failure, None);
    assert!(
        transitions.arena.call_exits > WINDOWS_ALONE,
        "{:?}",
        transitions.arena
    );

    let (observed, transitions) = on_one_mib_thread(
        include_str!(
            "fixtures/embedded/programs/native_direct_calls/deep_direct_recursion_with_large_frames_matches_the_vm-02.wzi"
        ),
        None,
    );
    assert_eq!(observed.failure, None);
    assert_eq!(transitions.arena.call_exits, 0, "{:?}", transitions.arena);
}

/// The same recursion with only 192 KiB of stack left when the program starts:
/// the entry's budget reaches below the thread's stack, so direct calls stop at
/// the thread's low bound plus the reserve. The compile runs first, with more
/// stack, since the debug build's front end needs more than 192 KiB.
#[test]
fn deep_direct_recursion_with_192_kib_left_matches_the_vm() {
    let (observed, transitions) = on_one_mib_thread(DEEP, Some(192 * 1024));
    assert_eq!(observed.stdout, "90841751000\n");
    assert_eq!(observed.failure, None);
    assert!(
        transitions.arena.call_exits > WINDOWS_ALONE,
        "{:?}",
        transitions.arena
    );
}

/// The same recursion natively on a process's main thread, where `wzi run`
/// runs a guest: the memory benchmark runner, run as a child process, compiles
/// and runs the fixture on its main thread. `cargo test` without target filters
/// builds that example beside the test executables.
#[test]
fn deep_direct_recursion_on_a_process_main_thread_matches_the_vm() {
    let runner = std::env::current_exe()
        .expect("the test executable")
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the target profile directory")
        .join("examples")
        .join(format!("memory_bench{}", std::env::consts::EXE_SUFFIX));
    assert!(
        runner.is_file(),
        "{} is missing: run `cargo test` without target filters, which builds the example",
        runner.display()
    );
    // The runner names its module after the file, so the program goes in as
    // `main.wzi`.
    let dir = std::env::temp_dir().join(format!("wizzy-main-thread-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let program = dir.join("main.wzi");
    std::fs::write(&program, DEEP).expect("the program is written");
    let run = std::process::Command::new(&runner)
        .arg(&program)
        .output()
        .expect("the runner starts");
    std::fs::remove_dir_all(&dir).expect("the scratch directory is removed");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "{}: {stdout}{}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(stdout.contains("\"output\":\"90841751000\\n\""), "{stdout}");
}
