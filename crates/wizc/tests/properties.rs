//! Invariants that hold for every input, checked on inputs nobody chose.
//!
//! Every other test in this directory checks a case someone thought of, which
//! is exactly the set of cases the implementation was written against. These
//! four properties are the ones the whole toolchain rests on, and the way to
//! test them is to stop choosing the input:
//!
//! 1. **Nothing panics.** A compiler that aborts on bad input has no
//!    diagnostics to give, and every frontend (the CLI, the LSP, the harness)
//!    dies with it.
//! 2. **The tree is lossless.** `reconstruct` must return the source byte for
//!    byte, for text that does not parse as much as for text that does. It is
//!    what `wzi fmt` stands on.
//! 3. **Formatting is idempotent.** The formatter verifies its own output
//!    parses and says the same thing ([fmt::verify]), but nothing checks that
//!    running it twice is running it once, and a formatter that oscillates
//!    makes every diff a lie.
//! 4. **Success is stable.** Output the formatter accepted must itself be
//!    formattable. A file that formats once and is then refused would trap
//!    anyone who ran the tool.
//!
//! Generation is seeded, and the seed is in the failure message, because a
//! property failure nobody can reproduce is a rumour
//! ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).

mod shrink;

use wizc::syntax;
use wizc::{check, fmt, lower, project};

/// Wizzy's own vocabulary, in an order nobody meant.
///
/// Real tokens rather than random bytes: a lexer rejects `\u{1}` in one branch
/// and never reaches the interesting code. What breaks a parser is grammar that
/// is *nearly* right.
const PIECES: &[&str] = &[
    "fn ",
    "let ",
    "var ",
    "struct ",
    "enum ",
    "match ",
    "if ",
    "else ",
    "for ",
    "in ",
    "return ",
    "try ",
    "import ",
    "as ",
    "pub ",
    "inout ",
    "test ",
    "uses ",
    "resource ",
    "effect ",
    "spawn ",
    "scope ",
    "break",
    "continue",
    "assert ",
    "main",
    "x",
    "y",
    "xs",
    "n",
    "Point",
    "Int",
    "String",
    "List",
    "Option",
    "Ok",
    "Err",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "<",
    ">",
    ",",
    ".",
    ":",
    "::",
    ";",
    "=>",
    "->",
    "=",
    "+",
    "-",
    "*",
    "/",
    "%",
    "==",
    "!=",
    "<=",
    ">=",
    "&&",
    "||",
    "!",
    "&",
    "?.",
    "??",
    "..",
    "..=",
    "|",
    "_",
    "@",
    "0",
    "1",
    "42",
    "-1",
    "1.5",
    "true",
    "false",
    "\"s\"",
    "\"{x}\"",
    "\"a{f(\"b\")}c\"",
    "\"{n:.2}\"",
    "\"{{\"",
    "\"\\n\"",
    "\n",
    "\n    ",
    " ",
    "// c\n",
    "/// d\n",
];

/// Seeds, not a count: each names a run that can be re-run on its own.
const SEEDS: &[u64] = &[
    1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233, 377, 610, 987, 1597,
];

/// splitmix64: the generator the interpreter seeds its randomness with, so a
/// failing case reproduces from its seed and nothing else.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'from>(&mut self, from: &[&'from str]) -> &'from str {
        from[self.below(from.len())]
    }
}

/// One part of a generated program. `main` holds the statements and the items
/// sit above it, whichever of each survive shrinking.
#[derive(Clone)]
enum Piece {
    Item(String),
    Stmt(String),
}

fn format_source(source: &str) -> Result<String, Vec<wizc::diagnostics::Diagnostic>> {
    match fmt::format(source) {
        Ok(formatted) => Ok(formatted),
        Err(fmt::FormatError::Diagnostics(diagnostics)) => Err(diagnostics),
        Err(fmt::FormatError::Compiler(error)) => panic!("{error}"),
    }
}

