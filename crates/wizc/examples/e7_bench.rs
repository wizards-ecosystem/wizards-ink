#[cfg(not(target_family = "wasm"))]
use std::alloc::{GlobalAlloc, Layout, System};
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::time::{Duration, Instant};

#[cfg(not(target_family = "wasm"))]
use wizc::api::Session;
#[cfg(not(target_family = "wasm"))]
use wizc::authority::Launch;
#[cfg(not(target_family = "wasm"))]
use wizc::execution::ExecutionProfile;
#[cfg(not(target_family = "wasm"))]
use wizc::interp::ModuleUnit;
#[cfg(not(target_family = "wasm"))]
use wizc::native::{Experiment, NativeProgram};
#[cfg(not(target_family = "wasm"))]
use wizc::runtime::{ProductionDriver, ScheduleStrategy, SimulationDriver};
#[cfg(not(target_family = "wasm"))]
use wizc::vm::{NativeTier, Program};

#[cfg(not(target_family = "wasm"))]
struct Counting;

#[cfg(not(target_family = "wasm"))]
static REQUESTED: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_family = "wasm"))]
static LIVE: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_family = "wasm"))]
static PEAK: AtomicU64 = AtomicU64::new(0);

#[cfg(not(target_family = "wasm"))]
fn grow(bytes: usize) {
    REQUESTED.fetch_add(bytes as u64, Ordering::Relaxed);
    let live = LIVE.fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

#[cfg(not(target_family = "wasm"))]
fn shrink(bytes: usize) {
    LIVE.fetch_sub(bytes as u64, Ordering::Relaxed);
}

// SAFETY: every call forwards to the system allocator unchanged; only byte counts are recorded.
#[cfg(not(target_family = "wasm"))]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout contract is forwarded unchanged.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grow(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout contract is forwarded unchanged.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            grow(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's pointer and layout contract are forwarded unchanged.
        unsafe { System.dealloc(ptr, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's pointer, layout and size contract are forwarded unchanged.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            shrink(layout.size());
            grow(new_size);
        }
        moved
    }
}

#[cfg(not(target_family = "wasm"))]
#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[cfg(not(target_family = "wasm"))]
#[derive(serde::Serialize, PartialEq)]
struct Observed {
    stdout: String,
    stderr: String,
    exit: u8,
}

#[cfg(not(target_family = "wasm"))]
#[derive(serde::Serialize)]
struct Report {
    program: String,
    experiment: String,
    agrees_with_vm: bool,
    vm: Observed,
    native: Observed,
    hot_paths: Result<(), String>,
    sites: String,
    transitions: String,
    compile_ns: Vec<u128>,
    code_bytes: usize,
    run_ns: Vec<u128>,
    iterations: Vec<u64>,
    requested_bytes: u64,
    peak_live_bytes: u64,
    peak_rss_kib: u64,
    vm_allocations: u64,
    vm_frees: u64,
    native_allocations: u64,
    native_frees: u64,
    native_counted_live: u64,
    region_frees: u64,
}

