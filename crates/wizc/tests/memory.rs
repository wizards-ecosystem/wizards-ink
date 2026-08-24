//! `wzi explain-memory`: the engine says what it decided, and nothing more.

use wizc::api::Session;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    let session = Session::from_modules(modules, 0);
    let found = session.diagnostics();
    assert!(found.is_empty(), "{:?}", found);
    session
}

const PROGRAM: &str = "\
struct Counter {
    hits: Int
}

fn bump(c: inout Counter) {
    c.hits = c.hits + 1
}

fn main() uses io {
    var xs: List<Int> = []
    xs.push(1)
    var rows = [[1], [2]]
    rows[0].push(9)
    var c = Counter(hits: 0)
    bump(&c)
    var m: Map<String, Int> = [:]
    m[\"a\"] = 1
    print(\"{xs}{rows}{c.hits}{m}\")
}
";

#[test]
fn every_inout_argument_is_threaded_rather_than_copied() {
    let report = wizc::memory::explain(&session(PROGRAM));
    let main = report
        .iter()
        .find(|entry| entry.function == "main")
        .expect("main");
    let threaded: Vec<(&str, &str)> = main
        .decisions
        .iter()
        .filter(|d| d.kind == "threaded")
        .map(|d| (d.place.as_str(), d.callee.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        threaded,
        vec![("xs", "push"), ("rows[0]", "push"), ("c", "bump")]
    );
}

#[test]
fn a_path_reports_the_hops_it_uniquifies() {
    let report = wizc::memory::explain(&session(PROGRAM));
    let main = report.iter().find(|e| e.function == "main").expect("main");
    let hops: Vec<(&str, usize)> = main
        .decisions
        .iter()
        .map(|d| (d.place.as_str(), d.hops))
        .collect();
    assert_eq!(
        hops,
        vec![("xs", 0), ("rows[0]", 1), ("c", 0), ("m[\"a\"] = 1", 1)]
    );
    // And a write through a path is a decision too, not just a `&` argument.
    let bump = report.iter().find(|e| e.function == "bump").expect("bump");
    assert_eq!(bump.decisions.len(), 1);
    assert_eq!(bump.decisions[0].kind, "written");
    assert_eq!(bump.decisions[0].hops, 1);
}

#[test]
fn the_prelude_is_not_a_decision_anyone_asked_about() {
    let report = wizc::memory::explain(&session(
        "fn main() uses io {\n    print(\"{[1, 2].map(fn(n) { n * 2 })}\")\n}\n",
    ));
    assert!(
        report
            .iter()
            .all(|entry| !entry.at.file.contains("prelude")),
        "{:?}",
        report.iter().map(|e| &e.at.file).collect::<Vec<_>>()
    );
}

#[test]
fn the_report_says_what_is_not_decided_yet() {
    // A claim about memory the compiler cannot back is worse than no claim,
    // so the rendering names what the engine does not do yet.
    let text = wizc::memory::render(&wizc::memory::explain(&session(PROGRAM)));
    assert!(
        text.contains("moved out and put back around `push`"),
        "{text}"
    );
    assert!(
        text.contains("are the rest of the engine and are not built"),
        "{text}"
    );
}

#[test]
fn a_program_that_decides_nothing_says_so() {
    let text = wizc::memory::render(&wizc::memory::explain(&session(
        "fn main() uses io {\n    print(\"hi\")\n}\n",
    )));
    assert!(text.starts_with("nothing here owns anything"), "{text}");
}