/// Soup, in the pieces it was made of, so a failure can be narrowed to the
/// few that cause it rather than reported as the hundred that surround them.
fn source(rng: &mut Rng, pieces: usize) -> Vec<&'static str> {
    (0..pieces).map(|_| rng.pick(PIECES)).collect()
}

/// A program that parses, and means nothing.
///
/// The formatter's properties are about text it accepts, and soup is never
/// that: the shape has to be right even when the content is nonsense. Names
/// are not resolved and types are not checked, so this need only be grammar.
fn program(rng: &mut Rng) -> Vec<Piece> {
    let mut out = Vec::new();
    for _ in 0..rng.below(3) {
        out.push(Piece::Item(item(rng)));
    }
    for _ in 0..(1 + rng.below(5)) {
        out.push(Piece::Stmt(stmt(rng, 0)));
    }
    out
}

fn assemble(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for piece in pieces {
        if let Piece::Item(text) = piece {
            out.push_str(text);
        }
    }
    out.push_str(include_str!(
        "fixtures/embedded/templates/properties/assemble-01.wzi"
    ));
    for piece in pieces {
        if let Piece::Stmt(text) = piece {
            out.push_str(text);
        }
    }
    out.push_str("}\n");
    out
}

fn item(rng: &mut Rng) -> String {
    let name = rng.pick(&["Point", "Row", "Pair"]);
    match rng.below(3) {
        0 => format!(
            include_str!("fixtures/embedded/templates/properties/item-01.wzi"),
            name = name
        ),
        1 => format!(
            include_str!("fixtures/embedded/templates/properties/item-02.wzi"),
            name = name
        ),
        _ => {
            let clause = rng.pick(&["", " uses io", " uses fs.read, io"]);
            format!(
                include_str!("fixtures/embedded/templates/properties/item-03.wzi"),
                rng.pick(&["helper", "run", "step"]),
                stmt(rng, 1),
                clause = clause
            )
        }
    }
}

/// A comment on the end of the line just written, sometimes.
///
/// The generator used to place comments only as whole statements, so the
/// positions that carry a comment *into* a construct (after an opening brace,
/// after a block's tail expression) were never generated, and three formatter
/// defects lived there: an own-line comment was pulled onto the brace line, a
/// block holding one still measured as fitting and left its `}` on the last
/// statement's line, and a comment on a tail expression left a blank line
/// before the `}`.
fn trailing(rng: &mut Rng) -> &'static str {
    match rng.below(4) {
        0 => " // t",
        1 => " // a longer note, to push the line",
        _ => "",
    }
}

fn stmt(rng: &mut Rng, depth: usize) -> String {
    let pad = "    ".repeat(depth + 1);
    match rng.below(if depth > 2 { 4 } else { 8 }) {
        0 => format!("{pad}let x = {}{}\n", expr(rng, depth), trailing(rng)),
        1 => format!("{pad}var y = {}{}\n", expr(rng, depth), trailing(rng)),
        2 => format!(
            "{pad}print(\"{{{}}}\"){}\n",
            expr(rng, depth),
            trailing(rng)
        ),
        3 => format!("{pad}let _ = {}{}\n", expr(rng, depth), trailing(rng)),
        4 => format!(
            "{pad}if {} {{{}\n{}{pad}}} else {{{}\n{}{pad}}}{}\n",
            expr(rng, depth),
            trailing(rng),
            stmt(rng, depth + 1),
            trailing(rng),
            stmt(rng, depth + 1),
            trailing(rng)
        ),
        5 => format!(
            "{pad}for i in 0..{} {{{}\n{}{pad}}}{}\n",
            rng.below(9),
            trailing(rng),
            stmt(rng, depth + 1),
            trailing(rng)
        ),
        6 => format!(
            "{pad}match {} {{{}\n{pad}    0 => {{\n{}{pad}    }}{}\n{pad}    _ => {{\n{}{pad}    }}\n{pad}}}\n",
            expr(rng, depth),
            trailing(rng),
            stmt(rng, depth + 1),
            trailing(rng),
            stmt(rng, depth + 1)
        ),
        _ => format!(
            "{pad}// {}\n",
            rng.pick(&["a note", "why this is here", "TODO"])
        ),
    }
}

