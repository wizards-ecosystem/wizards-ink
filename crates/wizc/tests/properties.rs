//! Invariants that hold for every input, checked on inputs nobody chose:
//! 1. **Nothing panics.**
//! 2. **The tree is lossless.** `reconstruct` returns the source byte for byte, whether or not it parses.
//! 3. **Formatting is idempotent.**
//! 4. **Success is stable.** Output the formatter accepted is itself formattable.
//!
//! Seeds are in the failure messages ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).

mod shrink;

use wizc::syntax;
use wizc::{check, fmt, lower, project};

/// Real tokens rather than random bytes: what breaks a parser is grammar that is nearly right.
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

/// splitmix64, the generator the interpreter seeds its randomness with, so a failing case reproduces from its seed.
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

/// `main` holds the statements and the items sit above it, whichever of each survive shrinking.
#[derive(Clone)]
enum Piece {
    Item(String),
    Stmt(String),
}

fn format_outcome(source: &str) -> Result<String, Vec<wizc::diagnostics::Diagnostic>> {
    match fmt::format(source) {
        Ok(formatted) => Ok(formatted),
        Err(fmt::FormatError::Diagnostics(diagnostics)) => Err(diagnostics),
        Err(fmt::FormatError::Compiler(error)) => panic!("{error}"),
    }
}

/// Soup in the pieces it was made of, so a failure can be narrowed to the few that cause it.
fn soup(rng: &mut Rng, pieces: usize) -> Vec<&'static str> {
    (0..pieces).map(|_| rng.pick(PIECES)).collect()
}

/// Names are not resolved and types are not checked, so this need only be grammar.
fn program(rng: &mut Rng) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for _ in 0..rng.below(3) {
        pieces.push(Piece::Item(item(rng)));
    }
    for _ in 0..(1 + rng.below(5)) {
        pieces.push(Piece::Stmt(statement(rng, 0)));
    }
    pieces
}

fn assembled(pieces: &[Piece]) -> String {
    let mut assembled = String::new();
    for piece in pieces {
        if let Piece::Item(text) = piece {
            assembled.push_str(text);
        }
    }
    assembled.push_str(include_str!(
        "fixtures/embedded/templates/properties/assemble-01.wzi"
    ));
    for piece in pieces {
        if let Piece::Stmt(text) = piece {
            assembled.push_str(text);
        }
    }
    assembled.push_str("}\n");
    assembled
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
                statement(rng, 1),
                clause = clause
            )
        }
    }
}

/// After an opening brace or a tail expression a trailing comment is carried into a construct, where three formatter defects lived.
fn trailing(rng: &mut Rng) -> &'static str {
    match rng.below(4) {
        0 => " // t",
        1 => " // a longer note, to push the line",
        _ => "",
    }
}

