use std::fs;
use std::path::{Path, PathBuf};

use wizc::syntax;

const LINE_CONTINUATIONS: &str =
    include_str!("fixtures/embedded/layout-inputs/line-continuation/both_dot_directions-01.wzi");
const STANDALONE_NUMERIC_DOT: &str = include_str!(
    "fixtures/embedded/syntax-errors/line-continuation/a_standalone_numeric_dot_needs_a_field-01.wzi"
);
const KEYLESS_MAP_ENTRY: &str =
    include_str!("fixtures/embedded/syntax-errors/type-syntax/a_map_entry_needs_a_key-01.wzi");
const TRIPLE_QUOTED_LAYOUT: &str =
    include_str!("fixtures/embedded/layout-inputs/strings/triple_quoted_blank_lines-01.wzi");
const INLINE_TRIPLE_QUOTE: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/triple_quote_content_starts_next_line-01.wzi"
);
const SHALLOW_TRIPLE_QUOTE: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/triple_quote_indent_matches_closer-01.wzi"
);
const TRAILING_TRIPLE_QUOTE: &str =
    include_str!("fixtures/embedded/syntax-errors/strings/triple_quote_closer_starts_line-01.wzi");

const RAW_PREFIX_GAP: &str =
    include_str!("fixtures/embedded/syntax-errors/strings/raw_prefix_touches_its_quote-01.wzi");
const RAW_TRIPLE_SHALLOW: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/a_raw_triple_string_keeps_layout_recovery-01.wzi"
);
const RAW_STRINGS: &str =
    include_str!("fixtures/embedded/programs/vm/raw_string_literals_agree-01.wzi");

const LEADING_OPERATORS: &str = include_str!(
    "fixtures/embedded/layout-inputs/line-continuation/a_leading_operator_continues_its_line-01.wzi"
);
const WIDE_CHAIN: &str = include_str!(
    "fixtures/embedded/layout-inputs/line-continuation/a_leading_operator_continues_its_line-02.wzi"
);

const UNPARSED_HOLE_EMBEDDED: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/an_unparsed_hole_is_reported_at_its_brace-01.wzi"
);
const UNPARSED_HOLE_TYPO: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/an_unparsed_hole_is_reported_at_its_brace-02.wzi"
);

const UNPARSED_HOLE_NESTED: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/an_unparsed_hole_is_reported_at_its_brace-03.wzi"
);
const REACHED_HOLE_ERROR: &str = include_str!(
    "fixtures/embedded/syntax-errors/strings/a_reached_interpolation_expression_keeps_its_diagnostic-01.wzi"
);

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn files_below(root: &Path) -> Vec<PathBuf> {
    fn visit(path: &Path, files: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = fs::read_dir(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
            .map(|entry| entry.expect("fixture directory entry").path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                visit(&entry, files);
            } else {
                files.push(entry);
            }
        }
    }

    let mut files = Vec::new();
    visit(root, &mut files);
    files
}

fn wzi_files(root: &Path) -> Vec<PathBuf> {
    files_below(root)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect()
}

fn source(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {} as UTF-8: {error}", path.display()))
}

fn syntax_codes(source: &str) -> Vec<&'static str> {
    let lexed = syntax::lex(source).unwrap();
    let parsed = syntax::parse(source).unwrap();
    wizc::syntax::diagnostics(&lexed, &parsed)
        .into_iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

fn assert_parseable(path: &Path, source: &str) {
    let codes = syntax_codes(source);
    assert!(
        codes.is_empty(),
        "{} must parse without diagnostics, found {codes:?}",
        path.display()
    );
}

#[test]
fn complete_fixture_programs_are_canonical() {
    let root = fixture_root();
    let roots = [root.join("embedded/programs"), root.join("float")];
    let mut count = 0;
    for program_root in roots {
        for path in wzi_files(&program_root) {
            let input = source(&path);
            assert_parseable(&path, &input);
            let formatted = wizc::fmt::format(&input).unwrap_or_else(|diagnostics| {
                panic!("{} cannot be formatted: {diagnostics:?}", path.display())
            });
            assert_eq!(
                formatted,
                input,
                "{} is not in canonical wzi fmt form",
                path.display()
            );
            count += 1;
        }
    }
    assert!(
        count > 500,
        "the canonical fixture inventory unexpectedly shrank"
    );
}

