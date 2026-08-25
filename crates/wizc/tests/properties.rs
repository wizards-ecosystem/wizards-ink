//! Invariants that hold for every input, checked on inputs nobody chose.
//!
//! Every other test in this directory checks a case someone thought of, which
//! is exactly the set of cases the implementation was written against. These
//! four properties are the ones the whole toolchain rests on, and the way to
//! test them is to stop choosing the input:
//!
//! 1. **Nothing panics.** A compiler that aborts on bad input has no
//!    diagnostics to give, and every frontend — the CLI, the LSP, the harness —
//!    dies with it.
//! 2. **The tree is lossless.** `reconstruct` must return the source byte for
//!    byte, for text that does not parse as much as for text that does. It is
//!    what `wzi fmt` stands on.
//! 3. **Formatting is idempotent.** The formatter verifies its own output
//!    parses and says the same thing ([fmt::verify]), but nothing checks that
//!    running it twice is running it once — and a formatter that oscillates
//!    makes every diff a lie.
//! 4. **Success is stable.** Output the formatter accepted must itself be
//!    formattable. A file that formats once and is then refused would trap
//!    anyone who ran the tool.
//!
//! Generation is seeded, and the seed is in the failure message, because a
//! property failure nobody can reproduce is a rumour
//! ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).

use wizc::syntax::{lexer, parser};
use wizc::{check, fmt, lower, project};

/// splitmix64 — the generator the interpreter seeds its randomness with, so a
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

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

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

fn source(rng: &mut Rng, pieces: usize) -> String {
    let mut out = String::new();
    for _ in 0..pieces {
        out.push_str(rng.pick(PIECES));
    }
    out
}

/// A program that parses, and means nothing.
///
/// The formatter's properties are about text it accepts, and soup is never
/// that: the shape has to be right even when the content is nonsense. Names
/// are not resolved and types are not checked, so this need only be grammar.
fn program(rng: &mut Rng) -> String {
    let mut out = String::new();
    for _ in 0..rng.below(3) {
        out.push_str(&item(rng));
    }
    out.push_str("fn main() uses io {\n");
    for _ in 0..(1 + rng.below(5)) {
        out.push_str(&stmt(rng, 0));
    }
    out.push_str("}\n");
    out
}

fn item(rng: &mut Rng) -> String {
    let name = rng.pick(&["Point", "Row", "Pair"]);
    match rng.below(3) {
        0 => format!("struct {name} {{\n    a: Int\n    b: String\n}}\n\n"),
        1 => format!("enum {name} {{\n    One\n    Two(Int)\n}}\n\n"),
        _ => {
            let clause = rng.pick(&["", " uses io", " uses fs.read, io"]);
            format!(
                "fn {}(a: Int, b: String) -> Int{clause} {{\n{}}}\n\n",
                rng.pick(&["helper", "run", "step"]),
                stmt(rng, 1)
            )
        }
    }
}

fn stmt(rng: &mut Rng, depth: usize) -> String {
    let pad = "    ".repeat(depth + 1);
    match rng.below(if depth > 2 { 4 } else { 8 }) {
        0 => format!("{pad}let x = {}\n", expr(rng, depth)),
        1 => format!("{pad}var y = {}\n", expr(rng, depth)),
        2 => format!("{pad}print(\"{{{}}}\")\n", expr(rng, depth)),
        3 => format!("{pad}let _ = {}\n", expr(rng, depth)),
        4 => format!(
            "{pad}if {} {{\n{}{pad}}} else {{\n{}{pad}}}\n",
            expr(rng, depth),
            stmt(rng, depth + 1),
            stmt(rng, depth + 1)
        ),
        5 => format!(
            "{pad}for i in 0..{} {{\n{}{pad}}}\n",
            rng.below(9),
            stmt(rng, depth + 1)
        ),
        6 => format!(
            "{pad}match {} {{\n{pad}    0 => {{\n{}{pad}    }}\n{pad}    _ => {{\n{}{pad}    }}\n{pad}}}\n",
            expr(rng, depth),
            stmt(rng, depth + 1),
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
    let lexed = lexer::lex(text);
    let parsed = parser::parse(text, &lexed);
    let rebuilt = parsed.tree.reconstruct(&lexed, text);
    let lowered = lower::lower(text, &lexed, &parsed.tree);
    let _ = check::check_program(&[("main".to_string(), &lowered.module)], 0);
    rebuilt
}

/// Seeds, not a count: each names a run that can be re-run on its own.
const SEEDS: &[u64] = &[
    1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233, 377, 610, 987, 1597,
];

#[test]
fn the_front_end_survives_anything_and_loses_nothing() {
    for &seed in SEEDS {
        let mut rng = Rng(seed);
        for case in 0..40 {
            let pieces = 1 + rng.below(120);
            let text = source(&mut rng, pieces);
            let rebuilt = front_end(&text);
            assert_eq!(
                rebuilt, text,
                "seed {seed}, case {case}: the tree lost or moved bytes\n{text:?}"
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
            let text = program(&mut rng);
            // Most generated text does not parse, and refusing it is correct;
            // the property is about the text it accepts.
            let Ok(once) = fmt::format(&text) else {
                continue;
            };
            checked += 1;
            let twice = fmt::format(&once).unwrap_or_else(|found| {
                panic!(
                    "seed {seed}, case {case}: output the formatter accepted is not \
                     formattable: {:?}\n{once}",
                    found.iter().map(|d| d.code).collect::<Vec<_>>()
                )
            });
            assert_eq!(
                twice, once,
                "seed {seed}, case {case}: formatting is not idempotent\n{text:?}"
            );
        }
    }
    // A property that never fired is a property nobody tested.
    assert!(
        checked > 50,
        "only {checked} generated programs formatted — the generator is producing nothing usable"
    );
}

#[test]
fn every_corpus_program_holds_the_same_invariants() {
    // The generated cases are hostile and short; these are real and long, and
    // the properties are the same ones.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut seen = 0;
    for dir in ["examples/v0.1", "examples/v0.2", "examples/future"] {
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
            if let Ok(once) = fmt::format(&text) {
                let twice = fmt::format(&once).expect("formatted output formats");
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
                "fn main() {{\n    let x = {}{}\n}}\n",
                open.repeat(depth),
                close.repeat(depth)
            );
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
        if let Ok(once) = fmt::format(text) {
            assert_eq!(
                fmt::format(&once).expect("formats"),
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
        "fn main( {\n",
        "fn ) main() {}\n",
        "struct {\n",
        "match {\n",
        "fn main() { let = }\n",
        "}}}}\n",
        "fn main() uses {\n",
    ] {
        let modules = vec![project::analyze_source(
            "main",
            "main.wzi",
            text.to_string(),
        )];
        let checked = project::check_modules(&modules, 0);
        // Reached here without panicking, and the tables exist to be asked.
        // (There is one per module *and* one for the prelude.)
        assert!(!checked.module_tables.is_empty(), "{text:?}");
    }
}
