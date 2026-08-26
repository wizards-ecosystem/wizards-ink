//! A broken file is still a file the compiler has answers about.
//!
//! [ADR-0029](../../../docs/decisions/0029-marked-core.md) says errors are
//! marks, not walls. Two things had grown that contradicted it: the semantic
//! half of a file's diagnostics was thrown away whenever the syntactic half
//! was non-empty, and a word that means a loop was parsed as an error tree, so
//! one wrong keyword became four diagnostics and a file that stopped making
//! sense partway down.

use wizc::api::Session;
use wizc::syntax::{lexer, parser};
use wizc::{check, lower, project};

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    Session::from_modules(modules, 0)
}

fn codes(source: &str) -> Vec<&'static str> {
    session(source)
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

#[test]
fn a_syntax_error_does_not_hide_the_type_errors() {
    let found = codes(
        "fn f() -> Int {\n    \"not an int\"\n}\n\nfn main() uses io {\n    print(\"hi\"\n}\n",
    );
    assert!(found.contains(&"type-mismatch"), "{found:?}");
    assert!(found.contains(&"expected"), "{found:?}");
}

#[test]
fn the_two_halves_arrive_in_source_order() {
    let found =
        session("fn main() uses io {\n    let n: Int = \"s\"\n    print(\"hi\"\n}\n").diagnostics();
    let spans: Vec<u32> = found.iter().map(|e| e.diagnostic.span.start).collect();
    let mut sorted = spans.clone();
    sorted.sort();
    assert_eq!(spans, sorted, "{found:?}");
}

