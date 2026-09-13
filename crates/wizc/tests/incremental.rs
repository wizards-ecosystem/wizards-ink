//! Batch compilation and persistent tooling reach the query spine through
//! [`Session`]. These tests pin the public invalidation and result boundaries.

use wizc::QueryCounts;
use wizc::api::Session;
use wizc::project::analyze_source;

const SESSION_FIRST: &str =
    include_str!("fixtures/embedded/programs/incremental/session_edit-01.wzi");
const SESSION_SECOND: &str =
    include_str!("fixtures/embedded/programs/incremental/session_edit-02.wzi");
const VALID_MODULE: &str = include_str!("fixtures/embedded/programs/incremental/module-01.wzi");
const BROKEN_MODULE: &str =
    include_str!("fixtures/embedded/syntax-errors/incremental/module-02.wzi");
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

fn delta(after: QueryCounts, before: QueryCounts) -> QueryCounts {
    QueryCounts {
        lex: after.lex - before.lex,
        parse: after.parse - before.parse,
        lower: after.lower - before.lower,
        analyze: after.analyze - before.analyze,
        check: after.check - before.check,
    }
}

fn open(source: &str) -> Session {
    Session::from_modules(
        vec![analyze_source("main", "main.wzi", source.to_string()).unwrap()],
        0,
    )
    .unwrap()
}

fn frontend_snapshot(session: &Session) -> (String, String, String, String) {
    let module = &session.modules[session.index_of("main.wzi").unwrap().unwrap()];
    (
        format!("{:?}", module.lexed),
        format!("{:?}", module.parsed),
        format!("{:?}", module.ast()),
        format!("{:?}", session.diagnostics().unwrap()),
    )
}

#[test]
fn a_broken_edit_and_revert_match_fresh_compilation() {
    let mut session = open(VALID_MODULE);
    let original = frontend_snapshot(&session);
    assert_eq!(original, frontend_snapshot(&open(VALID_MODULE)));

    assert!(session.edit("main.wzi", BROKEN_MODULE.to_string()).unwrap());
    let broken = frontend_snapshot(&session);
    assert_eq!(broken, frontend_snapshot(&open(BROKEN_MODULE)));
    assert_ne!(broken, original);

    assert!(session.edit("main.wzi", VALID_MODULE.to_string()).unwrap());
    assert_eq!(frontend_snapshot(&session), original);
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
        serde_json::to_value(session.diagnostics().unwrap()).expect("incremental diagnostics"),
        serde_json::to_value(fresh.diagnostics().unwrap()).expect("fresh diagnostics")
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
        .unwrap()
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
