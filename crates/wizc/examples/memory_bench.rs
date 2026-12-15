#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::time::{Duration, Instant};

#[cfg(not(target_family = "wasm"))]
use wizc::api::Session;
#[cfg(not(target_family = "wasm"))]
use wizc::interp::ModuleUnit;
#[cfg(not(target_family = "wasm"))]
use wizc::project;
#[cfg(not(target_family = "wasm"))]
use wizexec::runtime::ProductionDriver;

#[cfg(not(target_family = "wasm"))]
#[derive(serde::Serialize)]
struct Report {
    implementation: &'static str,
    elapsed_ns: u128,
    iterations: u64,
    output: String,
    counters: wizexec::interp::heap::RuntimeCounters,
}

#[cfg(not(target_family = "wasm"))]
fn main() -> Result<(), String> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| "usage: memory_bench <program.wzi>".to_string())?;
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let modules = vec![
        project::analyze_source("main", &path.to_string_lossy(), source)
            .map_err(|error| error.to_string())?,
    ];
    let session = Session::from_modules(modules, 0).map_err(|error| error.to_string())?;
    let diagnostics = session.diagnostics().map_err(|error| error.to_string())?;
    if !diagnostics.is_empty() {
        return Err(format!("benchmark does not check: {diagnostics:?}"));
    }
    let units: Vec<ModuleUnit<'_>> = session.modules.iter().map(|module| module.unit()).collect();
    let program =
        wizc::vm::compile_mono(&session.checked, &units).map_err(|error| error.to_string())?;
    if std::env::var_os("WIZZY_BENCH_DUMP").is_some() {
        dump_bodies(&program);
    }
    let record = wizexec::authority::record::LaunchRecord {
        launch: wizexec::authority::Launch::unflagged_for(&program),
        profile: wizexec::execution::ExecutionProfile::default(),
    };
    let native = wizgen::load(&program, &record)?;

    run(&native)?;
    wizc::memory::stop_runtime_counters();
    let started = Instant::now();
    let mut iterations = 0;
    let output = loop {
        let output = run(&native)?;
        iterations += 1;
        if started.elapsed() >= Duration::from_millis(250) {
            break output;
        }
    };
    let elapsed_ns = started.elapsed().as_nanos() / u128::from(iterations);
    wizc::memory::reset_runtime_counters();
    let evidence = run(&native)?;
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    if evidence != output {
        return Err("instrumented execution changed benchmark output".to_string());
    }
    println!(
        "{}",
        serde_json::to_string(&Report {
            implementation: "wizzy-native",
            elapsed_ns,
            iterations,
            output,
            counters,
        })
        .map_err(|error| error.to_string())?
    );
    Ok(())
}

#[cfg(target_family = "wasm")]
fn main() -> Result<(), String> {
    Err("the native memory benchmark is unavailable on WebAssembly".to_string())
}

#[cfg(not(target_family = "wasm"))]
fn dump_bodies(program: &wizir::code::Program) {
    for (body_id, body) in program.bodies().iter().enumerate() {
        eprintln!("body {body_id} {}", body.name);
        eprintln!("register representations: {:?}", body.typing.reps);
        for (pc, op) in body.code.iter().enumerate() {
            eprintln!("{pc:04} {op:?}");
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn run(native: &wizgen::Loaded<'_>) -> Result<String, String> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 0, &mut stdout, &mut stderr);
    let (program, code, record) = native.run_inputs();
    let outcome = wizbin::run_program::<wizbin::Core>(program, code, record, &mut driver);
    drop(driver);
    if let Some(failure) = outcome.failure.or(outcome.entry_error) {
        return Err(format!("benchmark program failed: {failure}"));
    }
    String::from_utf8(stdout).map_err(|error| error.to_string())
}