#[test]
fn layout_inputs_parse_and_templates_are_nonempty() {
    let embedded = fixture_root().join("embedded");
    for path in wzi_files(&embedded.join("layout-inputs")) {
        let input = source(&path);
        assert_parseable(&path, &input);
    }
    for path in wzi_files(&embedded.join("templates")) {
        assert!(
            !source(&path).trim().is_empty(),
            "{} is an empty program template",
            path.display()
        );
    }
}

#[test]
fn syntax_error_fixtures_match_their_metadata() {
    let root = fixture_root().join("embedded/syntax-errors");
    let programs = wzi_files(&root);
    assert!(
        !programs.is_empty(),
        "the syntax-error fixture inventory is empty"
    );
    for path in &programs {
        let metadata = path.with_extension("wzi.diagnostics");
        assert!(
            metadata.is_file(),
            "{} needs sibling diagnostic metadata",
            path.display()
        );
        let metadata_source = source(&metadata);
        let expected: Vec<_> = metadata_source
            .lines()
            .filter(|line| !line.is_empty())
            .collect();
        assert!(!expected.is_empty(), "{} is empty", metadata.display());
        assert_eq!(
            syntax_codes(&source(path)),
            expected,
            "{} diagnostics changed",
            path.display()
        );
    }
    for metadata in files_below(&root)
        .into_iter()
        .filter(|path| path.to_string_lossy().ends_with(".wzi.diagnostics"))
    {
        let program = metadata.with_extension("");
        assert!(
            program.is_file(),
            "{} has no corresponding .wzi fixture",
            metadata.display()
        );
    }
}

#[test]
fn dot_continuations_accept_every_line_ending() {
    let canonical = wizc::fmt::format(LINE_CONTINUATIONS).expect("LF fixture formats");
    for (label, ending) in [("LF", "\n"), ("CRLF", "\r\n"), ("CR", "\r")] {
        let input = LINE_CONTINUATIONS.replace('\n', ending);
        assert_parseable(Path::new(label), &input);
        assert_eq!(
            wizc::fmt::format(&input).expect("line-continuation fixture formats"),
            canonical,
            "{label} must have the same canonical form"
        );
    }
    assert!(
        canonical.lines().all(|line| {
            let code = line.split("//").next().unwrap_or(line).trim_end();
            !code.ends_with('.')
        }),
        "wzi fmt must write dot operators at the start of continuation lines:\n{canonical}"
    );
}

#[test]
fn a_standalone_numeric_dot_is_an_int_followed_by_a_missing_field() {
    use wizc::syntax::token::TokenKind;

    let lexed = syntax::lex(STANDALONE_NUMERIC_DOT).unwrap();
    let significant: Vec<_> = lexed
        .tokens
        .iter()
        .filter(|token| {
            !matches!(
                token.kind,
                TokenKind::Whitespace
                    | TokenKind::Newline
                    | TokenKind::Comment
                    | TokenKind::DocComment
                    | TokenKind::Eof
            )
        })
        .map(|token| token.kind)
        .collect();
    assert!(
        significant
            .windows(2)
            .any(|tokens| tokens == [TokenKind::Int, TokenKind::Dot])
    );
    assert_eq!(syntax_codes(STANDALONE_NUMERIC_DOT), vec!["expected"]);
}

#[test]
fn a_keyless_map_entry_is_one_error_naming_the_typed_construction() {
    assert_eq!(
        syntax_codes(KEYLESS_MAP_ENTRY),
        vec!["map-entry-needs-a-key"]
    );
}

/// The lexical complaints inside an unreadable hole go with the reading that produced them ([ADR-0047]).
#[test]
fn an_unparsed_hole_is_reported_at_its_brace() {
    assert_eq!(syntax_codes(UNPARSED_HOLE_EMBEDDED), vec!["unparsed-hole"]);
    assert_eq!(syntax_codes(UNPARSED_HOLE_TYPO), vec!["unparsed-hole"]);
    // A nested string carries holes of its own; the skip counts them rather than stopping at the first close.
    assert_eq!(syntax_codes(UNPARSED_HOLE_NESTED), vec!["unparsed-hole"]);

    let parsed = syntax::parse(UNPARSED_HOLE_TYPO).unwrap();
    let fixit = &parsed.diagnostics[0].fixits[0];
    let repaired = wizc::diagnostics::apply(UNPARSED_HOLE_TYPO, &fixit.edits)
        .expect("edit application succeeds")
        .expect("applies");
    assert!(syntax_codes(&repaired).is_empty(), "{repaired}");
}