fn expr(rng: &mut Rng, depth: usize) -> String {
    if depth > 3 {
        return rng.pick(&["1", "x", "\"s\"", "true"]).to_string();
    }
    match rng.below(10) {
        0 => format!("{} + {}", expr(rng, depth + 1), expr(rng, depth + 1)),
        1 => format!("({})", expr(rng, depth + 1)),
        2 => format!("[{}, {}]", expr(rng, depth + 1), expr(rng, depth + 1)),
        3 => format!("helper({}, \"s\")", expr(rng, depth + 1)),
        4 => format!("{}.len()", expr(rng, depth + 1)),
        5 => format!("Point(a: {}, b: \"s\")", expr(rng, depth + 1)),
        6 => format!("if {} {{ 1 }} else {{ 2 }}", expr(rng, depth + 1)),
        7 => format!("\"a{{{}}}b\"", expr(rng, depth + 1)),
        8 => format!("{} ?? 0", expr(rng, depth + 1)),
        _ => rng
            .pick(&["1", "x", "y", "\"s\"", "true", "[1, 2]", "0.5"])
            .to_string(),
    }
}

/// The whole front end, on text that may be anything at all.
///
/// Returns the reconstruction so the caller can check it; the value of calling
/// this is mostly that it returns at all.
fn front_end(text: &str) -> String {
    let text = text.to_string();
    std::thread::spawn(move || {
        let lexed = syntax::lex(&text).unwrap();
        let parsed = syntax::parse(&text).unwrap();
        let rebuilt = parsed.tree.reconstruct(&lexed, &text);
        let lowered = lower::lower(&text).unwrap();
        let _ = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        rebuilt
    })
    .join()
    .expect("the compiler thread finishes")
}

/// Whether the formatter accepts this text and formatting it again is a
/// no-op. Text it refuses outright is not a failure of either property, so it
/// answers `true`: there is nothing here for the shrinker to keep.
fn formats_the_same_way_twice(text: &str) -> bool {
    let Ok(once) = format_source(text) else {
        return true;
    };
    format_source(&once).is_ok_and(|twice| twice == once)
}

/// Whether the front end returns, and returns the source unchanged.
///
/// A panic counts as failing rather than as the end of the run, because
/// "nothing panics" is the first property here and a panic is exactly the
/// failure worth narrowing to the few bytes that cause it. The panic messages
/// the shrinker's rejected candidates print are only ever seen in a run that
/// is already failing.
fn survives_intact(text: &str) -> bool {
    std::panic::catch_unwind(|| front_end(text) == text).unwrap_or(false)
}

/// Every comment in the output is the last thing on its line.
///
/// A `//` comment runs to the end of its line, so anything the formatter emits
/// after one on the same line is *inside* it: code commented out by the tool
/// that was asked to lay it out. Three of those were found by hand in one
/// audit: a list's separating comma, a chain's next link, and a binary
/// operator. This is the property they all break, checked by lexing the output
/// rather than by looking for the three shapes that happened to be found.
fn comments_end_their_lines(text: &str) -> bool {
    let lexed = syntax::lex(text).unwrap();
    let mut after_comment = false;
    for token in &lexed.tokens {
        use wizc::syntax::token::TokenKind as T;
        match token.kind {
            T::Comment | T::DocComment => after_comment = true,
            T::Newline | T::Eof => after_comment = false,
            T::Whitespace => {}
            _ if after_comment => return false,
            _ => {}
        }
    }
    true
}