#[cfg(not(target_family = "wasm"))]
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: e7_bench <program.wzi> <off|a|b|guest> [samples, 0 to only compile]";
    let path = PathBuf::from(args.next().ok_or(usage)?);
    let name = args.next().ok_or(usage)?;
    let experiment = match name.as_str() {
        "off" => Experiment::Off,
        "a" => Experiment::ArenaRegions,
        "b" => Experiment::StackSlots,
        "guest" => Experiment::GuestLayout,
        _ => return Err(usage.to_string()),
    };
    let samples = args
        .next()
        .map_or(Ok(5), |samples| samples.parse::<usize>())
        .map_err(|error| error.to_string())?;
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let modules = vec![
        wizc::project::analyze_source("main", &path.to_string_lossy(), source)
            .map_err(|error| error.to_string())?,
    ];
    let session = Session::from_modules(modules, 0).map_err(|error| error.to_string())?;
    let diagnostics = session.diagnostics().map_err(|error| error.to_string())?;
    if !diagnostics.is_empty() {
        return Err(format!("program does not check: {diagnostics:?}"));
    }
    let units: Vec<ModuleUnit<'_>> = session.modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&session.checked, &units).map_err(|error| error.to_string())?;
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();

    let mut compile_ns = Vec::new();
    let mut native = None;
    for _ in 0..samples.max(1) {
        let started = Instant::now();
        let compiled = NativeProgram::compile_with(&program, experiment)?;
        compile_ns.push(started.elapsed().as_nanos());
        native = Some(compiled);
    }
    let native = native.ok_or("at least one sample is needed")?;
    let hot_paths = session
        .checked
        .main_fn()
        .and_then(|main| program.fn_body(main))
        .ok_or_else(|| "program has no main body".to_string())
        .and_then(|main| native.require_native_hot_paths(&program, main));
    if samples == 0 {
        println!(
            "{}",
            serde_json::json!({
                "program": path.to_string_lossy(),
                "hot_paths": hot_paths,
                "sites": format!("{:?}", native.region_sites()),
                "code_bytes": native.code_size(),
            })
        );
        return Ok(());
    }

    let timed = || run_production(&session, &units, &program, &native);
    let baseline_output = timed();
    wizc::native::reset_transitions();
    let requested = REQUESTED.load(Ordering::Relaxed);
    let live = LIVE.load(Ordering::Relaxed);
    PEAK.store(live, Ordering::Relaxed);
    let measured = timed();
    let requested_bytes = REQUESTED.load(Ordering::Relaxed) - requested;
    let peak_live_bytes = PEAK.load(Ordering::Relaxed) - live;
    let transitions = format!("{:?}", wizc::native::transitions());
    if measured != baseline_output {
        return Err("a repeated native run changed its output".to_string());
    }
    let mut run_ns = Vec::new();
    let mut iterations = Vec::new();
    for _ in 0..samples {
        let started = Instant::now();
        let mut count = 0;
        while count == 0 || started.elapsed() < Duration::from_millis(250) {
            timed();
            count += 1;
        }
        run_ns.push(started.elapsed().as_nanos() / u128::from(count));
        iterations.push(count);
    }
    let peak_rss_kib = peak_rss_kib();

    let tier = NativeTier {
        program: &program,
        native: &native,
    };
    let native_observed = observe(&session, &units, &file, Some(tier));
    let vm_observed = observe(&session, &units, &file, None);

    wizc::memory::reset_runtime_counters();
    observe(&session, &units, &file, None);
    let vm_counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    wizc::native::reset_transitions();
    wizc::memory::reset_runtime_counters();
    let counted = observe(&session, &units, &file, Some(tier));
    let native_counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    let region_frees = wizc::native::transitions().region_frees;
    if counted != native_observed {
        return Err("a counted native run changed its output".to_string());
    }

    println!(
        "{}",
        serde_json::to_string(&Report {
            program: path.to_string_lossy().to_string(),
            experiment: name,
            agrees_with_vm: vm_observed == native_observed,
            vm: vm_observed,
            native: native_observed,
            hot_paths,
            sites: format!("{:?}", native.region_sites()),
            transitions,
            compile_ns,
            code_bytes: native.code_size(),
            run_ns,
            iterations,
            requested_bytes,
            peak_live_bytes,
            peak_rss_kib,
            vm_allocations: vm_counters.allocations,
            vm_frees: vm_counters.logical_frees,
            native_allocations: native_counters.allocations,
            native_frees: native_counters.logical_frees,
            native_counted_live: native_counters.live,
            region_frees,
        })
        .map_err(|error| error.to_string())?
    );
    Ok(())
}

#[cfg(target_family = "wasm")]
fn main() -> Result<(), String> {
    Err("the E-7 benchmark is unavailable on WebAssembly".to_string())
}

#[cfg(not(target_family = "wasm"))]
fn run_production(
    session: &Session,
    units: &[ModuleUnit<'_>],
    program: &Program,
    native: &NativeProgram,
) -> String {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 0, &mut stdout, &mut stderr);
    let outcome = wizc::vm::run_main_on(
        &session.checked,
        units,
        &Launch::unflagged(&session.checked),
        &mut driver,
        ExecutionProfile::default(),
        Some(NativeTier { program, native }),
    );
    drop(driver);
    format!(
        "{}{}{:?}{}",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr),
        outcome.failure,
        outcome.code
    )
}

#[cfg(not(target_family = "wasm"))]
fn observe(
    session: &Session,
    units: &[ModuleUnit<'_>],
    file: &str,
    tier: Option<NativeTier<'_>>,
) -> Observed {
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(wizc::interp::eval::TEST_SEED, profile);
    driver.strategy = ScheduleStrategy::Fifo;
    driver.roots.insert("/".to_string());
    driver.args = vec![file.to_string()];
    let outcome = wizc::vm::run_main_on(
        &session.checked,
        units,
        &Launch::unflagged(&session.checked),
        &mut driver,
        profile,
        tier,
    );
    let mut stderr = driver.stderr.clone();
    if let Some(message) = outcome.failure.or(outcome.entry_error) {
        stderr.push_str(&message);
        stderr.push('\n');
    }
    Observed {
        stdout: driver.stdout.clone(),
        stderr,
        exit: outcome.code,
    }
}

#[cfg(not(target_family = "wasm"))]
fn peak_rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("VmHWM:"))
                .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        })
        .unwrap_or(0)
}
