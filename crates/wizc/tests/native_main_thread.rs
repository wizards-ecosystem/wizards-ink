//! A recursion 600 deep with 1,000 values live across each call, run natively on
//! the process's main thread, must print what the VM prints. The target has no test harness (`harness = false`): this `main`
//! is the process's own entry, which Rust runs on the main thread, so the
//! program runs there, not on a harness worker. Only 192 KiB of the main
//! thread's stack is left when the program starts, so the direct calls must
//! stop at the thread's own low bound; the compile runs first, with more stack.
//! The recursion is the one `native_direct_calls.rs` runs on 1 MiB threads; here
//! too `deep` is entered natively, some of its calls are direct, and the stack
//! floor, not the register windows alone, ends them.

#[cfg(not(target_family = "wasm"))]
fn main() {
    use wizc::execution::ExecutionProfile;
    use wizc::native::NativeProgram;
    use wizc::project;

    let thread = std::thread::current();
    assert_eq!(
        thread.name(),
        Some("main"),
        "the check runs on the process's main thread"
    );
    let top = 0_u8;
    let top = std::hint::black_box(&raw const top) as usize;
    let low = main_stack_low().expect("the platform reports the main thread's stack");

    let source = include_str!(
        "fixtures/embedded/programs/native_direct_calls/deep_direct_recursion_with_large_frames_matches_the_vm-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).expect("analyzes"),
    ])
    .expect("prelude");
    let checked = project::check_modules(&modules, 0).expect("checks");
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&checked, &units).expect("program compiles");
    let native = NativeProgram::compile(&program).expect("program lowers natively");
    let deep = program
        .bodies()
        .iter()
        .position(|body| body.name == "deep")
        .expect("the fixture's recursion");
    if !native.supports_region(wizc::vm::code::BodyId(deep as u32), 0) {
        eprintln!("deep is not entered natively");
        std::process::exit(1);
    }
    let main = checked.main_fn().expect("program main");
    let run = |native: Option<&NativeProgram>| {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let failure = {
            let mut driver = wizc::runtime::ProductionDriver::new(
                Vec::new(),
                wizc::interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            let profile = ExecutionProfile::default();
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
        (String::from_utf8(stdout).expect("utf-8 output"), failure)
    };
    let vm = run(None);
    let mut natively = None;
    below(low + 192 * 1024, &mut || {
        wizc::native::reset_transitions();
        natively = Some((run(Some(&native)), wizc::native::transitions()))
    });
    let (natively, transitions) = natively.expect("the native run was made");
    if natively != vm || vm != ("90841751000\n".to_string(), None) {
        eprintln!("native on the main thread: {natively:?}\nvm: {vm:?}");
        std::process::exit(1);
    }
    // The 256 register windows alone make at most one call exit per 256 calls:
    // three for 600. More exits than that are the stack floor's, and fewer exits
    // than the 600 calls mean some were direct.
    if transitions.call_exits <= 600_u64.div_ceil(256) || transitions.call_exits >= 600 {
        eprintln!("the stack floor did not end the direct calls: {transitions:?}");
        std::process::exit(1);
    }
    println!(
        "native on the main thread matches the VM with {} KiB of its stack above the start",
        (top - low) / 1024
    );
}

/// Recurses in 4 KiB frames until the stack pointer is at or below `stop`, then
/// calls `run` there.
#[cfg(not(target_family = "wasm"))]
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

/// The main thread's lowest stack address, asked of the platform directly
/// rather than through the tier under test.
#[cfg(windows)]
fn main_stack_low() -> Option<usize> {
    let (mut low, mut high) = (0_usize, 0_usize);
    // SAFETY: both pointers name live, writable locals, which the call fills
    // with the current thread's stack limits; it has no other effect.
    unsafe {
        windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high);
    }
    // Above the reservation's base lie the last page, the guard page and the
    // stack guarantee Rust sets.
    (low != 0 && low < high).then_some(low + 32 * 1024)
}

/// The main thread's lowest stack address, asked of the platform directly
/// rather than through the tier under test.
#[cfg(target_os = "linux")]
fn main_stack_low() -> Option<usize> {
    let mut attr = std::mem::MaybeUninit::<libc::pthread_attr_t>::uninit();
    // SAFETY: `pthread_getattr_np` initializes the attribute object behind the
    // pointer when it returns 0; only then is it read, always through that
    // pointer, and it is destroyed once.
    unsafe {
        let attr = attr.as_mut_ptr();
        if libc::pthread_getattr_np(libc::pthread_self(), attr) != 0 {
            return None;
        }
        let mut base = std::ptr::null_mut();
        let mut size = 0;
        let stack = libc::pthread_attr_getstack(attr, &mut base, &mut size);
        libc::pthread_attr_destroy(attr);
        (stack == 0 && !base.is_null()).then(|| base as usize + 32 * 1024)
    }
}

/// The main thread's lowest stack address; compiled on macOS, not run here.
#[cfg(target_os = "macos")]
fn main_stack_low() -> Option<usize> {
    // SAFETY: both calls only read the calling thread's own stack record.
    let (high, size) = unsafe {
        let this = libc::pthread_self();
        (
            libc::pthread_get_stackaddr_np(this) as usize,
            libc::pthread_get_stacksize_np(this),
        )
    };
    high.checked_sub(size).map(|low| low + 32 * 1024)
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_family = "wasm"
)))]
fn main_stack_low() -> Option<usize> {
    None
}

#[cfg(target_family = "wasm")]
fn main() {}