#[test]
fn an_item_after_a_broken_one_is_still_checked() {
    let found =
        codes("enum A {\n    P Q\n}\n\nfn later() -> Int {\n    \"s\"\n}\n\nfn main() {\n}\n");
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn while_is_one_diagnostic_and_the_loop_still_checks() {
    // The word is wrong and the loop is not: `while` parses as the `for` it
    // means, so what follows is checked instead of resynchronised past.
    let found = codes(
        "fn main() uses io {\n    var i = 0\n    while i < 3 {\n        i = i + 1\n    }\n    print(\"{i}\")\n}\n",
    );
    assert_eq!(found, vec!["one-loop"]);
}

#[test]
fn a_type_error_inside_a_while_body_is_reported() {
    let found = codes(
        "fn main() uses io {\n    var i = 0\n    while i < 3 {\n        let n: Int = \"s\"\n    }\n}\n",
    );
    assert!(found.contains(&"one-loop"), "{found:?}");
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn loop_is_the_for_with_no_condition() {
    let found = codes(
        "fn main() {\n    var i = 0\n    loop {\n        i = i + 1\n        if i > 2 {\n            break\n        }\n    }\n}\n",
    );
    assert_eq!(found, vec!["one-loop"]);
}

#[test]
fn both_misspelled_loops_carry_a_machine_applicable_edit() {
    for source in [
        "fn main() {\n    while true {\n    }\n}\n",
        "fn main() {\n    loop {\n        break\n    }\n}\n",
    ] {
        let found = session(source).diagnostics();
        let fixit = found
            .iter()
            .find(|e| e.diagnostic.code == "one-loop")
            .and_then(|e| e.diagnostic.fixits.first())
            .expect("a fix for the keyword");
        assert_eq!(
            fixit.applicability,
            wizc::diagnostics::Applicability::MachineApplicable
        );
        assert_eq!(fixit.edits[0].replacement, "for");
    }
}

#[test]
fn do_has_no_loop_to_recover_into() {
    // `do { } while` is a different shape, not a misspelt `for`, so it stays
    // an error tree rather than being bent into one.
    let found = codes("fn main() {\n    do {\n    }\n}\n");
    assert!(found.contains(&"one-loop"), "{found:?}");
}

fn deep(n: usize) -> String {
    format!(
        "fn main() uses io {{\n    let _ = {}1{}\n    print(\"done\")\n}}\n",
        "[".repeat(n),
        "]".repeat(n)
    )
}

#[test]
fn nesting_within_the_limit_is_fine() {
    assert!(codes(&deep(200)).is_empty());
}

#[test]
fn nesting_past_the_limit_is_one_diagnostic() {
    // Not two: the construct is skipped whole, so the list that contained it
    // is not then reported as a type nobody can infer.
    assert_eq!(codes(&deep(300)), vec!["nesting-limit"]);
}

#[test]
fn nesting_past_the_limit_does_not_hang() {
    // The bound is what makes this a diagnostic instead of a wait. Twelve
    // thousand levels used to be quadratic in the parser and cubic in the
    // checker; it is now the same work as any other refused construct.
    let start = std::time::Instant::now();
    assert_eq!(codes(&deep(12_000)), vec!["nesting-limit"]);
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn an_item_after_an_over_deep_one_is_still_checked() {
    let source = format!("{}\nfn later() -> Int {{\n    \"s\"\n}}\n", deep(300));
    let found = codes(&source);
    assert!(found.contains(&"nesting-limit"), "{found:?}");
    assert!(found.contains(&"type-mismatch"), "{found:?}");
}

#[test]
fn an_unreadable_character_does_not_invent_a_missing_argument() {
    // The lexer used to drop what it could not read, so `f(1, @)` reached the
    // checker as `f(1)` and the reader was told they had forgotten an
    // argument they had written.
    let found = codes(
        "fn f(a: Int, b: Int) -> Int {\n    a + b\n}\n\nfn main() uses io {\n    print(\"{f(1, @)}\")\n}\n",
    );
    assert_eq!(found, vec!["invalid-character"]);
}

#[test]
fn an_unreadable_character_in_a_list_is_one_diagnostic() {
    assert_eq!(
        codes("fn main() uses io {\n    let xs = [1, @, 3]\n    print(\"{xs}\")\n}\n"),
        vec!["invalid-character"]
    );
}

#[test]
fn a_file_with_an_unreadable_character_is_not_formatted() {
    // The formatter re-emits a program from its tree, so it declines a file
    // it cannot read rather than printing one with a hole where the token
    // was. (That the tree itself keeps the token is checked in the parser.)
    let source = "fn main() uses io {\n    let xs = [1, @, 3]\n    print(\"hi\")\n}\n";
    assert!(wizc::fmt::format(source).is_err());
}

/// A reserved word where a name goes is one diagnostic, at each place it is
/// written.
///
/// The parser only noticed reserved words where an *expression* goes, so a
/// field called `where` produced "expected an identifier" — about a word that
/// plainly is one — and then several more complaints as the construct fell
/// apart around it. It now says which word and why, takes it as the name it
/// was meant to be, and the rest of the program elaborates.
#[test]
fn a_reserved_word_where_a_name_goes_is_reported_once() {
    let found = codes(
        "struct Query {\n    where: String\n}\n\nfn main() uses io {\n    let q = Query(where: \"x\")\n    print(q.where)\n}\n",
    );
    assert_eq!(
        found,
        vec!["reserved-word", "reserved-word", "reserved-word"],
        "one per occurrence: the field, the label, the access"
    );
}

#[test]
fn a_reserved_word_can_be_read_and_written() {
    // Five occurrences, five diagnostics. The body used to split in two at
    // `where + 1`, which added a type error about a function that is fine.
    let found = codes(
        "fn spec(where: Int) -> Int {\n    where + 1\n}\n\nfn main() uses io {\n    print(\"{spec(where: 1)}\")\n}\n",
    );
    assert_eq!(found.iter().filter(|c| **c == "reserved-word").count(), 5);
    assert_eq!(found.len(), 5, "{found:?}");
}

#[test]
fn an_import_of_a_reserved_word_says_which_word() {
    let found = codes("import spec\n\nfn main() uses io {\n    print(\"hi\")\n}\n");
    assert!(found.contains(&"reserved-word"), "{found:?}");
}

#[test]
fn a_loop_keyword_is_still_not_a_name() {
    // `while` and `loop` are the loop they mean; `do` is a shape Wizzy does
    // not have, so there is nothing to read it as.
    assert_eq!(
        codes("fn main() {\n    var i = 0\n    while i < 2 {\n        i = i + 1\n    }\n}\n"),
        vec!["one-loop"]
    );
    assert!(
        codes("fn main() uses io {\n    do {\n        print(\"x\")\n    }\n}\n")
            .contains(&"one-loop")
    );
}

/// A reserved word is a name in every position a name can go.
///
/// It was one in some and not in others, so the same word cost one diagnostic
/// as a field and several as a loop binding: `for spec in xs` went down the
/// *condition* branch, and `for (spec, b) in pairs` destructured a one-element
/// tuple because the binding vanished from the pattern.
#[test]
fn a_reserved_word_is_a_name_in_every_position() {
    for source in [
        "fn main() uses io {
    let xs = [1, 2]
    for spec in xs {
        print(\"{spec}\")
    }
}
",
        "fn main() uses io {
    let pairs = [(1, 2)]
    for (spec, b) in pairs {
        print(\"{spec} {b}\")
    }
}
",
    ] {
        let found = codes(source);
        assert!(
            found.iter().all(|code| *code == "reserved-word"),
            "{found:?}"
        );
    }
}

/// A reserved word is not an undefined name.
///
/// The parser says the word is reserved; name resolution said `cannot find`
/// about the same word, which is a mistake the author did not make — and an
/// unknown name stops effect checking, so the invented diagnostic hid a real
/// one.
#[test]
fn a_reserved_word_does_not_become_an_unknown_name() {
    let found = codes(
        "fn main() {
    let a = where + 1
    print(\"{a}\")
}
",
    );
    assert!(found.contains(&"reserved-word"), "{found:?}");
    assert!(found.contains(&"missing-effect"), "{found:?}");
    assert!(!found.contains(&"unknown-name"), "{found:?}");
}

/// A chain is nesting too.
///
/// `a + b + c` leans left and is built by a loop rather than by recursion, so
/// the depth counter never saw it — while every pass after the parser walks
/// the tree the way the parser did not. Four hundred thousand terms
/// overflowed the stack with no diagnostic at all, which is the one outcome
/// the bound exists to prevent. So does a long `else if`, which recursed
/// straight back into itself.
#[test]
fn a_chain_is_nesting_too() {
    let long: String = std::iter::repeat_n("1", 4000)
        .collect::<Vec<_>>()
        .join(" + ");
    let found = codes(&format!(
        "fn f() -> Int {{
    {long}
}}
"
    ));
    assert!(found.contains(&"nesting-limit"), "{found:?}");

    let mut chain = String::from(
        "fn f(n: Int) -> Int {
    if n == 0 { 0 }",
    );
    for i in 1..2_000 {
        chain.push_str(&format!(" else if n == {i} {{ {i} }}"));
    }
    chain.push_str(
        " else { 0 }
}
",
    );
    let found = codes(&chain);
    assert!(found.contains(&"nesting-limit"), "{found:?}");
}

