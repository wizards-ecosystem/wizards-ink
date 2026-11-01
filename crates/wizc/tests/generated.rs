//! The generated-corpus harness ([ADR-0041](../../../docs/decisions/0041-evidence-source.md)): every program through the toolchain on both backends, sorted by what fails.
//! `generated/programs/*.wzi` is not checked in, so with no population every test here passes and says so ([ADR-0016](../../../docs/decisions/0016-corpus-split-and-gates.md)).

use std::path::{Path, PathBuf};

use wizc::project::{self, ModuleData};
use wizc::{fmt, interp, vm};

#[derive(PartialEq, Eq, Debug)]
enum Verdict {
    Passes,
    /// Always a compiler bug: bucket 1.
    Crashed(String),
    /// Bucket 1.
    BackendsDisagree {
        vm: String,
        tree_walk: String,
    },
    /// `wzi fmt` refused its own output, or was not idempotent. Bucket 1.
    FormatterBug(String),
    /// Bucket 2 or 3, a judgement: one rejection is a user error and forty of one code is a finding about the language.
    Rejected(Vec<String>),
    /// Usually the program's fault; recorded because a panic the diagnostics could have prevented is bucket 2.
    Panicked(String),
}

impl Verdict {
    /// Only bucket 1 of ADR-0041's three is mechanically decidable, and this is that decision; the other two need a reader.
    fn is_compiler_bug(&self) -> bool {
        matches!(
            self,
            Self::Crashed(_) | Self::BackendsDisagree { .. } | Self::FormatterBug(_)
        )
    }
}

fn population() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/programs");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    out.sort();
    out
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_string())
        })
        .unwrap_or_else(|| "a panic with no message".to_string())
}

fn modules(source: &str) -> Vec<ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap()
}

fn units(modules: &[ModuleData]) -> Vec<interp::ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn verdict(source: &str) -> Verdict {
    // The formatter first: its failure is always the toolchain's, because it is the compiler reading what the compiler wrote.
    match fmt::format(source) {
        Ok(once) => match fmt::format(&once) {
            Ok(twice) if twice != once => {
                return Verdict::FormatterBug("formatting is not idempotent".to_string());
            }
            Err(fmt::FormatError::Diagnostics(found)) => {
                return Verdict::FormatterBug(format!(
                    "the formatter's own output does not format: {:?}",
                    found
                        .iter()
                        .map(|diagnostic| diagnostic.code)
                        .collect::<Vec<_>>()
                ));
            }
            Err(fmt::FormatError::Compiler(error)) => panic!("compiler control failure: {error}"),
            _ => {}
        },
        Err(fmt::FormatError::Diagnostics(found)) => {
            // A file that does not parse is rejected, not a formatter bug.
            if found
                .iter()
                .any(|diagnostic| diagnostic.code == "fmt-unstable")
            {
                return Verdict::FormatterBug("`wzi fmt` refused this file".to_string());
            }
        }
        Err(fmt::FormatError::Compiler(error)) => panic!("compiler control failure: {error}"),
    }

    let source = source.to_string();
    let checked = std::thread::spawn(move || {
        let modules = modules(&source);
        let mut codes: Vec<String> = Vec::new();
        for module in &modules {
            codes.extend(
                module
                    .syntax_diagnostics()
                    .iter()
                    .map(|diagnostic| diagnostic.code.to_string()),
            );
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            codes.extend(
                tables
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.code.to_string()),
            );
        }
        if !codes.is_empty() {
            codes.sort();
            codes.dedup();
            return Err(codes);
        }
        let units = units(&modules);
        let mut vm_out = Vec::new();
        let vm_result = vm::run_main(
            &checked,
            &units,
            vec!["main".to_string()],
            interp::eval::TEST_SEED,
            &mut vm_out,
        );
        let mut tw_out = Vec::new();
        let tw_result = interp::run_main(
            &checked,
            &units,
            vec!["main".to_string()],
            interp::eval::TEST_SEED,
            &mut tw_out,
        );
        Ok((
            vm_result,
            String::from_utf8_lossy(&vm_out).to_string(),
            tw_result,
            String::from_utf8_lossy(&tw_out).to_string(),
        ))
    })
    .join();

    let (vm_result, vm_out, tw_result, tw_out) = match checked {
        Ok(Ok(ran)) => ran,
        Ok(Err(codes)) => return Verdict::Rejected(codes),
        Err(payload) => return Verdict::Crashed(panic_message(payload.as_ref())),
    };

    // Green threads are the VM's alone, so a program the tree-walker refuses on those grounds is not a divergence.
    let refused = |result: &Result<(), String>| matches!(result, Err(message) if message.contains(interp::VM_ONLY));
    if refused(&tw_result) {
        return match vm_result {
            Ok(()) => Verdict::Passes,
            Err(panic) => Verdict::Panicked(panic),
        };
    }

    if vm_out != tw_out {
        return Verdict::BackendsDisagree {
            vm: vm_out,
            tree_walk: tw_out,
        };
    }
    match (vm_result, tw_result) {
        (Err(vm_failure), Err(tree_failure)) if vm_failure != tree_failure => {
            Verdict::BackendsDisagree {
                vm: vm_failure,
                tree_walk: tree_failure,
            }
        }
        (Err(failure), Ok(())) | (Ok(()), Err(failure)) => Verdict::BackendsDisagree {
            vm: failure,
            tree_walk: "no panic".to_string(),
        },
        (Err(failure), Err(_)) => Verdict::Panicked(failure),
        (Ok(()), Ok(())) => Verdict::Passes,
    }
}

