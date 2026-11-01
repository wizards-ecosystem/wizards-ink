mod metering;

use super::*;

use crate::syntax::token::TokenKind::*;

fn lex(source: &str) -> Lexed {
    crate::syntax::lex(source).unwrap().as_ref().clone()
}

fn kinds(source: &str) -> Vec<TokenKind> {
    let lexed = lex(source);
    assert_eq!(
        lexed.diagnostics,
        vec![],
        "unexpected diagnostics for {source:?}"
    );
    lexed
        .tokens
        .into_iter()
        .map(|token| token.kind)
        .filter(|kind| !matches!(kind, Whitespace | Newline | Eof))
        .collect()
}

fn codes(source: &str) -> Vec<&'static str> {
    lex(source)
        .diagnostics
        .into_iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn keywords_and_idents() {
    assert_eq!(kinds("let count = fizzbuzz"), vec![Let, Ident, Eq, Ident]);
    assert_eq!(
        kinds("import std.fs as files"),
        vec![Import, Ident, Dot, Ident, As, Ident]
    );
    assert_eq!(
        kinds("while do loop trait"),
        vec![While, Reserved, Loop, Reserved]
    );
}

#[test]
fn numbers_and_dots() {
    assert_eq!(kinds("1_000 3.14"), vec![Int, Float]);
    assert_eq!(kinds("1..10"), vec![Int, DotDot, Int]);
    assert_eq!(kinds("1..=100"), vec![Int, DotDotEq, Int]);
    assert_eq!(kinds("5.doubled()"), vec![Int, Dot, Ident, LParen, RParen]);
}

#[test]
fn exponents_are_floats_and_names_are_not() {
    assert_eq!(kinds("1.0e16 1e-9 2.5E+3 7e0"), vec![Float; 4]);
    // An exponent makes a Float of a literal with no point at all.
    assert_eq!(kinds("1e9"), vec![Float]);
    // No digits after the `e`, so it is the start of a name.
    assert_eq!(
        kinds("5.each(f)"),
        vec![Int, Dot, Ident, LParen, Ident, RParen]
    );
    assert_eq!(kinds("1e"), vec![Int, Ident]);
    assert_eq!(kinds("1e+"), vec![Int, Ident, Plus]);
    // The range operator is not an exponent, and neither is a field.
    assert_eq!(kinds("1e1..2e1"), vec![Float, DotDot, Float]);
    assert_eq!(
        kinds("1.0e2.round()"),
        vec![Float, Dot, Ident, LParen, RParen]
    );
}

#[test]
fn operators() {
    assert_eq!(
        kinds("a ?? b?.c T?"),
        vec![
            Ident,
            QuestionQuestion,
            Ident,
            QuestionDot,
            Ident,
            Ident,
            Question,
        ]
    );
    assert_eq!(kinds("x += 1"), vec![Ident, PlusEq, Int]);
    assert_eq!(
        kinds("a -> b => c"),
        vec![Ident, Arrow, Ident, FatArrow, Ident]
    );
    assert_eq!(kinds("0 | 1 || x"), vec![Int, Pipe, Int, PipePipe, Ident]);
}

