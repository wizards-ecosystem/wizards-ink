//! The audit suite's qualification record (`evals/leetcode/qualification.json`).
//! Solver and driver check clean, and the driver answers its recorded example on the tree walker and the VM.

use std::path::{Path, PathBuf};

use serde_json::Value;
use wizc::authority::Launch;
use wizc::interp;
use wizc::project;
use wizc::runtime::ProductionDriver;
use wizc::vm;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn record() -> Value {
    let path = repo().join("evals/leetcode/qualification.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    serde_json::from_str(&text).expect("qualification record is JSON")
}

fn text(value: &Value, key: &str) -> String {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` must be a string in {value}"))
        .to_string()
}

fn clean(path: &Path) -> Result<(), String> {
    let source = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let formatted = wizc::fmt::format(&source).map_err(|error| format!("{error:?}"))?;
    if formatted != source {
        return Err("not in canonical format".to_string());
    }
    let modules = project::with_prelude(vec![
        project::analyze_source("main", &path.display().to_string(), source)
            .map_err(|error| error.to_string())?,
    ])
    .map_err(|error| error.to_string())?;
    let mut diagnostics = Vec::new();
    for module in &modules {
        diagnostics.extend(
            module
                .syntax_diagnostics()
                .iter()
                .map(|diagnostic| format!("[{}] {}", diagnostic.code, diagnostic.message)),
        );
    }
    let checked = project::check_modules(&modules, 0).map_err(|error| error.to_string())?;
    for tables in checked.module_tables() {
        diagnostics.extend(
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| format!("[{}] {}", diagnostic.code, diagnostic.message)),
        );
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics.join("\n"))
    }
}

/// What the driver prints for one input line, on the tree walker then the VM.
fn answers(driver: &Path, input: &Path) -> Vec<Result<String, String>> {
    let source = std::fs::read_to_string(driver).expect("readable driver");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", &driver.display().to_string(), source)
            .expect("driver analyzes"),
    ])
    .expect("driver loads");
    let checked = project::check_modules(&modules, 0).expect("driver checks");
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&checked);
    [true, false]
        .into_iter()
        .map(|tree| {
            let args = vec![driver.display().to_string(), input.display().to_string()];
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut production = ProductionDriver::new(args, 0, &mut stdout, &mut stderr);
            let outcome = if tree {
                interp::run_main_with_driver(&checked, &units, &launch, &mut production)
            } else {
                vm::run_main_with_driver(&checked, &units, &launch, &mut production)
            };
            drop(production);
            if outcome.code == 0 && outcome.failure.is_none() {
                Ok(String::from_utf8_lossy(&stdout).into_owned())
            } else {
                Err(format!(
                    "exit {}: {:?} {}",
                    outcome.code,
                    outcome.failure,
                    String::from_utf8_lossy(&stderr)
                ))
            }
        })
        .collect()
}

#[test]
fn a_sample_of_the_qualified_solutions_checks_clean_and_answers_its_recorded_example() {
    pinned_solutions_hold(10);
}

#[test]
#[ignore = "every qualified solution, run by the nightly soak"]
fn every_qualified_solution_checks_clean_and_answers_its_recorded_example() {
    pinned_solutions_hold(1);
}

fn pinned_solutions_hold(every: usize) {
    let record = record();
    let scratch = std::env::temp_dir().join(format!("wizzy-leetcode-pins-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("scratch directory");
    let mut failures = Vec::new();
    for entry in record["selectedEntries"]
        .as_array()
        .expect("selected entries")
        .iter()
        .step_by(every)
    {
        let id = &entry["id"];
        let problem = repo().join(text(&entry["source"], "path"));
        let driver = repo().join(text(&entry["drivers"]["wzi"], "path"));
        for path in [&problem, &driver] {
            if let Err(error) = clean(path) {
                failures.push(format!("LC{id} {}: {error}", path.display()));
            }
        }
        let pin = &entry["pin"];
        let input = scratch.join(format!("lc{id}.txt"));
        std::fs::write(&input, format!("{}\n", text(pin, "input"))).expect("pin input");
        let expected = format!("{}\n", text(pin, "output"));
        let driver_for_thread = driver.clone();
        let answered = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || answers(&driver_for_thread, &input))
            .expect("spawn")
            .join();
        match answered {
            Ok(outcomes) => {
                for (backend, outcome) in ["tree walker", "vm"].iter().zip(outcomes) {
                    match outcome {
                        Ok(output) if output == expected => {}
                        Ok(output) => failures.push(format!(
                            "LC{id} {backend}: answered {output:?}, recorded {expected:?}"
                        )),
                        Err(error) => failures.push(format!("LC{id} {backend}: {error}")),
                    }
                }
            }
            Err(_) => failures.push(format!("LC{id}: the compiler or a backend panicked")),
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
