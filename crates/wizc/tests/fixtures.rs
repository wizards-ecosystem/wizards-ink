use std::collections::HashSet;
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
const RAW_STRINGS: &str = include_str!("fixtures/embedded/programs/vm/raw_strings_agree-01.wzi");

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
        } else if matches!(bytes[index], b'b' | b'c')
            && bytes.get(index + 1) == Some(&b'r')
            && raw_hashes(bytes, index + 1).is_some()
        {
            index = raw_string_end(bytes, index + 1);
        } else if bytes[index] == b'r' && raw_hashes(bytes, index).is_some() {
            match raw_string_value(text, index) {
                Some((value, end)) => {
                    if (value.contains('\n') || value.contains('\r')) && looks_like_wizzy(value) {
                        offsets.push(index);
                    }
                    index = end;
                }
                None => index = bytes.len(),
            }
        } else if bytes[index] == b'\'' && char_literal_end(text, index).is_some() {
            index = char_literal_end(text, index).expect("checked char literal");
        } else if bytes[index] == b'"' {
            let end = quoted_end(bytes, index, b'"');
            let body = &text[index + 1..end.saturating_sub(1)];
            if decode_rust_string(body).is_some_and(|value| {
                (value.contains('\n') || value.contains('\r')) && looks_like_wizzy(&value)
            }) {
                offsets.push(index);
            }
            index = end;
        } else {
            index += 1;
        }
    }
    offsets
}

fn include_str_paths(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut paths = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            index = text[index..]
                .find('\n')
                .map_or(bytes.len(), |end| index + end + 1);
        } else if bytes[index..].starts_with(b"/*") {
            index = block_comment_end(bytes, index);
        } else if matches!(bytes[index], b'b' | b'c')
            && bytes.get(index + 1) == Some(&b'r')
            && raw_hashes(bytes, index + 1).is_some()
        {
            index = raw_string_end(bytes, index + 1);
        } else if bytes[index] == b'r' && raw_hashes(bytes, index).is_some() {
            index = raw_string_value(text, index).map_or(bytes.len(), |(_, end)| end);
        } else if bytes[index] == b'\'' && char_literal_end(text, index).is_some() {
            index = char_literal_end(text, index).expect("checked char literal");
        } else if bytes[index] == b'"' {
            index = quoted_end(bytes, index, b'"');
        } else if let Some(end) = rust_identifier_end(text, index) {
            if &text[index..end] == "include_str"
                && let Some((path, macro_end)) = include_str_at(text, end)
            {
                paths.push(path);
                index = macro_end;
            } else {
                index = end;
            }
        } else {
            index += text[index..].chars().next().map_or(1, char::len_utf8);
        }
    }
    paths
}

fn rust_identifier_end(text: &str, start: usize) -> Option<usize> {
    let mut chars = text[start..].char_indices();
    let (_, first) = chars.next()?;
    if first != '_' && !first.is_alphabetic() {
        return None;
    }
    let mut end = start + first.len_utf8();
    for (offset, character) in chars {
        if character != '_' && !character.is_alphanumeric() {
            break;
        }
        end = start + offset + character.len_utf8();
    }
    Some(end)
}