#[test]
fn a_reached_interpolation_expression_keeps_its_diagnostic() {
    assert_eq!(
        syntax_codes(REACHED_HOLE_ERROR),
        vec!["expected-expression"]
    );
    let lexed = syntax::lex(REACHED_HOLE_ERROR).unwrap();
    let parsed = syntax::parse(REACHED_HOLE_ERROR).unwrap();
    assert_eq!(
        parsed.tree.reconstruct(&lexed, REACHED_HOLE_ERROR),
        REACHED_HOLE_ERROR
    );
}

#[test]
fn a_wrapped_operator_is_written_leading() {
    assert!(syntax_codes(LEADING_OPERATORS).is_empty());
    let canonical = wizc::fmt::format(WIDE_CHAIN).expect("a wide chain formats");
    assert!(
        canonical.contains("\n        && epsilon\n"),
        "the operator leads its line:\n{canonical}"
    );
    assert_eq!(
        wizc::fmt::format(&canonical).expect("idempotent"),
        canonical
    );
    // The trailing form is accepted and rewritten ([ADR-0096]).
    let trailing = canonical.replace("\n        && epsilon", " &&\n        epsilon");
    assert_ne!(trailing, canonical);
    assert_eq!(
        wizc::fmt::format(&trailing).expect("the trailing form formats"),
        canonical
    );
}

#[test]
fn triple_quoted_string_layout_is_checked_at_its_boundaries() {
    assert!(syntax_codes(TRIPLE_QUOTED_LAYOUT).is_empty());
    assert_eq!(
        syntax_codes(INLINE_TRIPLE_QUOTE),
        vec!["multiline-string-opener"]
    );
    assert_eq!(
        syntax_codes(SHALLOW_TRIPLE_QUOTE),
        vec!["multiline-string-indent"]
    );
    assert_eq!(
        syntax_codes(TRAILING_TRIPLE_QUOTE),
        vec!["multiline-string-closer"]
    );
    assert_eq!(
        syntax_codes(RAW_TRIPLE_SHALLOW),
        vec!["multiline-string-indent"]
    );
}

#[test]
fn a_raw_prefix_touches_its_quote() {
    assert_eq!(
        syntax_codes(RAW_PREFIX_GAP),
        vec!["raw-prefix-touches-quote"]
    );
    let lexed = syntax::lex(RAW_PREFIX_GAP).unwrap();
    let fixit = &lexed.diagnostics[0].fixits[0];
    let repaired = wizc::diagnostics::apply(RAW_PREFIX_GAP, &fixit.edits)
        .expect("edit application succeeds")
        .expect("applies");
    assert!(syntax_codes(&repaired).is_empty(), "{repaired}");
}

#[test]
fn raw_strings_round_trip_and_format_canonically() {
    let lexed = syntax::lex(RAW_STRINGS).unwrap();
    let parsed = syntax::parse(RAW_STRINGS).unwrap();
    assert!(
        wizc::syntax::diagnostics(&lexed, &parsed).is_empty(),
        "raw string fixture must parse"
    );
    assert_eq!(parsed.tree.reconstruct(&lexed, RAW_STRINGS), RAW_STRINGS);
    assert_eq!(
        wizc::fmt::format(RAW_STRINGS).expect("formats"),
        RAW_STRINGS
    );
}

#[test]
fn triple_quoted_strings_are_one_formatter_unit() {
    let canonical = wizc::fmt::format(TRIPLE_QUOTED_LAYOUT).expect("triple string formats");
    assert_eq!(canonical, TRIPLE_QUOTED_LAYOUT);
    let shifted_opener = TRIPLE_QUOTED_LAYOUT.replacen("    \"\"\"\n", "\"\"\"\n", 1);
    assert_eq!(
        wizc::fmt::format(&shifted_opener).expect("formatter moves the literal as a unit"),
        canonical
    );
    for ending in ["\r\n", "\r"] {
        let source = TRIPLE_QUOTED_LAYOUT.replace('\n', ending);
        assert_eq!(
            wizc::fmt::format(&source).expect("triple string line endings normalize"),
            canonical
        );
    }
}
