//! The compiler scalability measurement behind `benchmarks/scale`.
//!
//! Generates a synthetic project of the requested size, opens it through the
//! public session API and times the operations the roadmap's scale gate names,
//! printing one JSON object. Every number is one sample on the machine that ran
//! it; the retained records say which.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wizc::api::Session;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

/// Function groups per generated library module.
const GROUPS_PER_MODULE: usize = 70;

fn timed<T>(work: impl FnOnce() -> T) -> (T, u128) {
    let started = Instant::now();
    let value = work();
    (value, started.elapsed().as_nanos())
}

/// One library module: a struct, its constructor and two functions per group,
/// each group calling the one before it.
fn library(index: usize) -> String {
    let mut source = String::new();
    for group in 0..GROUPS_PER_MODULE {
        let previous = group.checked_sub(1);
        let _ = writeln!(source, "pub struct Rec{group} {{");
        let _ = writeln!(source, "    id: Int");
        let _ = writeln!(source, "    label: String");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
        let _ = writeln!(source, "pub fn make{group}(id: Int) -> Rec{group} {{");
        let _ = writeln!(source, "    Rec{group}(id: id, label: \"record\")");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
        let _ = writeln!(source, "pub fn step{group}(x: Int) -> Int {{");
        let _ = writeln!(source, "    let y = x + {}", group + index);
        let _ = writeln!(source, "    if y > 0 {{ y * 2 }} else {{ y - 1 }}");
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
        let _ = writeln!(source, "pub fn chain{group}(x: Int) -> Int {{");
        match previous {
            Some(previous) => {
                let _ = writeln!(source, "    step{group}(chain{previous}(x))");
            }
            None => {
                let _ = writeln!(source, "    step{group}(make{group}(x).id)");
            }
        }
        let _ = writeln!(source, "}}");
        let _ = writeln!(source);
    }
    source.pop();
    source
}

fn entry(modules: usize) -> String {
    let mut source = String::new();
    for module in 0..modules {
        let _ = writeln!(source, "import lib{module} as lib{module}");
    }
    let _ = writeln!(source);
    let _ = writeln!(source, "fn main() uses io {{");
    let _ = writeln!(source, "    var total = 0");
    for module in 0..modules {
        let last = GROUPS_PER_MODULE - 1;
        let _ = writeln!(source, "    total += lib{module}.chain{last}({module})");
    }
    let _ = writeln!(source, "    print(\"{{total}}\")");
    let _ = writeln!(source, "}}");
    source
}

struct Project {
    root: PathBuf,
    modules: usize,
    lines: usize,
    bytes: usize,
}

fn write_project(target_lines: usize) -> Project {
    let per_module = library(0).lines().count();
    let modules = target_lines.div_ceil(per_module).max(1);
    let root = std::env::temp_dir().join(format!("wizzy-scale-{}", std::process::id()));
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("scratch project directory");
    let mut lines = 0;
    let mut bytes = 0;
    for module in 0..modules {
        let source = library(module);
        lines += source.lines().count();
        bytes += source.len();
        std::fs::write(src.join(format!("lib{module}.wzi")), source).expect("library module");
    }
    let main = entry(modules);
    lines += main.lines().count();
    bytes += main.len();
    std::fs::write(src.join("main.wzi"), main).expect("entry module");
    Project {
        root,
        modules: modules + 1,
        lines,
        bytes,
    }
}

fn file_ending(session: &Session, ending: &str) -> String {
    session
        .files()
        .expect("file query completes")
        .into_iter()
        .find(|file| file.replace('\\', "/").ends_with(ending))
        .unwrap_or_else(|| panic!("project has {ending}"))
}

fn failure(error: &CompilerError) -> Value {
    json!({ "code": error.code(), "message": error.to_string() })
}

/// Opens the project on another thread and withdraws the request once it has
/// started; the latency is the time from the cancellation to the answer.
fn cancellation(root: &Path) -> Value {
    let request = CompilerRequest::new(CompilerProfile::default());
    let handle = request.cancel_handle();
    let root = root.to_path_buf();
    let worker = std::thread::spawn(move || {
        let started = Instant::now();
        let outcome = Session::open_project_with_request(&request, &root);
        (
            outcome.map(|_| ()).map_err(|error| error.code()),
            started.elapsed().as_nanos(),
        )
    });
    std::thread::sleep(Duration::from_millis(25));
    let cancelled_at = Instant::now();
    let cancelled = handle.cancel();
    let (outcome, ran_ns) = worker.join().expect("the cancelled open returns");
    json!({
        "signalled": cancelled,
        "outcome": match outcome {
            Ok(()) => Value::String("completed".into()),
            Err(code) => Value::String(code.into()),
        },
        "answer_after_cancel_ns": cancelled_at.elapsed().as_nanos(),
        "ran_ns": ran_ns,
    })
}

