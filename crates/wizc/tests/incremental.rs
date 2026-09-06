//! The query spine gives the same answers as a fresh database.
//!
//! Batch compilation and serve/LSP/MCP now reach the database through
//! [`Session`]. These tests pin the required result and invalidation boundaries:
//! an incremental answer equals a fresh one, and unchanged modules keep their
//! frontend work.

use wizc::api::Session;
use wizc::project::analyze_source;
use wizc::{QueryCounts, RootDatabase, Setter, SourceFile, lex, parse};

const V1: &str = include_str!("fixtures/embedded/programs/incremental/module-01.wzi");
const V2: &str = include_str!("fixtures/embedded/syntax-errors/incremental/module-02.wzi");
const SESSION_FIRST: &str =
    include_str!("fixtures/embedded/programs/incremental/session_edit-01.wzi");
const SESSION_SECOND: &str =
    include_str!("fixtures/embedded/programs/incremental/session_edit-02.wzi");
const IMPORTING: &str = include_str!("fixtures/embedded/programs/incremental/imported_edit-01.wzi");
const IMPORTED_FIRST: &str =
    include_str!("fixtures/embedded/programs/incremental/imported_edit-02.wzi");
const IMPORTED_SECOND: &str =
    include_str!("fixtures/embedded/programs/incremental/imported_edit-03.wzi");
const UNFINISHED: &str = include_str!(
    "fixtures/embedded/syntax-errors/queries/unfinished_programs_remain_queryable-01.wzi"
);
const CURSOR_HOLE: &str = include_str!(
    "fixtures/embedded/programs/holes/the_cursor_is_a_hole_even_where_none_is_written-01.wzi"
);

fn fresh(text: &str) -> (String, String) {
    let db = RootDatabase::default();
    let file = SourceFile::new(&db, "main.wzi".to_string(), text.to_string());
    (
        format!("{:?}", lex(&db, file).unwrap()),
        format!("{:?}", parse(&db, file).unwrap()),
    )
}

#[test]
fn an_edit_gives_what_a_fresh_database_gives() {
    let db = RootDatabase::default();
    let file = SourceFile::new(&db, "main.wzi".to_string(), V1.to_string());
    let before = (
        format!("{:?}", lex(&db, file).unwrap()),
        format!("{:?}", parse(&db, file).unwrap()),
    );
    assert_eq!(before, fresh(V1));

    // Edit to something that does not parse, which is the normal state of a
    // file being typed into.
    let mut db = db;
    file.set_text(&mut db).to(V2.to_string());
    let after = (
        format!("{:?}", lex(&db, file).unwrap()),
        format!("{:?}", parse(&db, file).unwrap()),
    );
    assert_eq!(after, fresh(V2));
    assert_ne!(after, before, "the edit changed nothing");

    // And reverting reproduces the original exactly, rather than something
    // that merely looks like it.
    file.set_text(&mut db).to(V1.to_string());
    assert_eq!(
        (
            format!("{:?}", lex(&db, file).unwrap()),
            format!("{:?}", parse(&db, file).unwrap())
        ),
        before
    );
}

fn delta(after: QueryCounts, before: QueryCounts) -> QueryCounts {
    QueryCounts {
        lex: after.lex - before.lex,
        parse: after.parse - before.parse,
        lower: after.lower - before.lower,
        analyze: after.analyze - before.analyze,
        check: after.check - before.check,
    }
}

#[test]
fn a_session_routes_edits_through_the_query_spine() {
    let mut session = Session::from_modules(
        vec![analyze_source("main", "main.wzi", SESSION_FIRST.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let opened = session.query_counts();

    assert!(session.edit("main.wzi", SESSION_FIRST.to_string()).unwrap());
    assert_eq!(
        session.query_counts(),
        opened,
        "a no-op edit recomputed queries"
    );

    assert!(
        session
            .edit("main.wzi", SESSION_SECOND.to_string())
            .unwrap()
    );
    assert_eq!(
        delta(session.query_counts(), opened),
        QueryCounts {
            lex: 1,
            parse: 1,
            lower: 1,
            analyze: 1,
            check: 1,
        }
    );

    let fresh = Session::from_modules(
        vec![analyze_source("main", "main.wzi", SESSION_SECOND.to_string()).unwrap()],
        0,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(session.diagnostics()).expect("incremental diagnostics"),
        serde_json::to_value(fresh.diagnostics()).expect("fresh diagnostics")
    );
}

#[test]
fn an_imported_module_edit_invalidates_only_its_frontend_queries() {
    let mut session = Session::from_modules(
        vec![
            analyze_source("main", "main.wzi", IMPORTING.to_string()).unwrap(),
            analyze_source("values", "values.wzi", IMPORTED_FIRST.to_string()).unwrap(),
        ],
        0,
    )
    .unwrap();
    let opened = session.query_counts();
    assert!(
        session
            .edit("values.wzi", IMPORTED_SECOND.to_string())
            .unwrap()
    );
    assert_eq!(
        delta(session.query_counts(), opened),
        QueryCounts {
            lex: 1,
            parse: 1,
            lower: 1,
            analyze: 1,
            check: 1,
        },
        "the global checker reruns, but unchanged modules must not be re-analyzed"
    );
}

#[test]
fn unfinished_programs_still_return_semantic_diagnostics() {
    let session = Session::from_modules(
        vec![analyze_source("main", "main.wzi", UNFINISHED.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let codes: Vec<_> = session
        .diagnostics()
        .into_iter()
        .map(|diagnostic| diagnostic.diagnostic.code)
        .collect();

    assert!(codes.contains(&"unknown-module"));
    assert!(codes.contains(&"expected-expression"));
    assert!(codes.contains(&"hole"));
}

#[test]
fn speculative_queries_finish_without_mutating_the_live_database() {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let session = Session::from_modules(
            vec![analyze_source("main", "main.wzi", CURSOR_HOLE.to_string()).unwrap()],
            0,
        )
        .unwrap();
        let counts = session.query_counts();
        let at = (CURSOR_HOLE
            .find("let n: Int = ")
            .expect("fixture has typed gap")
            + "let n: Int = ".len()) as u32;
        let imports = session
            .local_imports_after_edit("main.wzi", format!("{CURSOR_HOLE}\n"))
            .unwrap();
        let expected = session.expected_type("main.wzi", at).unwrap();
        let fits = session
            .fits("main.wzi", at)
            .unwrap()
            .map(|answer| answer.expected);
        send.send((imports, expected, fits, session.query_counts() == counts))
            .expect("test receiver remains");
    });

    let (imports, expected, fits, unchanged) = receive
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("speculative queries must not wait on a live database clone");
    assert_eq!(imports, Some(Vec::new()));
    assert_eq!(expected.as_deref(), Some("Int"));
    assert_eq!(fits.as_deref(), Some("Int"));
    assert!(unchanged, "speculation changed live query counters");
}
