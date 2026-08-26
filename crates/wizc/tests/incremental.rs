//! The query spine gives the same answers as a fresh database.
//!
//! Nothing in the toolchain runs through it yet ([wizc::db]), so nothing else
//! would notice if it were wrong — which is exactly why it is worth pinning
//! now. When an editor is routed through it, "incremental equals batch" has to
//! be a fact rather than a hope: it is one of the claims ROADMAP.md lists as
//! unproved by any production incremental checker.

use wizc::{RootDatabase, Setter, SourceFile, lex, parse};

const V1: &str = include_str!("fixtures/embedded/programs/incremental/module-01.wzi");
const V2: &str = include_str!("fixtures/embedded/syntax-errors/incremental/module-02.wzi");

fn fresh(text: &str) -> (String, String) {
    let db = RootDatabase::default();
    let file = SourceFile::new(&db, "main.wzi".to_string(), text.to_string());
    (
        format!("{:?}", lex(&db, file)),
        format!("{:?}", parse(&db, file)),
    )
}

#[test]
fn an_edit_gives_what_a_fresh_database_gives() {
    let db = RootDatabase::default();
    let file = SourceFile::new(&db, "main.wzi".to_string(), V1.to_string());
    let before = (
        format!("{:?}", lex(&db, file)),
        format!("{:?}", parse(&db, file)),
    );
    assert_eq!(before, fresh(V1));

    // Edit to something that does not parse, which is the normal state of a
    // file being typed into.
    let mut db = db;
    file.set_text(&mut db).to(V2.to_string());
    let after = (
        format!("{:?}", lex(&db, file)),
        format!("{:?}", parse(&db, file)),
    );
    assert_eq!(after, fresh(V2));
    assert_ne!(after, before, "the edit changed nothing");

    // And reverting reproduces the original exactly, rather than something
    // that merely looks like it.
    file.set_text(&mut db).to(V1.to_string());
    assert_eq!(
        (
            format!("{:?}", lex(&db, file)),
            format!("{:?}", parse(&db, file))
        ),
        before
    );
}