#[test]
fn a_chain_a_person_might_write_is_fine() {
    let ordinary: String = std::iter::repeat_n("1", 200)
        .collect::<Vec<_>>()
        .join(" + ");
    assert!(
        codes(&format!(
            "fn f() -> Int {{
    {ordinary}
}}
"
        ))
        .is_empty()
    );
}

/// The nesting bound is a bound on tree depth, and tree depth is one number.
///
/// It used to be two: recursive descent counted its own frames, and the Pratt
/// loop counted chain links separately, each bounded at the same limit. Their
/// product was legal — 250 chained links inside 200 nested parens is a tree
/// 50,455 deep — and every pass after the parser walked it off the end of the
/// stack, with no diagnostic at all. Both now count into the same place.
#[test]
fn nesting_is_bounded_by_depth_not_by_one_axis_at_a_time() {
    let mut expr = String::from("a");
    for _ in 0..250 {
        expr.push_str(".b");
    }
    for _ in 0..200 {
        let mut wrapped = format!("({expr})");
        for _ in 0..250 {
            wrapped.push_str(".b");
        }
        expr = wrapped;
    }
    let text = format!("fn f() {{\n    let x = {expr}\n}}\n");
    assert!(text.len() > 100_000, "{} bytes", text.len());

    // The passes below are what the bound is measured against, so they get the
    // room the library asks for.
    wizc::on_big_stack(move || {
        let lexed = lexer::lex(&text);
        let parsed = parser::parse(&text, &lexed);
        let codes: Vec<&str> = parsed.diagnostics.iter().map(|d| d.code).collect();
        assert!(
            codes.contains(&"nesting-limit"),
            "no bound was reported: {codes:?}"
        );
        // One breach, one sentence. It used to be followed by 113 more, every
        // one of them asking for a closing paren.
        assert_eq!(
            codes.iter().filter(|c| **c == "nesting-limit").count(),
            1,
            "{codes:?}"
        );
        assert!(codes.len() < 5, "{} diagnostics: {codes:?}", codes.len());

        // And every later pass survives the tree it produced.
        let lowered = lower::lower(&text, &lexed, &parsed.tree);
        let _ = check::check_program(&[("main".to_string(), &lowered.module)], 0);
        assert_eq!(parsed.tree.reconstruct(&lexed, &text), text);
    });
}

