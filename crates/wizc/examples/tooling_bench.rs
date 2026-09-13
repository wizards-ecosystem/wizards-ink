use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};
use wizc::QueryCounts;
use wizc::api::Session;

fn timed<T>(work: impl FnOnce() -> T) -> (T, u128) {
    let started = Instant::now();
    let value = work();
    (value, started.elapsed().as_nanos())
}

fn delta(after: QueryCounts, before: QueryCounts) -> Value {
    json!({
        "lex": after.lex - before.lex,
        "parse": after.parse - before.parse,
        "lower": after.lower - before.lower,
        "analyze": after.analyze - before.analyze,
        "check": after.check - before.check,
    })
}

fn file_ending(session: &Session, ending: &str) -> String {
    session
        .files()
        .expect("file query completes")
        .into_iter()
        .find(|file| file.replace('\\', "/").ends_with(ending))
        .unwrap_or_else(|| panic!("project has {ending}"))
}

fn insert_after_function_open(source: &str, name: &str) -> String {
    let function = source
        .find(name)
        .unwrap_or_else(|| panic!("source has {name}"));
    let open = source[function..]
        .find('{')
        .map(|offset| function + offset + 1)
        .expect("function has a body");
    let mut edited = source.to_string();
    edited.insert(open, '\n');
    edited
}

fn main() {
    let root = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "generated/selfhost".to_string());
    let (opened, first_check_ns) = timed(|| Session::open_project(Path::new(&root)));
    let mut session = opened.expect("project loads");
    let checker = file_ending(&session, "/src/checker.wzi");
    let diagnostics = file_ending(&session, "/src/diagnostics.wzi");

    let checker_source = session
        .source(&checker)
        .expect("source query completes")
        .expect("checker is open")
        .to_string();
    let before_noop = session.query_counts();
    let (_, no_op_recheck_ns) = timed(|| {
        assert!(
            session
                .edit(&checker, checker_source.clone())
                .expect("no-op edit compiles")
        );
        session.diagnostics()
    });
    let after_noop = session.query_counts();

    let checker_edited = insert_after_function_open(&checker_source, "pub fn check(");
    let before_function = session.query_counts();
    let (_, function_edit_ns) = timed(|| {
        assert!(
            session
                .edit(&checker, checker_edited)
                .expect("function edit compiles")
        )
    });
    let after_function = session.query_counts();

    let type_offset = session
        .source(&checker)
        .expect("source query completes")
        .expect("edited checker is open")
        .find("depth - 1")
        .expect("integer expression remains") as u32;
    let (type_at, type_at_after_edit_ns) = timed(|| {
        session
            .type_at(&checker, type_offset + 1)
            .expect("type query completes")
    });

    let diagnostics_source = session
        .source(&diagnostics)
        .expect("source query completes")
        .expect("diagnostics is open")
        .to_string();
    let diagnostics_edited = insert_after_function_open(&diagnostics_source, "pub fn lex_error(");
    let before_imported = session.query_counts();
    let (_, imported_edit_ns) = timed(|| {
        assert!(
            session
                .edit(&diagnostics, diagnostics_edited)
                .expect("imported edit compiles")
        )
    });
    let after_imported = session.query_counts();

    let fit_offset = session
        .source(&checker)
        .expect("source query completes")
        .expect("checker remains open")
        .find("report(&c, diag.")
        .map(|offset| offset + "report(&c, ".len())
        .expect("completion gap remains") as u32;
    let (fits, fits_ns) = timed(|| session.fits(&checker, fit_offset));
    let fits = fits.expect("completion compiles");

    let rename_offset = session
        .source(&checker)
        .expect("source query completes")
        .expect("checker remains open")
        .find("report(c:")
        .expect("checker has report") as u32;
    let (renamed, project_rename_ns) =
        timed(|| session.rename(&checker, rename_offset + 1, "record_diagnostic"));
    let renamed = renamed.expect("project rename succeeds");

    println!(
        "{}",
        serde_json::to_string(&json!({
            "project": root,
            "source_files": session.files().expect("file query completes").len(),
            "source_bytes": session.modules.iter().filter(|module| !module.is_prelude()).map(|module| module.source.len()).sum::<usize>(),
            "first_check_ns": first_check_ns,
            "no_op_recheck_ns": no_op_recheck_ns,
            "no_op_query_delta": delta(after_noop, before_noop),
            "function_edit_ns": function_edit_ns,
            "function_edit_query_delta": delta(after_function, before_function),
            "type_at_after_edit_ns": type_at_after_edit_ns,
            "type_at": type_at,
            "imported_module_edit_ns": imported_edit_ns,
            "imported_module_query_delta": delta(after_imported, before_imported),
            "fits_ns": fits_ns,
            "fits_expected": fits.as_ref().map(|answer| &answer.expected),
            "fits_candidates": fits.as_ref().map_or(0, |answer| answer.fits.len()),
            "project_rename_ns": project_rename_ns,
            "rename_files": renamed.edits.len(),
            "rename_edits": renamed.edits.iter().map(|file| file.edits.len()).sum::<usize>(),
        }))
        .expect("measurement serializes")
    );
}