/// A comment written on its own line stays on its own line.
///
/// Which line a comment sits on is what it appears to document, so a formatter
/// that lifts one onto the line above has rewritten what the author said. One
/// did: a `// note` above a block's first statement came back on the block's
/// opening brace.
fn own_line_comments_stay_on_their_own_line(before: &str, after: &str) -> bool {
    fn own_line(text: &str) -> Vec<String> {
        let lexed = syntax::lex(text).unwrap();
        let mut out = Vec::new();
        let mut fresh = true;
        for token in &lexed.tokens {
            use wizc::syntax::token::TokenKind as T;
            match token.kind {
                T::Comment | T::DocComment => {
                    if fresh {
                        out.push(
                            text[token.span.start as usize..token.span.end as usize].to_string(),
                        );
                    }
                    fresh = false;
                }
                T::Newline => fresh = true,
                T::Whitespace => {}
                _ => fresh = false,
            }
        }
        out
    }
    let was = own_line(before);
    let is = own_line(after);
    was.iter().all(|comment| is.contains(comment))
}

#[test]
fn the_front_end_survives_anything_and_loses_nothing() {
    for &seed in SEEDS {
        let mut rng = Rng(seed);
        for case in 0..40 {
            let count = 1 + rng.below(120);
            let pieces = source(&mut rng, count);
            if survives_intact(&pieces.concat()) {
                continue;
            }
            let smallest = shrink::smallest(&pieces, |kept| !survives_intact(&kept.concat()));
            panic!(
                "seed {seed}, case {case}: the front end panicked or lost bytes on\n{:?}",
                smallest.concat()
            );
        }
    }
}

#[test]
fn formatting_twice_is_formatting_once() {
    let mut checked = 0;
    for &seed in SEEDS {
        let mut rng = Rng(seed ^ 0xF0F0);
        for case in 0..40 {
            let pieces = program(&mut rng);
            let text = assemble(&pieces);
            // Most generated text does not parse, and refusing it is correct;
            // the property is about the text it accepts.
            let Ok(once) = format_source(&text) else {
                continue;
            };
            checked += 1;
            match format_source(&once) {
                Ok(twice) if twice == once => {}
                outcome => {
                    let smallest = assemble(&shrink::smallest(&pieces, |kept| {
                        !formats_the_same_way_twice(&assemble(kept))
                    }));
                    let what = match outcome {
                        Ok(_) => "formatting is not idempotent".to_string(),
                        Err(found) => format!(
                            "output the formatter accepted is not formattable: {:?}",
                            found.iter().map(|d| d.code).collect::<Vec<_>>()
                        ),
                    };
                    panic!("seed {seed}, case {case}: {what}\n{smallest}");
                }
            }
        }
    }
    // A property that never fired is a property nobody tested.
    assert!(
        checked > 50,
        "only {checked} generated programs formatted: the generator is producing nothing usable"
    );
}

#[test]
fn every_corpus_program_holds_the_same_invariants() {
    // The generated cases are hostile and short; these are real and long, and
    // the properties are the same ones.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut seen = 0;
    for dir in [
        "examples/v0.1",
        "examples/v0.2",
        "examples/v0.3",
        "examples/future",
    ] {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "wzi") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("readable example");
            seen += 1;
            assert_eq!(
                front_end(&text),
                text,
                "{}: the tree lost or moved bytes",
                path.display()
            );
            if let Ok(once) = format_source(&text) {
                let twice = format_source(&once).expect("formatted output formats");
                assert_eq!(
                    twice,
                    once,
                    "{}: formatting is not idempotent",
                    path.display()
                );
            }
        }
    }
    assert!(seen > 15, "only {seen} examples found");
}