fn include_str_at(text: &str, after_name: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let mut index = rust_trivia_end(text, after_name);
    if bytes.get(index) != Some(&b'!') {
        return None;
    }
    index = rust_trivia_end(text, index + 1);
    let close = match bytes.get(index)? {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    index = rust_trivia_end(text, index + 1);
    let (path, end) = rust_string_value(text, index)?;
    index = rust_trivia_end(text, end);
    if bytes.get(index) == Some(&b',') {
        index = rust_trivia_end(text, index + 1);
    }
    (bytes.get(index) == Some(&close)).then_some((path, index + 1))
}

fn rust_trivia_end(text: &str, mut index: usize) -> usize {
    let bytes = text.as_bytes();
    loop {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        if bytes
            .get(index..)
            .is_some_and(|tail| tail.starts_with(b"//"))
        {
            index = text[index..]
                .find('\n')
                .map_or(bytes.len(), |end| index + end + 1);
        } else if bytes
            .get(index..)
            .is_some_and(|tail| tail.starts_with(b"/*"))
        {
            index = block_comment_end(bytes, index);
        } else {
            return index;
        }
    }
}

fn rust_string_value(text: &str, start: usize) -> Option<(String, usize)> {
    if text.as_bytes().get(start) == Some(&b'r') {
        return raw_string_value(text, start).map(|(value, end)| (value.to_string(), end));
    }
    if text.as_bytes().get(start) != Some(&b'"') {
        return None;
    }
    let end = quoted_end(text.as_bytes(), start, b'"');
    if text.as_bytes().get(end.checked_sub(1)?) != Some(&b'"') {
        return None;
    }
    decode_rust_string(&text[start + 1..end - 1]).map(|value| (value, end))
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

fn raw_string_value(text: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    let hashes = raw_hashes(bytes, start)?;
    let end = raw_string_end(bytes, start);
    let body_start = start + hashes + 2;
    let body_end = end.checked_sub(hashes + 1)?;
    (bytes.get(body_end) == Some(&b'"') && body_start <= body_end)
        .then(|| (&text[body_start..body_end], end))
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
    if (source.starts_with("resource") || source.starts_with("pub"))
        && let Some(is_header) = resource_header(source)
    {
        return is_header;
    }
    let mut words = source.split_whitespace();
    let first = words.next().unwrap_or("");
    if first == "pub" {
        return words.next().is_some_and(wizzy_declaration);
    }
    wizzy_declaration(first)
}

fn resource_header(source: &str) -> Option<bool> {
    use wizc::syntax::token::TokenKind;

    let lexed = syntax::lex(source).unwrap();
    let mut kinds = lexed.tokens.iter().map(|token| token.kind).filter(|kind| {
        !matches!(
            kind,
            TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment | TokenKind::DocComment
        )
    });
    let mut first = kinds.next();
    if first == Some(TokenKind::Pub) {
        first = kinds.next();
    }
    if first != Some(TokenKind::Resource) {
        return None;
    }
    Some(
        kinds.next() == Some(TokenKind::Ident)
            && matches!(
                kinds.next(),
                Some(TokenKind::LBrace | TokenKind::Lt | TokenKind::Eof)
            ),
    )
}

fn wizzy_declaration(word: &str) -> bool {
    matches!(
        word,
        "fn" | "struct"
            | "enum"
            | "trait"
            | "impl"
            | "interface"
            | "conform"
            | "effect"
            | "resource"
            | "import"
            | "let"
            | "var"
            | "const"
            | "test"
    )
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
    let mut referenced = HashSet::new();
    for rust_source in files_below(crate_root)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
    {
        for included in include_str_paths(&source(&rust_source)) {
            let portable = included.replace('\\', "/");
            let path = rust_source
                .parent()
                .expect("Rust source directory")
                .join(portable);
            if let Ok(path) = fs::canonicalize(path) {
                referenced.insert(path);
            }
        }
    }
    for path in wzi_files(&fixtures) {
        let canonical = fs::canonicalize(&path)
            .unwrap_or_else(|error| panic!("cannot resolve {}: {error}", path.display()));
        assert!(
            referenced.contains(&canonical),
            "{} is orphaned: no Rust include_str! references it",
            path.display()
        );
    }

    let embedded = fixture_root().join("embedded");
    let allowed = [
        "README.md",
        "layout-inputs",
        "programs",
        "projects",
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

/// Both continuation directions parse, and `wzi fmt` writes the leading one
/// ([ADR-0096]).
/// A hole the parser cannot read as an expression is reported once, at its
/// brace, and the lexical complaints about the text inside it go with the
/// reading that produced them ([ADR-0047]). Before this, one unescaped brace
/// in an embedded program drew seven errors, one of them about semicolons and
/// pointing inside a string literal.
#[test]
fn an_unparsed_hole_is_reported_at_its_brace() {
    assert_eq!(syntax_codes(UNPARSED_HOLE_EMBEDDED), vec!["unparsed-hole"]);
    assert_eq!(syntax_codes(UNPARSED_HOLE_TYPO), vec!["unparsed-hole"]);
    // A string nested inside the hole carries holes of its own; the skip
    // counts them rather than stopping at the first close it meets.
    assert_eq!(syntax_codes(UNPARSED_HOLE_NESTED), vec!["unparsed-hole"]);

    // The fix-it makes the literal brace the author meant.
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
    // The trailing form the author may type is accepted and rewritten.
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

#[test]
fn rust_tests_do_not_embed_wizzy_programs() {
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
        "move embedded Wizzy programs into checked-in fixtures:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn raw_rust_strings_cannot_hide_wizzy_programs() {
    let raw = [
        "const SOURCE: &str = r##\"",
        "fn",
        " hidden() {",
        "\n",
        "}",
        "\"##;",
    ]
    .concat();
    let escaped = [
        "const SOURCE: &str = \"",
        "fn",
        " hidden() {\\n",
        "}\\n",
        "\";",
    ]
    .concat();
    let hexadecimal = [
        "const SOURCE: &str = \"",
        "fn",
        " hidden() {\\x0a",
        "}\\x0a",
        "\";",
    ]
    .concat();
    let unicode = [
        "const SOURCE: &str = \"",
        "fn",
        " hidden() {\\u{a}",
        "}\\u{000A}",
        "\";",
    ]
    .concat();
    let carriage_return = [
        "const SOURCE: &str = \"",
        "fn",
        " hidden() {\\r",
        "}\\r",
        "\";",
    ]
    .concat();

    assert_eq!(
        embedded_program_offsets(&raw),
        vec![raw.find("r##\"").unwrap()]
    );
    assert_eq!(
        embedded_program_offsets(&escaped),
        vec![escaped.find('"').unwrap()]
    );
    assert_eq!(
        embedded_program_offsets(&hexadecimal),
        vec![hexadecimal.find('"').unwrap()]
    );
    assert_eq!(
        embedded_program_offsets(&unicode),
        vec![unicode.find('"').unwrap()]
    );
    assert_eq!(
        embedded_program_offsets(&carriage_return),
        vec![carriage_return.find('"').unwrap()]
    );
}

#[test]
fn interface_and_conform_declarations_are_embedded_programs() {
    for source in [
        [
            "interface",
            " Describe {\n    fn describe(value: Self) -> String\n}\n",
        ]
        .concat(),
        ["pub interface", " Describe {\n}\n"].concat(),
        ["conform", " Point to Describe {\n}\n"].concat(),
    ] {
        let rust = format!("const SOURCE: &str = {source:?};");
        assert_eq!(
            embedded_program_offsets(&rust),
            vec![rust.find('"').unwrap()],
            "{source:?}"
        );
    }
}

#[test]
fn resource_headers_are_distinct_from_diagnostic_text() {
    for source in [
        ["resource", " Ledger {\n    name: String\n}\n"].concat(),
        ["pub resource", " Ledger<T> {\n    value: T\n}\n"].concat(),
        [
            "// owner\n",
            "resource",
            " /* name */ Ledger /* body */ {\n",
        ]
        .concat(),
        ["pub /* visibility */ resource", " Ledger\n"].concat(),
        ["resource", " Ledger\n"].concat(),
        ["resource", " Ledger<\n"].concat(),
    ] {
        let rust = format!("const SOURCE: &str = {source:?};");
        assert_eq!(
            embedded_program_offsets(&rust),
            vec![rust.find('"').unwrap()],
            "{source:?}"
        );
    }
    for source in [
        "resource limit reached: guest-call-depth (limit 4000, attempted 4001)\n",
        "resource Ledger diagnostics follow\n",
        "pub resource usage summary\n",
    ] {
        let rust = format!("const MESSAGE: &str = {source:?};");
        assert!(embedded_program_offsets(&rust).is_empty(), "{source:?}");
    }
}

#[test]
fn only_real_include_str_macros_reference_fixtures() {
    let fixture = ["fixtures/embedded/programs/", "not_a_real_fixture-01.wzi"].concat();
    let comment = format!("// include_str!(\"{fixture}\")\n");
    let dead_string = format!("const DEAD: &str = \"include_str!(\\\"{fixture}\\\")\";");
    assert!(include_str_paths(&comment).is_empty());
    assert!(include_str_paths(&dead_string).is_empty());

    let windows = fixture.replace('/', "\\");
    let actual = format!("const LIVE: &str = include_str /* exact */ ! (r#\"{windows}\"#);");
    assert_eq!(include_str_paths(&actual), vec![windows.clone()]);
    assert_eq!(windows.replace('\\', "/"), fixture);
}
