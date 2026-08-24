//! `///` lines, from where they are written to where they are read.
//!
//! Documentation is not a separate artifact: it belongs to the item the
//! compiler already knows about, which is why the same text reaches a hover, a
//! rendered page, and any other client of the query API.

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
    assert!(found.is_empty(), "{:?}", found[0].diagnostic);
    session
}

const PROGRAM: &str = "\
/// The straight-line distance between two points.
///
/// Second paragraph.
pub fn distance(a: Int, b: Int) -> Int {
    b - a
}

/// A thing kept to itself.
fn hidden(n: Int) -> Int {
    n
}

/// Greets everyone, loudly.
pub fn greet(name: String) uses io {
    print(\"Hello, {name}!\")
}

fn main() uses io {
    greet(\"a\")
    print(\"{distance(1, 4)} {hidden(1)}\")
}
";

#[test]
fn a_doc_comment_belongs_to_the_item_below_it() {
    let session = session(PROGRAM);
    let distance = session
        .checked
        .world
        .fns
        .iter()
        .find(|f| f.name == "distance")
        .expect("distance");
    assert_eq!(
        distance.docs,
        "The straight-line distance between two points.\n\nSecond paragraph."
    );
}

#[test]
fn a_blank_line_ends_the_run() {
    let session = session(
        "/// Not about this one.\n\n/// About this one.\nfn main() uses io {\n    print(\"hi\")\n}\n",
    );
    let main = session
        .checked
        .world
        .fns
        .iter()
        .find(|f| f.name == "main")
        .expect("main");
    assert_eq!(main.docs, "About this one.");
}

#[test]
fn hover_reads_the_same_text() {
    let session = session(PROGRAM);
    // the `greet` being called in `main`
    let offset = PROGRAM.find("greet(\"a\")").expect("the call") as u32;
    let hover = session.hover("main.wzi", offset + 1).expect("a hover");
    assert_eq!(hover.what, "fn greet");
    assert_eq!(hover.docs, "Greets everyone, loudly.");
    assert_eq!(hover.effects, vec!["io".to_string()]);
}

#[test]
fn the_page_documents_what_is_public() {
    let page = wizc::docgen::render(&session(PROGRAM), false);
    assert!(page.contains("The straight-line distance between two points."));
    assert!(page.contains("Second paragraph."));
    assert!(page.contains("(a: Int, b: Int) -&gt; Int"));
    // Effects come from inference, so a page cannot claim less than the truth.
    assert!(page.contains("uses io"));
    assert!(page.contains("pure — this cannot touch the world"));
    assert!(!page.contains("hidden"), "a private item is not published");
    assert!(!page.contains("<script"), "no scripts, no assets");
}

#[test]
fn private_is_for_writing_not_publishing() {
    let page = wizc::docgen::render(&session(PROGRAM), true);
    assert!(page.contains("hidden"));
    assert!(page.contains("A thing kept to itself."));
}

#[test]
fn an_undocumented_item_says_so_rather_than_showing_nothing() {
    let page = wizc::docgen::render(
        &session("pub fn bare(n: Int) -> Int {\n    n\n}\nfn main() {\n}\n"),
        false,
    );
    assert!(page.contains("undocumented"));
}

#[test]
fn the_formatter_keeps_doc_comments_where_they_were() {
    let formatted = wizc::fmt::format(PROGRAM).expect("formats");
    assert_eq!(formatted, PROGRAM, "already canonical");
}

#[test]
fn the_page_is_a_rendering_of_the_items() {
    // Rule 1 of docs/design/tooling.md: the `--json` twin is the answer the
    // page renders, not a second walk over the world that can drift from it.
    let session = session(PROGRAM);
    let page = wizc::docgen::render(&session, false);
    for module in wizc::docgen::collect(&session, false) {
        for item in &module.items {
            assert!(
                page.contains(&item.name),
                "`{}` is in the data but not the page",
                item.name
            );
        }
    }
}

#[test]
fn a_signature_cannot_break_out_of_the_page() {
    // `List<String>` renders angle brackets, and a name reaches attribute
    // position as well as text.
    let session = session(
        "/// Quotes: \"like this\".\npub fn wrap(xs: List<String>) -> List<String> {\n    xs\n}\n",
    );
    let page = wizc::docgen::render(&session, false);
    assert!(page.contains("List&lt;String&gt;"), "{page}");
    assert!(page.contains("&quot;like this&quot;"), "{page}");
    assert!(!page.contains("List<String>)"));
}
