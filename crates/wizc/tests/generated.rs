//! The generated-corpus harness ([ADR-0041](../../../docs/decisions/0041-evidence-source.md)).
//!
//! Every "revisit if" in the corpus asks for the same evidence: *a program that
//! should work and does not*. Nothing produces it. The acceptance corpus is
//! seventeen programs written by the language's own designers as design tests,
//! and adoption is deliberately not the success metric — so the condition that
//! reopens a decision can never fire, and a design error that would surface in
//! the hundredth program cannot surface in seventeen written to demonstrate the
//! design.
//!
//! This is where that evidence comes from. Agents write Wizzy against the spec,
//! the compiler's queries and its diagnostics — the situation a new user is in,
//! and *not* the situation of someone with the examples in front of them. This
//! file is the other half: it runs what comes back through the whole toolchain
//! on both backends, and sorts what fails.
//!
//! It is deliberately not a `wzi` command. Generation needs an agent, which a
//! compiler is not, and this half needs no user.
//!
//! ## The population
//!
//! Programs live in `generated/programs/*.wzi`, which is **not checked in**:
//! it is a stress population, not an acceptance corpus, and a program that
//! exposes a real defect graduates into `examples/` individually with a human
//! reason attached ([ADR-0016](../../../docs/decisions/0016-corpus-split-and-gates.md)).
//! With no population present every test here passes and says so — the harness
//! is the instrument, and an instrument with nothing to measure is not a
//! failure.

use std::path::{Path, PathBuf};

use wizc::project::{self, ModuleData};
use wizc::{fmt, interp, vm};

/// What running one program through the toolchain found.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// Checks, formats, runs, and both backends agree.
    Passes,
    /// The compiler crashed. Always a compiler bug — bucket 1.
    Crashed(String),
    /// The two backends printed different things. Bucket 1.
    BackendsDisagree { vm: String, tree_walk: String },
    /// `wzi fmt` refused its own output, or was not idempotent. Bucket 1.
    FormatterBug(String),
    /// The compiler rejected it. Bucket 2 or 3, and which one is a judgement:
    /// the codes are recorded so that a pattern across many programs is
    /// visible, because one rejection is a user error and forty of the same
    /// code is a finding about the language.
    Rejected(Vec<String>),
    /// It ran and panicked. Usually the program's own fault; recorded because
    /// a panic the diagnostics could have prevented is bucket 2.
    Panicked(String),
}

impl Verdict {
    /// Whether this is a defect in the toolchain rather than in the program.
    ///
    /// The three buckets ADR-0041 asks for are a compiler bug, a diagnostic
    /// that did not teach, and *the language made this hard to say*. Only the
    /// first is mechanically decidable, and this is that decision; the other
    /// two need a reader, which is why `Rejected` carries its codes.
    fn is_compiler_bug(&self) -> bool {
        matches!(
            self,
            Verdict::Crashed(_) | Verdict::BackendsDisagree { .. } | Verdict::FormatterBug(_)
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
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "wzi"))
        .collect();
    out.sort();
    out
}

/// A guest program gets its own stack, the way `wzi run` gives it one — and
/// its own thread, so that a compiler that panics on one program is a finding
/// about that program rather than the end of the run.
///
/// This is the point of a stress population: the programs that break the
/// compiler are the ones worth having, and a harness that dies on the first
/// one collects nothing.
fn on_big_stack<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> std::thread::Result<T> {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("harness thread")
        .join()
}

/// What a caught panic said, as far as it can be recovered.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "a panic with no message".to_string())
}

fn modules(source: &str) -> Vec<ModuleData> {
    project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )])
}

fn units(modules: &[ModuleData]) -> Vec<interp::ModuleUnit<'_>> {
    modules
        .iter()
        .map(|m| interp::ModuleUnit {
            name: m.name.clone(),
            path: m.path.clone(),
            source: &m.source,
            ast: &m.lowered.module,
        })
        .collect()
}