fn main() {
    let target_lines: usize = std::env::args()
        .nth(1)
        .map(|value| value.parse().expect("a line count"))
        .unwrap_or(10_000);
    let project = write_project(target_lines);
    let (opened, cold_open_ns) = timed(|| Session::open_project(&project.root));
    let mut report = json!({
        "target_lines": target_lines,
        "modules": project.modules,
        "lines": project.lines,
        "source_bytes": project.bytes,
        "cold_open_ns": cold_open_ns,
    });
    let mut session = match opened {
        Ok(session) => session,
        Err(error) => {
            report["cold_open"] = failure(&error);
            report["cancellation"] = cancellation(&project.root);
            let _ = std::fs::remove_dir_all(&project.root);
            println!(
                "{}",
                serde_json::to_string(&report).expect("report serializes")
            );
            return;
        }
    };
    let errors = session
        .diagnostics()
        .expect("diagnostics query completes")
        .iter()
        .filter(|diagnostic| diagnostic.diagnostic.severity == wizc::diagnostics::Severity::Error)
        .count();
    report["cold_errors"] = json!(errors);

    let lib0 = file_ending(&session, "/src/lib0.wzi");
    let lib0_source = session
        .source(&lib0)
        .expect("source query completes")
        .expect("lib0 is open")
        .to_string();

    let before = session.query_counts();
    let (_, warm_noop_ns) = timed(|| {
        assert!(
            session
                .edit(&lib0, lib0_source.clone())
                .expect("no-op edit")
        );
        session.diagnostics()
    });
    let after = session.query_counts();
    report["warm_noop_edit_ns"] = json!(warm_noop_ns);
    report["warm_noop_checks"] = json!(after.check - before.check);

    let edited = lib0_source.replacen("let y = x + 0\n", "let y = x + 0 + 0\n", 1);
    assert_ne!(edited, lib0_source, "the edit changes the source");
    let before = session.query_counts();
    let (_, function_edit_ns) = timed(|| {
        assert!(session.edit(&lib0, edited.clone()).expect("function edit"));
        session.diagnostics()
    });
    let after = session.query_counts();
    report["function_edit_ns"] = json!(function_edit_ns);
    report["function_edit_checks"] = json!(after.check - before.check);

    let type_offset = edited.find("y * 2").expect("the expression remains") as u32;
    let (shown, type_at_ns) = timed(|| {
        session
            .type_at(&lib0, type_offset)
            .expect("type query completes")
    });
    report["type_at_ns"] = json!(type_at_ns);
    report["type_at"] = json!(shown);

    let fit_offset = edited
        .find("step0(make0(x).id)")
        .map(|offset| offset + "step0(".len())
        .expect("the call remains") as u32;
    let (fits, fits_ns) = timed(|| session.fits(&lib0, fit_offset));
    report["fits_ns"] = json!(fits_ns);
    report["fits_candidates"] = json!(fits.ok().flatten().map_or(0, |answer| answer.fits.len()));

    let (formatted, format_ns) = timed(|| session.format(&lib0));
    report["format_ns"] = json!(format_ns);
    report["format_changed"] = json!(formatted.ok().flatten().is_some_and(|text| text != edited));

    let rename_offset = edited.find("pub fn step0(").expect("step0 remains") as u32 + 7;
    let (renamed, rename_ns) = timed(|| session.rename(&lib0, rename_offset, "advance0"));
    report["rename_ns"] = json!(rename_ns);
    report["rename_edits"] = json!(
        renamed
            .as_ref()
            .map(|change| change
                .edits
                .iter()
                .map(|file| file.edits.len())
                .sum::<usize>())
            .unwrap_or(0)
    );
    report["rename_files"] = json!(renamed.map(|change| change.edits.len()).unwrap_or(0));

    report["cancellation"] = cancellation(&project.root);
    if std::env::var_os("WIZZY_SCALE_KEEP").is_some() {
        report["root"] = json!(project.root.display().to_string());
    } else {
        let _ = std::fs::remove_dir_all(&project.root);
    }
    println!(
        "{}",
        serde_json::to_string(&report).expect("report serializes")
    );
}
