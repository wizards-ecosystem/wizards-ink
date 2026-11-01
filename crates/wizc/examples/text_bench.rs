#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::time::{Duration, Instant};

#[cfg(not(target_family = "wasm"))]
use wizc::check::Checked;
#[cfg(not(target_family = "wasm"))]
use wizc::check::types::FnId;
#[cfg(not(target_family = "wasm"))]
use wizc::interp::ModuleUnit;
#[cfg(not(target_family = "wasm"))]
use wizc::project::{self, ModuleData};
#[cfg(not(target_family = "wasm"))]
use wizc::runtime::ProductionDriver;
#[cfg(not(target_family = "wasm"))]
use wizc::vm;

#[cfg(not(target_family = "wasm"))]
const USAGE: &str = "usage: text_bench <program.wzi|project-dir> <tree|vm>";

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
enum Backend {
    Tree,
    Vm,
}

#[cfg(not(target_family = "wasm"))]
impl Backend {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "tree" => Ok(Self::Tree),
            "vm" => Ok(Self::Vm),
            _ => Err(format!(
                "unknown backend `{value}`; expected `tree` or `vm`"
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Tree => "tree-walker",
            Self::Vm => "bytecode-vm",
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(serde::Serialize)]
struct Report {
    program: String,
    implementation: &'static str,
    value_bytes: usize,
    elapsed_ns: u128,
    iterations: u64,
    output: String,
    counters: wizc::memory::RuntimeCounters,
}

#[cfg(not(target_family = "wasm"))]
fn main() -> Result<(), String> {
    let (path, backend) = arguments()?;
    let (modules, entry) = load(&path)?;
    let checked = project::check_modules(&modules, entry).map_err(|error| error.to_string())?;
    let diagnostics: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|table| &table.diagnostics)
        .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
        .collect();
    if !diagnostics.is_empty() {
        return Err(format!("benchmark does not check clean: {diagnostics:?}"));
    }
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
    let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    let main = checked
        .main_fn()
        .ok_or_else(|| "benchmark has no main".to_string())?;
    let run = || match backend {
        Backend::Tree => run_tree(&checked, &units),
        Backend::Vm => run_vm(&program, &checked, main),
    };

    let expected = run()?;
    wizc::memory::stop_runtime_counters();
    let started = Instant::now();
    let mut iterations = 0;
    let output = loop {
        let output = run()?;
        iterations += 1;
        if started.elapsed() >= Duration::from_millis(500) {
            break output;
        }
    };
    let elapsed_ns = started.elapsed().as_nanos() / u128::from(iterations);

    wizc::memory::reset_runtime_counters();
    let evidence = run()?;
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    if output != expected || evidence != expected {
        return Err("benchmark output changed between iterations".to_string());
    }

    println!(
        "{}",
        serde_json::to_string(&Report {
            program: path.to_string_lossy().into_owned(),
            implementation: backend.name(),
            value_bytes: std::mem::size_of::<wizc::interp::value::Value>(),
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
    Err("the text benchmark is unavailable on WebAssembly".to_string())
}

#[cfg(not(target_family = "wasm"))]
fn arguments() -> Result<(PathBuf, Backend), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .map(PathBuf::from)
        .ok_or_else(|| USAGE.to_string())?;
    let backend = args
        .next()
        .ok_or_else(|| USAGE.to_string())?
        .into_string()
        .map_err(|_| "backend is not Unicode".to_string())?;
    let backend = Backend::parse(&backend)?;
    if args.next().is_some() {
        return Err(USAGE.to_string());
    }
    Ok((path, backend))
}

#[cfg(not(target_family = "wasm"))]
fn load(path: &Path) -> Result<(Vec<ModuleData>, usize), String> {
    if path.is_dir() {
        project::load_project(path).map_err(|error| error.to_string())
    } else {
        let source = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        Ok((
            project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", source)
                    .map_err(|error| error.to_string())?,
            ])
            .map_err(|error| error.to_string())?,
            0,
        ))
    }
}

#[cfg(not(target_family = "wasm"))]
fn run_tree(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<String, String> {
    let mut stdout = Vec::new();
    wizc::interp::run_main(
        checked,
        units,
        vec!["text_bench".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut stdout,
    )?;
    String::from_utf8(stdout).map_err(|error| error.to_string())
}

#[cfg(not(target_family = "wasm"))]
fn run_vm(program: &vm::Program, checked: &Checked, main: FnId) -> Result<String, String> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(
        vec!["text_bench".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let result = {
        let mut machine =
            vm::Vm::new(program, checked, &mut driver).map_err(|error| error.to_string())?;
        machine.call_named_fn(main)
    };
    if let Err(panic) = result {
        return Err(panic.message);
    }
    drop(driver);
    if !stderr.is_empty() {
        return Err(String::from_utf8_lossy(&stderr).into_owned());
    }
    String::from_utf8(stdout).map_err(|error| error.to_string())
}