/// One program, through everything.
fn judge(source: &str) -> Verdict {
    // The formatter first: it is the only stage whose failure is always the
    // toolchain's, because it is the compiler reading what the compiler wrote.
    match fmt::format(source) {
        Ok(once) => match fmt::format(&once) {
            Ok(twice) if twice != once => {
                return Verdict::FormatterBug("formatting is not idempotent".to_string());
            }
            Err(found) => {
                return Verdict::FormatterBug(format!(
                    "the formatter's own output does not format: {:?}",
                    found.iter().map(|d| d.code).collect::<Vec<_>>()
                ));
            }
            _ => {}
        },
        Err(found) => {
            // A file that does not parse is rejected, not a formatter bug.
            if found.iter().any(|d| d.code == "fmt-unstable") {
                return Verdict::FormatterBug("`wzi fmt` refused this file".to_string());
            }
        }
    }

    let source = source.to_string();
    let checked = on_big_stack(move || {
        let modules = modules(&source);
        let mut codes: Vec<String> = Vec::new();
        for module in &modules {
            codes.extend(
                module
                    .syntax_diagnostics()
                    .iter()
                    .map(|d| d.code.to_string()),
            );
        }
        let checked = project::check_modules(&modules, 0);
        for tables in &checked.module_tables {
            codes.extend(tables.diagnostics.iter().map(|d| d.code.to_string()));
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
    });

    let (vm_result, vm_out, tw_result, tw_out) = match checked {
        Ok(Ok(ran)) => ran,
        Ok(Err(codes)) => return Verdict::Rejected(codes),
        Err(payload) => return Verdict::Crashed(panic_message(payload.as_ref())),
    };

    // Green threads are the VM's alone, and the tree-walker says so rather
    // than pretending: a program it refuses on those grounds is not a
    // divergence, and treating it as one would have the harness cry wolf on
    // every concurrent program forever.
    let refused = |result: &Result<(), String>| matches!(result, Err(message) if message.contains(interp::VM_ONLY));
    if refused(&tw_result) {
        return match vm_result {
            Ok(()) => Verdict::Passes,
            Err(panic) => Verdict::Panicked(panic),
        };
    }

    // The differential gate, on a population nobody curated. A program that
    // runs on one backend and not the other is the clearest kind of finding
    // there is: the two are supposed to be the same language.
    if vm_out != tw_out {
        return Verdict::BackendsDisagree {
            vm: vm_out,
            tree_walk: tw_out,
        };
    }
    match (vm_result, tw_result) {
        (Err(a), Err(b)) if a != b => Verdict::BackendsDisagree {
            vm: a,
            tree_walk: b,
        },
        (Err(a), Ok(())) | (Ok(()), Err(a)) => Verdict::BackendsDisagree {
            vm: a,
            tree_walk: "no panic".to_string(),
        },
        (Err(a), Err(_)) => Verdict::Panicked(a),
        (Ok(()), Ok(())) => Verdict::Passes,
    }
}

#[test]
fn the_generated_population_is_triaged() {
    let programs = population();
    if programs.is_empty() {
        // Nothing to measure. See this file's header: the population is not
        // checked in, and its absence is not a failure.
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
        match judge(&source) {
            Verdict::Passes => passing += 1,
            Verdict::Rejected(codes) => rejected.push((name, codes)),
            Verdict::Panicked(_) => passing += 1,
            other => {
                assert!(other.is_compiler_bug());
                bugs.push(format!("{name}: {other:?}"));
            }
        }
    }

    // Bucket 1 fails the build. A crash, a backend divergence or a formatter
    // that will not read its own output is a defect in the toolchain whatever
    // the program was trying to say.
    assert!(
        bugs.is_empty(),
        "{} of {} generated programs found a compiler bug:\n{}",
        bugs.len(),
        programs.len(),
        bugs.join("\n")
    );

    // Buckets 2 and 3 do not fail the build — they are evidence, and which
    // bucket a rejection belongs in is a judgement a reader makes. What the
    // harness owes is the pattern: forty programs rejected for one code is a
    // finding about the language, and one is a user error.
    eprintln!(
        "generated corpus: {passing} of {} pass, {} rejected",
        programs.len(),
        rejected.len()
    );
    for (name, codes) in &rejected {
        eprintln!("  {name}: {}", codes.join(", "));
    }
}

/// The harness itself works, whether or not a population is present.
///
/// Without this, an empty `generated/` would make every run green and nothing
/// would ever have been tested — which is the failure mode the instrument
/// exists to avoid.
#[test]
fn the_harness_sorts_what_it_is_given() {
    assert_eq!(
        judge(include_str!(
            "fixtures/embedded/programs/generated/the_harness_sorts_what_it_is_given-01.wzi"
        )),
        Verdict::Passes
    );

    // Rejected, with the code that says why.
    assert_eq!(
        judge(include_str!(
            "fixtures/embedded/programs/generated/the_harness_sorts_what_it_is_given-02.wzi"
        )),
        Verdict::Rejected(vec!["type-mismatch".to_string()])
    );

    // A program that runs and panics is the program's business, not the
    // toolchain's.
    assert!(matches!(
        judge(include_str!(
            "fixtures/embedded/programs/generated/the_harness_sorts_what_it_is_given-03.wzi"
        )),
        Verdict::Passes | Verdict::Panicked(_)
    ));

    // And a syntax error is a rejection, not a formatter bug.
    assert!(matches!(
        judge(include_str!(
            "fixtures/embedded/syntax-errors/generated/the_harness_sorts_what_it_is_given-04.wzi"
        )),
        Verdict::Rejected(_)
    ));
}