#[test]
fn plain_string() {
    assert_eq!(
        kinds(r#""hello \n {{x}}""#),
        vec![StringOpen, StringText, StringClose]
    );
}

#[test]
fn a_raw_string_has_no_holes_and_no_escapes() {
    assert_eq!(
        kinds(r#"raw"{x} \n""#),
        vec![StringOpen, StringText, StringClose]
    );
    assert_eq!(
        kinds("raw\"\"\"\n{x} \n and a lone \" here\n\"\"\""),
        vec![StringOpen, StringText, StringClose]
    );
    // The name is a name everywhere else, including right before a string
    // that is not its own.
    assert_eq!(
        kinds(r#"let raw = "{x}""#),
        vec![
            Let,
            Ident,
            Eq,
            StringOpen,
            HoleOpen,
            Ident,
            HoleClose,
            StringClose
        ]
    );
}

#[test]
fn a_raw_prefix_touches_its_quote() {
    assert_eq!(codes(r#"raw  "{""#), vec!["raw-prefix-touches-quote"]);
    // Reported, then read as what it plainly is, so the brace does not
    // open a hole and the rest of the file lexes as written.
    assert_eq!(
        lex(r#"raw  "{""#)
            .tokens
            .into_iter()
            .map(|token| token.kind)
            .filter(|kind| !matches!(kind, Whitespace | Newline | Eof))
            .collect::<Vec<_>>(),
        vec![StringOpen, StringText, StringClose]
    );
}

#[test]
fn interpolation() {
    assert_eq!(
        kinds(r#""hi {name}, {count + 1}!""#),
        vec![
            StringOpen,
            StringText,
            HoleOpen,
            Ident,
            HoleClose,
            StringText,
            HoleOpen,
            Ident,
            Plus,
            Int,
            HoleClose,
            StringText,
            StringClose
        ]
    );
}

#[test]
fn format_specs() {
    assert_eq!(
        kinds(r#""{price:.2}""#),
        vec![
            StringOpen,
            HoleOpen,
            Ident,
            FormatSpec,
            HoleClose,
            StringClose
        ]
    );
}

#[test]
fn nested_string_in_hole() {
    assert_eq!(
        kinds(r#""words: {text.split(", ").len()}""#),
        vec![
            StringOpen,
            StringText,
            HoleOpen,
            Ident,
            Dot,
            Ident,
            LParen,
            StringOpen,
            StringText,
            StringClose,
            RParen,
            Dot,
            Ident,
            LParen,
            RParen,
            HoleClose,
            StringClose
        ]
    );
}

#[test]
fn braces_inside_hole() {
    assert_eq!(
        kinds(r#""{if x { 1 } else { 2 }}""#),
        vec![
            StringOpen,
            HoleOpen,
            If,
            Ident,
            LBrace,
            Int,
            RBrace,
            Else,
            LBrace,
            Int,
            RBrace,
            HoleClose,
            StringClose
        ]
    );
}

#[test]
fn reserved_tokens_diagnose() {
    assert_eq!(codes("x++"), vec!["no-increment"]);
    assert_eq!(codes("x--"), vec!["no-decrement"]);
    assert_eq!(codes("let x = 1;"), vec!["no-semicolons"]);
    assert!(codes("a ? b").is_empty());
    // `::` is held shut rather than merely unused, so it says so and
    // carries the `.` that was meant.
    assert_eq!(codes("import std::io"), vec!["no-path-colons"]);
    let held = lex("import std::io");
    let fixit = held.diagnostics[0].fixits.first().expect("a fix-it");
    assert_eq!(fixit.edits[0].replacement, ".");
    assert_eq!(fixit.applicability, Applicability::MachineApplicable);

    for source in ["@", "#", "$", "'", "`", "\\"] {
        assert_eq!(codes(source), vec!["closed-punctuation"], "{source:?}");
    }
    assert_eq!(
        lex("`").diagnostics[0].message,
        "backticks quote neither strings nor identifiers: use `raw\"...\"` for a raw String or a canonical name"
    );
    assert_eq!(codes("*/"), vec!["no-block-comments"]);
}

/// An attribute is one refused token, whatever its arguments hold, so the
/// line after it reads as written.
#[test]
fn an_attribute_is_one_token_and_one_diagnostic() {
    let attribute =
        "Wizzy has no attributes: diagnostics are answered in code, not suppressed with `@`";
    let bracketed =
        "Wizzy has no attributes: diagnostics are answered in code, not suppressed with `#[...]`";
    for (source, message) in [
        ("@", attribute),
        ("@inline", attribute),
        ("@deprecated(\"use (other) instead\")", attribute),
        ("#[test]", bracketed),
        ("#![allow(dead_code)]", bracketed),
        ("#[doc = \"a ] b\"]", bracketed),
    ] {
        let lexed = lex(source);
        let messages: Vec<_> = lexed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        assert_eq!(messages, vec![message], "{source:?}");
        assert_eq!(lexed.diagnostics[0].code, "closed-punctuation");
        let kinds: Vec<_> = lexed.tokens.iter().map(|token| token.kind).collect();
        assert_eq!(kinds, vec![Error, Eof], "{source:?}");
    }
    assert_eq!(
        lex("# note").diagnostics[0].message,
        "comments start with `//`; `#` has no syntax in Wizzy"
    );
}

/// A loop label is trivia with one diagnostic, so the loop and the jump
/// read as written; a quote anywhere else is still the Char-literal mistake.
#[test]
fn a_loop_label_is_refused_and_read_past() {
    let declared = "Wizzy has no loop labels: `break` and `continue` apply to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops";
    let broken = "`break` takes no label: it applies to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops";
    let continued = "`continue` takes no label: it applies to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops";
    for (source, messages, rest) in [
        (
            "'outer: loop {}",
            vec![declared],
            vec![Loop, LBrace, RBrace],
        ),
        (
            "outer : while x {}",
            vec![declared],
            vec![While, Ident, LBrace, RBrace],
        ),
        ("break 'outer", vec![broken], vec![Break]),
        ("continue 'outer", vec![continued], vec![Continue]),
        ("continue outer", vec![continued], vec![Continue]),
        (
            "outer: for x in xs {\n break outer\n}",
            vec![declared, broken],
            vec![For, Ident, In, Ident, LBrace, Break, RBrace],
        ),
        ("break outer", vec![], vec![Break, Ident]),
        ("x: Int", vec![], vec![Ident, Colon, Ident]),
        (
            "std::io",
            vec!["Wizzy paths are written with `.`: `std.io`, not `std::io`"],
            vec![Ident, Error, Ident],
        ),
    ] {
        let lexed = lex(source);
        let found: Vec<_> = lexed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        assert_eq!(found, messages, "{source:?}");
        let kinds: Vec<_> = lexed
            .tokens
            .iter()
            .map(|token| token.kind)
            .filter(|kind| !matches!(kind, Whitespace | Newline | Comment | Eof))
            .collect();
        assert_eq!(kinds, rest, "{source:?}");
    }
    assert_eq!(
        lex("let c = 'x'").diagnostics[0].message,
        "Wizzy has no Char literals: use a one-character String like `\"x\"`"
    );
}

#[test]
fn bit_operators_and_radix_literals_lex() {
    assert_eq!(
        kinds("a << 2 ^ ~b & c | d >> e"),
        vec![
            Ident, LtLt, Int, Caret, Tilde, Ident, Amp, Ident, Pipe, Ident, Gt, Gt, Ident
        ]
    );
    assert_eq!(kinds("0xff_FF 0b1010 0 0.5"), vec![Int, Int, Int, Float]);
    assert!(codes("0x7fff_ffff 0b0 0x0").is_empty());
    assert_eq!(codes("0x"), vec!["malformed-int-literal"]);
    assert_eq!(codes("0b102"), vec!["malformed-int-literal"]);
    assert_eq!(codes("0xfg"), vec!["malformed-int-literal"]);
    assert_eq!(codes("0b_"), vec!["malformed-int-literal"]);
    assert_eq!(
        lex("0xfz").diagnostics[0].message,
        "`z` is not a hexadecimal digit"
    );
    assert_eq!(
        lex("0b").diagnostics[0].message,
        "`0b` needs at least one binary digit after it"
    );
}

#[test]
fn string_errors() {
    assert_eq!(codes(r#""\q""#), vec!["invalid-escape"]);
    assert_eq!(codes("\"open\n"), vec!["unterminated-string"]);
    assert_eq!(codes(r#""a } b""#), vec!["stray-brace"]);
}

#[test]
fn comments() {
    let lexed = lex("// note\n/// doc\nfn");
    let kinds: Vec<_> = lexed.tokens.iter().map(|token| token.kind).collect();
    assert!(kinds.contains(&Comment));
    assert!(kinds.contains(&DocComment));
}

/// Two literals that render identically on every terminal and in every
/// diff viewer used to compare unequal with no diagnostic anywhere.
#[test]
fn a_hidden_character_is_refused_wherever_it_sits() {
    // A bidirectional override in a comment, the CVE-2021-42574 shape.
    assert_eq!(
        codes("// \u{202E}cba\u{2066}\n"),
        vec!["hidden-character", "hidden-character"]
    );
    assert_eq!(codes("/// doc \u{2069}\n"), vec!["hidden-character"]);
    // A zero-width space in a string: `"ad\u{200B}min"` is not `"admin"`.
    let lexed = lex("let a = \"ad\u{200B}min\"\n");
    assert_eq!(
        lexed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["hidden-character"]
    );
    let fix = &lexed.diagnostics[0].fixits[0];
    assert_eq!(fix.edits[0].replacement, "\\u{200B}");
    assert_eq!(fix.applicability, Applicability::MachineApplicable);
    // A raw string has no escape to offer, so the fix is advice only.
    let lexed = lex("let a = raw\"ad\u{2060}min\"\n");
    assert_eq!(lexed.diagnostics[0].code, "hidden-character");
    assert!(lexed.diagnostics[0].fixits[0].edits.is_empty());
    // Between tokens, and a BOM anywhere but the start.
    assert_eq!(codes("let\u{200B} a = 1\n"), vec!["hidden-character"]);
    assert_eq!(
        codes("let a = \"ad\u{00AD}min\"\n"),
        vec!["hidden-character"]
    );
    assert_eq!(codes("let a = 1\n\u{FEFF}"), vec!["hidden-character"]);
    // ADR-0138: a line separator in a comment reads as two lines and lexes
    // as one, and a Hangul filler renders as a blank inside a literal or
    // between tokens.
    assert_eq!(
        codes("// note\u{2028}let evil = 1\n"),
        vec!["hidden-character"]
    );
    assert_eq!(
        codes("let a = \"ad\u{2029}min\"\n"),
        vec!["hidden-character"]
    );
    assert_eq!(
        codes("let a = \"ad\u{3164}min\"\n"),
        vec!["hidden-character"]
    );
    assert_eq!(codes("let\u{115F} a = 1\n"), vec!["hidden-character"]);
    assert_eq!(codes("let\u{2028} a = 1\n"), vec!["hidden-character"]);
    // What is legitimately part of text stays: a joiner in an emoji
    // sequence, a non-joiner in Persian, and a right-to-left mark.
    assert_eq!(
        codes("let a = \"\u{1F468}\u{200D}\u{1F469} \u{0645}\u{200C}\u{06CC} \u{200F}\"\n"),
        Vec::<&str>::new()
    );
}

#[test]
fn a_raw_control_character_is_named_by_its_code_point() {
    let lexed = lex("let a = 1 \u{1b}\n");
    assert_eq!(lexed.diagnostics[0].code, "invalid-character");
    assert!(lexed.diagnostics[0].message.contains("U+001B"));
    assert!(!lexed.diagnostics[0].message.contains('\u{1b}'));
}

#[test]
fn leading_bom_is_trivia() {
    let lexed = lex("\u{FEFF}let a = 1\n");
    assert_eq!(lexed.diagnostics, vec![]);
    assert_eq!(lexed.tokens[0].kind, Whitespace);
}

#[test]
fn a_line_ends_at_lf_at_crlf_or_at_cr() {
    for source in [
        "let a = 1\nlet b = 2\n",
        "let a = 1\r\nlet b = 2\r\n",
        "let a = 1\rlet b = 2\r",
    ] {
        let lexed = lex(source);
        assert_eq!(lexed.diagnostics, vec![], "{source:?}");
        assert_eq!(
            lexed
                .tokens
                .iter()
                .filter(|token| token.kind == Newline)
                .count(),
            2,
            "{source:?}"
        );
    }
}

/// A comment and an unterminated string each run to the end of their line,
/// so each has to agree with the rest of the lexer about where that is.
#[test]
fn a_cr_ends_a_comment_and_an_unclosed_string() {
    let lexed = lex("let a = 1 // note\rlet b = 2\r");
    assert_eq!(lexed.diagnostics, vec![]);
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.kind == Let)
            .count(),
        2
    );

    let lexed = lex("let a = \"open\rlet b = 2\r");
    assert_eq!(lexed.diagnostics.len(), 1);
    assert_eq!(lexed.diagnostics[0].code, "unterminated-string");
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.kind == Let)
            .count(),
        2
    );
}

/// Escaping a quote inside a hole is the habit every other interpolation
/// taught, and it used to draw six errors: five about the wreckage of the
/// first.
#[test]
fn an_escaped_quote_in_a_hole_is_one_error_each_and_nothing_else() {
    let lexed = lex("let s = \"{f(\\\"a\\\")}\"\nlet t = 1\n");
    let codes: Vec<&str> = lexed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["escaped-quote-in-hole"; 2]);
    assert!(
        lexed
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.fixits.is_empty())
    );
    // The rest of the file lexed as written rather than as string text.
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.kind == Let)
            .count(),
        2
    );
}

/// And a nested string's own escape is untouched: inside one, the author
/// is writing string text again.
#[test]
fn a_nested_string_still_escapes_its_own_quotes() {
    let lexed = lex("let s = \"{f(\"a\\\"b\")}\"\n");
    assert_eq!(lexed.diagnostics, vec![]);
}

/// `/*` is two arithmetic operators to a lexer that has never heard of
/// block comments, so it must be told about them first.
#[test]
fn a_block_comment_says_so_and_stops_there() {
    let lexed = lex("let a = 1\n/* a note */\nlet b = 2\n");
    let codes: Vec<&str> = lexed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["no-block-comments"]);
    assert_eq!(
        lexed.diagnostics[0].fixits[0].edits[0].replacement,
        "// a note"
    );
    // Trivia, so nothing after it is affected.
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.kind == Let)
            .count(),
        2
    );

    // Several lines: no fix-it, because its result is not on screen.
    let lexed = lex("/* one\n   two */\nlet a = 1\n");
    assert_eq!(lexed.diagnostics.len(), 1);
    assert!(lexed.diagnostics[0].fixits.is_empty());

    // And one that never closes says that instead.
    let lexed = lex("let a = 1\n/* never\n");
    assert_eq!(lexed.diagnostics.len(), 1);
    assert!(lexed.diagnostics[0].message.contains("no `*/`"));
}

/// A format spec that runs to the closing quote ends its hole there.
///
/// Leaving the hole open handed that quote to the code lexer, which opened
/// a second string with it and swallowed the rest of the file: one missing
/// `}` drew ten diagnostics, nine about the wreckage.
#[test]
fn an_unclosed_format_spec_ends_its_hole() {
    let lexed = lex("let s = \"{n:.2\"\nlet t = 1\n");
    let codes: Vec<&str> = lexed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["unterminated-format-spec"]);
    // The string closed where its quote is, so the next line is code.
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.kind == Let)
            .count(),
        2
    );
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.kind == StringClose)
            .count(),
        1
    );
    // And the stream still rebuilds the source: the inserted close is
    // zero-width.
    let rebuilt: String = lexed
        .tokens
        .iter()
        .map(|token| {
            &"let s = \"{n:.2\"\nlet t = 1\n"[token.span.start as usize..token.span.end as usize]
        })
        .collect();
    assert_eq!(rebuilt, "let s = \"{n:.2\"\nlet t = 1\n");
}