fn statement(rng: &mut Rng, depth: usize) -> String {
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
            statement(rng, depth + 1),
            trailing(rng),
            statement(rng, depth + 1),
            trailing(rng)
        ),
        5 => format!(
            "{pad}for i in 0..{} {{{}\n{}{pad}}}{}\n",
            rng.below(9),
            trailing(rng),
            statement(rng, depth + 1),
            trailing(rng)
        ),
        6 => format!(
            "{pad}match {} {{{}\n{pad}    0 => {{\n{}{pad}    }}{}\n{pad}    _ => {{\n{}{pad}    }}\n{pad}}}\n",
            expr(rng, depth),
            trailing(rng),
            statement(rng, depth + 1),
            trailing(rng),
            statement(rng, depth + 1)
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

/// Returns the reconstruction so the caller can check it.
fn front_end(source: &str) -> String {
    let source = source.to_string();
    std::thread::spawn(move || {
        let lexed = syntax::lex(&source).unwrap();
        let parsed = syntax::parse(&source).unwrap();
        let rebuilt = parsed.tree.reconstruct(&lexed, &source);
        let lowered = lower::lower(&source).unwrap();
        let _ = check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
        rebuilt
    })
    .join()
    .expect("the compiler thread finishes")
}

/// Text the formatter refuses answers `true`: there is nothing here for the shrinker to keep.
fn formats_the_same_way_twice(source: &str) -> bool {
    let Ok(once) = format_outcome(source) else {
        return true;
    };
    format_outcome(&once).is_ok_and(|twice| twice == once)
}

/// A panic counts as failing because it is the failure worth narrowing to the few bytes that cause it.
fn survives_intact(source: &str) -> bool {
    std::panic::catch_unwind(|| front_end(source) == source).unwrap_or(false)
}

/// A `//` comment runs to the end of its line, so anything emitted after one on the same line is inside it.
fn comments_end_their_lines(source: &str) -> bool {
    let lexed = syntax::lex(source).unwrap();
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

/// Which line a comment sits on is what it appears to document.
fn own_line_comments_stay_on_their_own_line(before: &str, after: &str) -> bool {
    fn own_line(source: &str) -> Vec<String> {
        let lexed = syntax::lex(source).unwrap();
        let mut lines = Vec::new();
        let mut fresh = true;
        for token in &lexed.tokens {
            use wizc::syntax::token::TokenKind as T;
            match token.kind {
                T::Comment | T::DocComment => {
                    if fresh {
                        lines.push(
                            source[token.span.start as usize..token.span.end as usize].to_string(),
                        );
                    }
                    fresh = false;
                }
                T::Newline => fresh = true,
                T::Whitespace => {}
                _ => fresh = false,
            }
        }
        lines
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
            let pieces = soup(&mut rng, count);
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
            let text = assembled(&pieces);
            // Most generated text does not parse, and refusing it is correct; the property is about the text it accepts.
            let Ok(once) = format_outcome(&text) else {
                continue;
            };
            checked += 1;
            match format_outcome(&once) {
                Ok(twice) if twice == once => {}
                outcome => {
                    let smallest = assembled(&shrink::smallest(&pieces, |kept| {
                        !formats_the_same_way_twice(&assembled(kept))
                    }));
                    let what = match outcome {
                        Ok(_) => "formatting is not idempotent".to_string(),
                        Err(found) => format!(
                            "output the formatter accepted is not formattable: {:?}",
                            found
                                .iter()
                                .map(|diagnostic| diagnostic.code)
                                .collect::<Vec<_>>()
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
            if path.extension().is_none_or(|extension| extension != "wzi") {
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
            if let Ok(once) = format_outcome(&text) {
                let twice = format_outcome(&once).expect("formatted output formats");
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
    // Every construct that nests, because the bound that stops these is per-construct and easy to leave off one.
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
        if let Ok(once) = format_outcome(text) {
            assert_eq!(
                format_outcome(&once).expect("formats"),
                once,
                "{text:?} is not idempotent"
            );
        }
    }
}

#[test]
fn the_checker_survives_a_program_that_did_not_parse() {
    // ADR-0029: every parse tree elaborates.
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
        // One table per module and one for the prelude.
        assert!(!checked.module_tables().is_empty(), "{text:?}");
    }
}

#[test]
fn the_formatter_never_writes_into_a_comment_or_moves_one_up() {
    for &seed in SEEDS {
        let mut rng = Rng(seed ^ 0xC0FFEE);
        for case in 0..40 {
            let pieces = program(&mut rng);
            let text = assembled(&pieces);
            let Ok(formatted) = format_outcome(&text) else {
                continue;
            };
            if comments_end_their_lines(&formatted)
                && own_line_comments_stay_on_their_own_line(&text, &formatted)
            {
                continue;
            }
            let smallest = assembled(&shrink::smallest(&pieces, |kept| {
                let source = assembled(kept);
                match format_outcome(&source) {
                    Ok(laid_out) => {
                        !comments_end_their_lines(&laid_out)
                            || !own_line_comments_stay_on_their_own_line(&source, &laid_out)
                    }
                    Err(_) => false,
                }
            }));
            let laid_out = format_outcome(&smallest).expect("still formats");
            panic!(
                "seed {seed}, case {case}: a comment was written into or moved\n--- in\n{smallest}--- out\n{laid_out}"
            );
        }
    }

    // Three shapes kept as cases rather than left to chance.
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
        let laid_out = format_outcome(source).expect("formats");
        assert!(comments_end_their_lines(&laid_out), "{laid_out}");
        assert!(
            own_line_comments_stay_on_their_own_line(source, &laid_out),
            "{laid_out}"
        );
    }
}