/// A statement that nests too deep says so once, and says nothing about the
/// next one.
#[test]
fn a_statement_after_a_deep_one_is_still_read() {
    let deep = format!("{}1{}", "(".repeat(400), ")".repeat(400));
    wizc::on_big_stack(move || {
        let text = format!("fn main() {{\n    let x = {deep}\n    let y = zzz_canary\n}}\n");
        let lexed = lexer::lex(&text);
        let parsed = parser::parse(&text, &lexed);
        let lowered = lower::lower(&text, &lexed, &parsed.tree);
        let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0);
        let codes: Vec<&str> = parsed
            .diagnostics
            .iter()
            .map(|d| d.code)
            .chain(
                checked
                    .module_tables
                    .iter()
                    .flat_map(|t| t.diagnostics.iter().map(|d| d.code)),
            )
            .collect();
        assert!(codes.contains(&"nesting-limit"), "{codes:?}");
        assert!(codes.contains(&"unknown-name"), "{codes:?}");
    });
}

/// One refusal is one sentence.
///
/// Each of these produced several, because the parser took the token it
/// objected to and then read the rest of the construct as if it were Wizzy.
#[test]
fn one_mistake_is_reported_once() {
    for (source, code) in [
        // `trait Foo { .. }` used to give `reserved-word`, then a missing
        // newline for `Foo {`, then a bad item for the closing brace.
        ("trait Foo {\n}\n\nfn g() {\n}\n", "reserved-word"),
        (
            "impl Foo for Bar {\n    fn a() {\n    }\n}\n",
            "reserved-word",
        ),
        // `List<>` used to give `expected-type` and then `expected >`,
        // because reading `>` as a type consumed the closer.
        ("fn f(x: List<>) {\n}\n", "type-arity"),
    ] {
        let lexed = lexer::lex(source);
        let parsed = parser::parse(source, &lexed);
        let lowered = lower::lower(source, &lexed, &parsed.tree);
        let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0);
        let codes: Vec<&str> = parsed
            .diagnostics
            .iter()
            .chain(lowered.diagnostics.iter())
            .map(|d| d.code)
            .chain(
                checked
                    .module_tables
                    .iter()
                    .flat_map(|t| t.diagnostics.iter().map(|d| d.code)),
            )
            .collect();
        assert_eq!(codes, vec![code], "{source:?}");
    }
}

/// An unresolved callee is a mark, not a wall.
///
/// `g(1, zzz)` reported only the missing `g`, so deleting the whole call
/// produced exactly the same diagnostics — the arguments contributed nothing.
/// ADR-0029: the tree elaborates.
#[test]
fn the_arguments_of_an_unknown_call_are_still_checked() {
    let source = "fn f() {\n    g(1, zzz_canary)\n}\n";
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = lower::lower(source, &lexed, &parsed.tree);
    let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0);
    let messages: Vec<&String> = checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| &d.message))
        .collect();
    assert!(messages.iter().any(|m| m.contains("`g`")), "{messages:?}");
    assert!(
        messages.iter().any(|m| m.contains("zzz_canary")),
        "{messages:?}"
    );
}