#[test]
fn the_generated_population_is_triaged() {
    let programs = population();
    if programs.is_empty() {
        // Nothing to measure: the population is not checked in, and its absence is not a failure.
        return;
    }

    let mut bugs: Vec<String> = Vec::new();
    let mut rejected: Vec<(String, Vec<String>)> = Vec::new();
    let mut passing = 0usize;

    for path in &programs {
        let name = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .to_string();
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        match verdict(&source) {
            Verdict::Passes => passing += 1,
            Verdict::Rejected(codes) => rejected.push((name, codes)),
            Verdict::Panicked(_) => passing += 1,
            other => {
                assert!(other.is_compiler_bug());
                bugs.push(format!("{name}: {other:?}"));
            }
        }
    }

    // Bucket 1 fails the build: a defect in the toolchain whatever the program was trying to say.
    assert!(
        bugs.is_empty(),
        "{} of {} generated programs found a compiler bug:\n{}",
        bugs.len(),
        programs.len(),
        bugs.join("\n")
    );

    // Buckets 2 and 3 do not fail the build: which bucket a rejection belongs in is a reader's judgement.
    eprintln!(
        "generated corpus: {passing} of {} pass, {} rejected",
        programs.len(),
        rejected.len()
    );
    for (name, codes) in &rejected {
        eprintln!("  {name}: {}", codes.join(", "));
    }
}

/// Without this, an empty `generated/` would make every run green and nothing would ever have been tested.
#[test]
fn the_harness_sorts_what_it_is_given() {
    assert_eq!(
        verdict(include_str!(
            "fixtures/embedded/programs/generated/the_harness_sorts_what_it_is_given-01.wzi"
        )),
        Verdict::Passes
    );

    assert_eq!(
        verdict(include_str!(
            "fixtures/embedded/programs/generated/the_harness_sorts_what_it_is_given-02.wzi"
        )),
        Verdict::Rejected(vec!["type-mismatch".to_string()])
    );

    // A program that runs and panics is the program's business, not the toolchain's.
    assert!(matches!(
        verdict(include_str!(
            "fixtures/embedded/programs/generated/the_harness_sorts_what_it_is_given-03.wzi"
        )),
        Verdict::Passes | Verdict::Panicked(_)
    ));

    assert!(matches!(
        verdict(include_str!(
            "fixtures/embedded/syntax-errors/generated/the_harness_sorts_what_it_is_given-04.wzi"
        )),
        Verdict::Rejected(_)
    ));
}
