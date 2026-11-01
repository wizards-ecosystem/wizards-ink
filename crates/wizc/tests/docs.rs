//! `///` lines, from where they are written to where they are read.
//!
//! Documentation is not a separate artifact: it belongs to the item the
//! compiler already knows about, which is why the same text reaches a hover, a
//! rendered page, and any other client of the query API.

use wizc::api::Session;
use wizc::project;

const PROGRAM: &str = include_str!("fixtures/embedded/programs/docs/session-01.wzi");

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{:?}", found[0].diagnostic);
    session
}

#[test]
fn a_doc_comment_belongs_to_the_item_below_it() {
    let session = session(PROGRAM);
    let distance = session
        .checked
        .world()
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
    let session = session(include_str!(
        "fixtures/embedded/programs/docs/a_blank_line_ends_the_run-01.wzi"
    ));
    let main = session
        .checked
        .world()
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
    let hover = session
        .hover("main.wzi", offset + 1)
        .unwrap()
        .expect("a hover");
    assert_eq!(hover.what, "fn greet");
    assert_eq!(hover.docs, "Greets everyone, loudly.");
    let facts = hover.callable.expect("the selected greet function");
    assert_eq!(facts.inferred, vec!["io".to_string()]);
    assert_eq!(facts.declared, Some(vec!["io".to_string()]));
    assert_eq!(facts.behavior, vec!["state".to_string()]);
    assert!(!facts.unknown);
}

#[test]
fn the_page_documents_what_is_public() {
    let page = wizc::docgen::render(&session(PROGRAM), false);
    assert!(page.contains("The straight-line distance between two points."));
    assert!(page.contains("Second paragraph."));
    assert!(page.contains("(a: Int, b: Int) -&gt; Int"));
    assert!(page.contains("inferred: uses io"));
    assert!(page.contains("inferred authority: none. This does not imply purity"));
    assert!(!page.contains("hidden"), "a private item is not published");
    assert!(!page.contains("<script"), "no scripts, no assets");
}

/// A labeled variant is published with its labels, and hovering its
/// constructor or its pattern names them beside the positional value type.
#[test]
fn a_labeled_variant_documents_its_fields() {
    let source = include_str!(
        "fixtures/embedded/programs/docs/a_labeled_variant_documents_its_fields-01.wzi"
    );
    let session = session(source);
    let page = wizc::docgen::render(&session, false);
    assert!(page.contains("NotFound(path: String)"), "{page}");
    assert!(
        page.contains("InvalidConfig(path: String, reason: String)"),
        "{page}"
    );
    for needle in ["NotFound(path: \"a.txt\")", "NotFound(path) =>"] {
        let offset = source.find(needle).expect("the use") as u32;
        let hover = session
            .hover("main.wzi", offset + 1)
            .unwrap()
            .expect("a hover");
        assert_eq!(hover.what, "AppError.NotFound(path: String)", "{needle}");
        assert_eq!(hover.docs, "Why loading the configuration failed.");
    }
}

#[test]
fn public_docs_separate_inferred_behavior_from_reserved_authority() {
    let session = session(include_str!(
        "fixtures/embedded/programs/overloads/a_pub_clause_may_reserve_headroom-01.wzi"
    ));
    let modules = wizc::docgen::collect(&session, false);
    let sync = modules
        .iter()
        .flat_map(|module| &module.items)
        .find(|item| item.name == "sync")
        .expect("sync is documented");
    assert!(
        sync.inferred.is_empty(),
        "the current body exercises no authority"
    );
    assert_eq!(sync.declared, Some(vec!["io".to_string()]));
    assert_eq!(sync.reserved, vec!["io".to_string()]);
    let shown = serde_json::to_value(sync).unwrap();
    assert_eq!(shown["inferred"], serde_json::json!([]));
    assert_eq!(shown["declared"], serde_json::json!(["io"]));
    assert_eq!(shown["reserved"], serde_json::json!(["io"]));
    assert_eq!(shown["unknown"], false);
    assert!(shown.get("effects").is_none());

    let page = wizc::docgen::render(&session, false);
    assert!(
        page.contains("inferred authority: none. This does not imply purity"),
        "{page}"
    );
    assert!(page.contains("declared ceiling: uses io"), "{page}");
    assert!(page.contains("reserved headroom: io"), "{page}");
}