/// `else` on its own line is one mistake with one name.
///
/// It used to be four diagnostics, none of them naming `else`: the `if` lost
/// its else branch and was blamed for producing no value, the else body was
/// swallowed by statement recovery, and the closing brace of the function was
/// reparented to the module. spec/01 does not continue a line onto an `else`,
/// so it is an error — but refusing to read it is what turned one into four.
#[test]
fn an_else_on_its_own_line_is_read_anyway() {
    let source = "fn f(a: Bool) -> Int {\n    if a { 1 }\n    else { zzz_canary }\n}\n";
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = lower::lower(source, &lexed, &parsed.tree);
    let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0);
    let codes: Vec<&str> = parsed
        .diagnostics
        .iter()
        .chain(lowered.diagnostics.iter())
        .map(|d| d.code)
        .chain(
            checked
                .module_tables
                .iter()
                .flat_map(|t| t.diagnostics.iter().map(|d| d.code)),
        )
        .collect();
    // The mistake, and the real error inside the branch it used to swallow.
    assert_eq!(
        codes,
        vec!["else-on-its-own-line", "unknown-name"],
        "{codes:?}"
    );

    // And the fix-it joins the lines.
    let fix = parsed.diagnostics[0].fixits.first().expect("a fix-it");
    let edit = fix.edits.first().expect("an edit");
    let mut fixed = source.to_string();
    fixed.replace_range(
        edit.span.start as usize..edit.span.end as usize,
        &edit.replacement,
    );
    assert_eq!(
        fixed,
        "fn f(a: Bool) -> Int {\n    if a { 1 } else { zzz_canary }\n}\n"
    );
}

/// An item the parser could not name still has a body, and that body still has
/// mistakes in it worth reporting.
///
/// Every unnamed item was dropped whole, so `fn (a: Int) { let b = zzz }`
/// reported only the missing name — a half-typed item is the common case while
/// someone is typing, and nothing inside one was ever checked. ADR-0029: the
/// tree elaborates.
#[test]
fn an_item_with_no_name_still_has_its_body_checked() {
    for source in [
        "fn (a: Int) {\n    let b = zzz_canary\n}\n",
        "struct {\n    x: zzz_canary\n}\n",
        "enum {\n    P(zzz_canary)\n}\n",
        "let = zzz_canary\nfn main() {\n}\n",
    ] {
        let lexed = lexer::lex(source);
        let parsed = parser::parse(source, &lexed);
        let lowered = lower::lower(source, &lexed, &parsed.tree);
        let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0);
        let messages: Vec<String> = checked
            .module_tables
            .iter()
            .flat_map(|t| t.diagnostics.iter().map(|d| d.message.clone()))
            .collect();
        assert!(
            messages.iter().any(|m| m.contains("zzz_canary")),
            "{source:?}: {messages:?}"
        );
    }

    // Two of them are not duplicates of each other: the name each is registered
    // under is where its missing name would have been.
    let source = "fn (a: Int) {\n    let b = zzz_one\n}\nfn (c: Int) {\n    let d = zzz_two\n}\n";
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = lower::lower(source, &lexed, &parsed.tree);
    let checked = check::check_program(&[("main".to_string(), &lowered.module)], 0);
    let codes: Vec<&str> = checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code))
        .collect();
    assert!(!codes.contains(&"duplicate-name"), "{codes:?}");
    assert_eq!(codes.iter().filter(|c| **c == "unknown-name").count(), 2);
}

/// And nothing can refer to it, or be told to.
#[test]
fn an_unnamed_item_is_not_offered_as_a_name() {
    let source = "fn (a: Int) {\n    let b = 1\n}\nfn main() {\n    let c = ???\n}\n";
    let session = Session::from_modules(
        vec![project::analyze_source(
            "main",
            "main.wzi",
            source.to_string(),
        )],
        0,
    );
    let offset = source.find("???").expect("the hole") as u32;
    for symbol in session.symbols("main.wzi", offset) {
        assert!(
            !symbol.name.is_empty() && !symbol.name.starts_with('\0'),
            "offered {:?}",
            symbol.name
        );
    }
}

