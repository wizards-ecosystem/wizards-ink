use std::fs;
use std::path::{Path, PathBuf};

use wizc::syntax::{lexer, parser};

const LINE_CONTINUATIONS: &str =
    include_str!("fixtures/embedded/layout-inputs/line-continuation/both_dot_directions-01.wzi");
const STANDALONE_NUMERIC_DOT: &str = include_str!(
    "fixtures/embedded/syntax-errors/line-continuation/a_standalone_numeric_dot_needs_a_field-01.wzi"
);
const REMOVED_EMPTY_MAP: &str = include_str!(
    "fixtures/embedded/syntax-errors/type-syntax/empty_map_literal_was_removed-01.wzi"
);
const NONEMPTY_COLLECTION_CTOR: &str = include_str!(
    "fixtures/embedded/syntax-errors/type-syntax/collection_constructors_are_empty-01.wzi"
);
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
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let mut diagnostics = lexed.diagnostics;
    diagnostics.extend(parsed.diagnostics);
    diagnostics.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
    diagnostics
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
fn every_fixture_is_referenced_and_classified() {
    let fixtures = fixture_root();
    let tests = fixtures.parent().expect("tests directory");
    let crate_root = tests.parent().expect("crate directory");
    let rust_sources = files_below(crate_root)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| source(&path))
        .collect::<Vec<_>>()
        .join("\n");
    for path in wzi_files(&fixtures) {
        let relative = path
            .strip_prefix(tests)
            .expect("fixture below tests")
            .to_string_lossy()
            .replace('\\', "/");
        assert!(
            rust_sources.contains(&relative),
            "{} is orphaned: no Rust test includes it",
            path.display()
        );
    }

    let embedded = fixture_root().join("embedded");
    let allowed = [
        "README.md",
        "layout-inputs",
        "programs",
        "syntax-errors",
        "templates",
    ];
    for entry in fs::read_dir(&embedded).expect("embedded fixture directory") {
        let name = entry
            .expect("embedded fixture entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            allowed.contains(&name.as_str()),
            "unclassified fixture entry: {name}"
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

    let lexed = lexer::lex(STANDALONE_NUMERIC_DOT);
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
fn removed_collection_forms_name_their_replacements() {
    assert_eq!(syntax_codes(REMOVED_EMPTY_MAP), vec!["empty-map-literal"]);
    assert_eq!(
        syntax_codes(NONEMPTY_COLLECTION_CTOR),
        vec!["collection-constructor-values"]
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

#[test]
fn rust_tests_do_not_embed_escaped_wizzy_programs() {
    let fixtures = fixture_root();
    let tests = fixtures.parent().expect("tests directory");
    let mut offenders = Vec::new();
    for path in files_below(tests)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
    {
        let text = source(&path);
        for offset in embedded_program_offsets(&text) {
            let line = text[..offset].bytes().filter(|byte| *byte == b'\n').count() + 1;
            offenders.push(format!("{}:{line}", path.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "move escaped Wizzy programs into checked-in fixtures:\n{}",
        offenders.join("\n")
    );
}

fn embedded_program_offsets(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut offsets = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            index = text[index..]
                .find('\n')
                .map_or(bytes.len(), |end| index + end + 1);
        } else if bytes[index..].starts_with(b"/*") {
            index = block_comment_end(bytes, index);
        } else if bytes[index] == b'r' && raw_hashes(bytes, index).is_some() {
            index = raw_string_end(bytes, index);
        } else if bytes[index] == b'\'' && char_literal_end(text, index).is_some() {
            index = char_literal_end(text, index).expect("checked char literal");
        } else if bytes[index] == b'"' {
            let end = quoted_end(bytes, index, b'"');
            let body = &text[index + 1..end.saturating_sub(1)];
            if (body.contains("\\n") || body.contains('\n'))
                && decode_rust_string(body).is_some_and(|value| looks_like_wizzy(&value))
            {
                offsets.push(index);
            }
            index = end;
        } else {
            index += 1;
        }
    }
    offsets
}

fn block_comment_end(bytes: &[u8], mut index: usize) -> usize {
    let mut depth = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"/*") {
            depth += 1;
            index += 2;
        } else if bytes[index..].starts_with(b"*/") {
            depth -= 1;
            index += 2;
            if depth == 0 {
                break;
            }
        } else {
            index += 1;
        }
    }
    index
}

fn raw_hashes(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while bytes.get(index) == Some(&b'#') {
        index += 1;
    }
    (bytes.get(index) == Some(&b'"')).then_some(index - start - 1)
}

fn raw_string_end(bytes: &[u8], start: usize) -> usize {
    let hashes = raw_hashes(bytes, start).expect("raw string start");
    let mut index = start + hashes + 2;
    while index < bytes.len() {
        if bytes[index] == b'"'
            && bytes
                .get(index + 1..index + 1 + hashes)
                .is_some_and(|tail| tail.iter().all(|byte| *byte == b'#'))
        {
            return index + 1 + hashes;
        }
        index += 1;
    }
    bytes.len()
}

fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            byte if byte == quote => return index + 1,
            _ => index += 1,
        }
    }
    bytes.len()
}

fn char_literal_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let first = *bytes.get(start + 1)?;
    if first == b'\\' {
        let end = quoted_end(bytes, start, b'\'');
        return (end <= bytes.len() && bytes.get(end - 1) == Some(&b'\'')).then_some(end);
    }
    let character = text[start + 1..].chars().next()?;
    let close = start + 1 + character.len_utf8();
    (bytes.get(close) == Some(&b'\'')).then_some(close + 1)
}

fn decode_rust_string(body: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut output = String::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'\\' {
            let character = body[index..].chars().next()?;
            output.push(character);
            index += character.len_utf8();
            continue;
        }
        index += 1;
        match *bytes.get(index)? {
            b'n' => output.push('\n'),
            b'r' => output.push('\r'),
            b't' => output.push('\t'),
            b'0' => output.push('\0'),
            b'\\' => output.push('\\'),
            b'"' => output.push('"'),
            b'\'' => output.push('\''),
            b'x' => {
                let digits = body.get(index + 1..index + 3)?;
                output.push(char::from(u8::from_str_radix(digits, 16).ok()?));
                index += 2;
            }
            b'u' if bytes.get(index + 1) == Some(&b'{') => {
                let close = body[index + 2..].find('}')? + index + 2;
                let digits = body[index + 2..close].replace('_', "");
                output.push(char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?);
                index = close;
            }
            b'\n' => {
                while bytes.get(index + 1).is_some_and(u8::is_ascii_whitespace) {
                    index += 1;
                }
            }
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => {
                index += 1;
                while bytes.get(index + 1).is_some_and(u8::is_ascii_whitespace) {
                    index += 1;
                }
            }
            _ => return None,
        }
        index += 1;
    }
    Some(output)
}

fn looks_like_wizzy(value: &str) -> bool {
    let mut source = value.trim_start();
    while source.starts_with("//") {
        let Some(end) = source.find('\n') else {
            return false;
        };
        source = source[end + 1..].trim_start();
    }
    if source.starts_with('@') {
        return true;
    }
    let mut words = source.split_whitespace();
    let first = words.next().unwrap_or("");
    if first == "pub" {
        return words.next().is_some_and(wizzy_declaration);
    }
    wizzy_declaration(first)
}

fn wizzy_declaration(word: &str) -> bool {
    matches!(
        word,
        "fn" | "struct"
            | "enum"
            | "trait"
            | "impl"
            | "effect"
            | "resource"
            | "import"
            | "let"
            | "var"
            | "const"
            | "test"
    )
}