#[test]
fn a_file_of_one_repeated_token_does_not_explode() {
    // Every construct that nests, at a size no reader would write, because the
    // bound that stops these is per-construct and easy to leave off one.
    for (open, close) in [("(", ")"), ("[", "]"), ("{", "}"), ("[:", "]")] {
        for depth in [1, 2, 300] {
            let text = format!(
                include_str!(
                    "fixtures/embedded/templates/properties/a_file_of_one_repeated_token_does_not_explode-01.wzi"
                ),
                open.repeat(depth),
                close.repeat(depth)
            );
            // An unbounded construct does not finish at this size, so the bound is the property.
            let start = std::time::Instant::now();
            front_end(&text);
            assert!(
                start.elapsed().as_secs() < 10,
                "{open}×{depth} took {:?}",
                start.elapsed()
            );
        }
    }
}

#[test]
fn an_empty_and_a_whitespace_only_file_are_programs() {
    for text in [
        "",
        "\n",
        "   ",
        "\n\n\n",
        "// just a comment\n",
        "\u{feff}",
        "\r\n",
        "\r",
    ] {
        assert_eq!(front_end(text), text, "{text:?} lost bytes");
        if let Ok(once) = format_source(text) {
            assert_eq!(
                format_source(&once).expect("formats"),
                once,
                "{text:?} is not idempotent"
            );
        }
    }
}

#[test]
fn the_checker_survives_a_program_that_did_not_parse() {
    // ADR-0029: every parse tree elaborates. The point is not that the answers
    // are good, it is that there are answers.
    for text in [
        include_str!(
            "fixtures/embedded/syntax-errors/properties/the_checker_survives_a_program_that_did_not_parse-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/properties/the_checker_survives_a_program_that_did_not_parse-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/syntax-errors/properties/the_checker_survives_a_program_that_did_not_parse-03.wzi"
        ),
        "match {\n",
        include_str!(
            "fixtures/embedded/syntax-errors/properties/the_checker_survives_a_program_that_did_not_parse-04.wzi"
        ),
        "}}}}\n",
        include_str!(
            "fixtures/embedded/syntax-errors/properties/the_checker_survives_a_program_that_did_not_parse-05.wzi"
        ),
    ] {
        let modules = vec![project::analyze_source("main", "main.wzi", text.to_string()).unwrap()];
        let checked = project::check_modules(&modules, 0).unwrap();
        // Reached here without panicking, and the tables exist to be asked.
        // (There is one per module *and* one for the prelude.)
        assert!(!checked.module_tables().is_empty(), "{text:?}");
    }
}

#[test]
fn the_formatter_never_writes_into_a_comment_or_moves_one_up() {
    for &seed in SEEDS {
        let mut rng = Rng(seed ^ 0xC0FFEE);
        for case in 0..40 {
            let pieces = program(&mut rng);
            let text = assemble(&pieces);
            let Ok(formatted) = format_source(&text) else {
                continue;
            };
            if comments_end_their_lines(&formatted)
                && own_line_comments_stay_on_their_own_line(&text, &formatted)
            {
                continue;
            }
            let smallest = assemble(&shrink::smallest(&pieces, |kept| {
                let source = assemble(kept);
                match format_source(&source) {
                    Ok(out) => {
                        !comments_end_their_lines(&out)
                            || !own_line_comments_stay_on_their_own_line(&source, &out)
                    }
                    Err(_) => false,
                }
            }));
            let out = format_source(&smallest).expect("still formats");
            panic!(
                "seed {seed}, case {case}: a comment was written into or moved\n--- in\n{smallest}--- out\n{out}"
            );
        }
    }

    // The three shapes an audit found by hand, kept as cases rather than left
    // to chance.
    for source in [
        include_str!(
            "fixtures/embedded/programs/properties/the_formatter_never_writes_into_a_comment_or_moves_one_up-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/layout-inputs/properties/the_formatter_never_writes_into_a_comment_or_moves_one_up-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/properties/the_formatter_never_writes_into_a_comment_or_moves_one_up-03.wzi"
        ),
    ] {
        let out = format_source(source).expect("formats");
        assert!(comments_end_their_lines(&out), "{out}");
        assert!(
            own_line_comments_stay_on_their_own_line(source, &out),
            "{out}"
        );
    }
}