/// One mistake, one diagnostic. A statement the parser had to cut short did
/// not deliberately discard its value, so `unused-result` about it is the
/// vaguer of the two — and it sorts one column ahead of the cause, so it was
/// also the first thing read.
#[test]
fn junk_that_ends_a_statement_is_the_whole_complaint() {
    for (source, cause) in [
        ("fn main() {\n    var n = 1\n    n++\n}\n", "no-increment"),
        ("fn main() {\n    var n = 1\n    n--\n}\n", "no-decrement"),
        (
            "fn main() {\n    var n = 1\n    n;\n    n = 2\n}\n",
            "no-semicolons",
        ),
        (
            "fn f(xs: List<Int>) {\n    xs.len() @\n}\n",
            "invalid-character",
        ),
    ] {
        let found = codes(source);
        assert_eq!(found, vec![cause], "{source}");
    }
}

/// The statement's own errors are not what is withheld — only the claim that
/// its value was thrown away.
#[test]
fn a_cut_short_statement_still_reports_what_is_wrong_inside_it() {
    let found = codes("fn main() {\n    nowhere() @\n}\n");
    assert!(found.contains(&"unknown-name"), "{found:?}");
    assert!(found.contains(&"invalid-character"), "{found:?}");
    assert!(!found.contains(&"unused-result"), "{found:?}");
}

/// `_` takes no arguments, and the names written inside a pair the author did
/// write anyway still bind. Reporting the refusal and then `cannot find x`
/// about `x` is a cascade about a mistake nobody made.
#[test]
fn a_wildcard_written_with_arguments_still_binds_them() {
    let found = codes(
        "enum Shape {\n    Circle(Int)\n    Square(Int)\n}\n\n\
         fn area(s: Shape) -> Int {\n    match s {\n        Shape.Circle(r) => r\n\
         \x20       _(x) => x\n    }\n}\n",
    );
    assert_eq!(found, vec!["wildcard-args"], "{found:?}");
}

/// Including a name nested inside one, which is where a `cannot find` would
/// otherwise land furthest from the diagnostic that caused it.
#[test]
fn a_name_nested_in_a_refused_wildcard_binds_too() {
    let found = codes(
        "enum Shape {\n    Circle(Int)\n    Square(Int)\n}\n\n\
         fn area(s: Shape) -> Int {\n    match s {\n        Shape.Circle(r) => r\n\
         \x20       _(Shape.Square(w)) => w\n    }\n}\n",
    );
    assert_eq!(found, vec!["wildcard-args"], "{found:?}");
}

/// A name is reported unused on the evidence that nothing mentions it, and a
/// body holding something the compiler could not read is not that evidence:
/// the mention may be exactly what did not parse.
#[test]
fn a_body_that_did_not_parse_reports_no_unused_bindings() {
    let found = codes(
        "fn f(r: Result<Int, String>) -> Result<Int, String> {\n    match r {\n\
         \x20       Ok(n) => Ok(n @)\n        Err(e) => Err(e)\n    }\n}\n",
    );
    assert!(!found.contains(&"unused-binding"), "{found:?}");
    assert!(!found.is_empty(), "the body has to have failed to parse");
}

/// And a name bound with nothing known about it was put in scope by the
/// compiler so the body would not report a name the author did write — whether
/// it is a binding at all is what was not known.
#[test]
fn a_marked_binding_is_not_reported_unused() {
    let found = codes(
        "enum Color {\n    Red\n    Blue\n}\n\nfn main() uses io {\n    let c = Red\n\
         \x20   match c {\n        Red => print(\"r\")\n        Blue => print(\"b\")\n    }\n}\n",
    );
    assert_eq!(found, vec!["unknown-name"], "{found:?}");
}

/// The warning itself is untouched where the body reads clean.
#[test]
fn a_name_nothing_mentions_is_still_reported() {
    let found = codes("fn main() {\n    let unused = 42\n}\n");
    assert_eq!(found, vec!["unused-binding"], "{found:?}");
}