#[test]
fn function_types_say_what_a_call_may_exercise() {
    let session = session(include_str!(
        "fixtures/embedded/programs/docs/function_types_say_what_a_call_may_exercise-01.wzi"
    ));
    let modules = wizc::docgen::collect(&session, false);
    let notes = |name: &str| {
        modules
            .iter()
            .flat_map(|module| &module.items)
            .find(|item| item.name == name)
            .expect("a documented item")
            .function_types
            .clone()
    };
    assert_eq!(
        notes("Route"),
        [
            "handler: a call may exercise at most io",
            "fallback: authority-free, a bare function type outside a parameter",
        ]
    );
    assert_eq!(
        notes("each"),
        ["visit: a bare parameter, forwarding whatever the function passed does"]
    );
    let page = wizc::docgen::render(&session, false);
    assert!(
        page.contains("handler: fn(String) -&gt; String uses io"),
        "{page}"
    );
    assert!(
        page.contains("handler: a call may exercise at most io"),
        "{page}"
    );
}

#[test]
fn private_is_for_writing_not_publishing() {
    let page = wizc::docgen::render(&session(PROGRAM), true);
    assert!(page.contains("hidden"));
    assert!(page.contains("A thing kept to itself."));
}

#[test]
fn private_documents_what_was_written_and_not_the_derived_codec() {
    let page = wizc::docgen::render(
        &session(
            "import std.json.Value\n\npub struct Point {\n    x: Int\n}\n\n\
             fn blank() -> Value {\n    Value.Null\n}\n\nfn main() {}\n",
        ),
        true,
    );
    assert!(page.contains("Point"));
    assert!(page.contains("blank"));
    assert!(
        !page.contains("encode") && !page.contains("decode"),
        "{page}"
    );
}

#[test]
fn an_undocumented_item_says_so_rather_than_showing_nothing() {
    let page = wizc::docgen::render(
        &session(include_str!(
            "fixtures/embedded/programs/docs/an_undocumented_item_says_so_rather_than_showing_nothing-01.wzi"
        )),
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
    let session = session(include_str!(
        "fixtures/embedded/programs/docs/a_signature_cannot_break_out_of_the_page-01.wzi"
    ));
    let page = wizc::docgen::render(&session, false);
    assert!(page.contains("List&lt;String&gt;"), "{page}");
    assert!(page.contains("&quot;like this&quot;"), "{page}");
    assert!(!page.contains("List<String>)"));
}

/// A hole leaves the summary a lower bound, and a page that rendered it as
/// "inferred authority: none" would be reading the bound as a proof.
#[test]
fn an_incomplete_summary_is_not_rendered_authority_free() {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/docs/an_incomplete_summary_is_not_rendered_authority_free-01.wzi"
        )
        .to_string(),
    ).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let modules = wizc::docgen::collect(&session, false);
    let shown = modules
        .iter()
        .flat_map(|module| &module.items)
        .find(|entry| entry.name == "shown")
        .expect("the public function");
    assert!(shown.unknown);
    assert!(shown.inferred.is_empty());
    let packet = serde_json::to_value(shown).unwrap();
    assert_eq!(packet["inferred"], serde_json::json!([]));
    assert_eq!(packet["unknown"], true);
    assert!(packet.get("effects").is_none());
    let page = wizc::docgen::render(&session, false);
    assert!(page.contains("incomplete"), "{page}");
    assert!(!page.contains("inferred authority: none"), "{page}");
}
