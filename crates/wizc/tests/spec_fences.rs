//! Every claimed Wizzy fence in the language specification is syntax-checked.
//!
//! A fence may say `wzi no-parse` only when it deliberately shows an invalid
//! program or a fragment that is not a program. Any other text after `wzi` is
//! an unknown policy and fails the gate.
//!
//! This holds syntax, not byte equality with `wzi fmt`: the formatter accepts
//! modules, while the chapters also show block fragments and fences whose
//! blank-line-separated paragraphs alternate between item and block context.
//! Wrapping those fragments would make indentation and multiline-string layout
//! properties of a synthetic function rather than of the displayed example.

use std::fs;
use std::path::{Path, PathBuf};

use wizc::syntax::{lexer, parser};

const VALID_MODULE: &str =
    include_str!("fixtures/embedded/programs/spec_fences/a_small_module_parses-01.wzi");
const BLOCK_CONTEXT: &str =
    include_str!("fixtures/embedded/templates/spec_fences/block_context-01.wzi");
const STATEMENT_FRAGMENT: &str =
    include_str!("fixtures/embedded/templates/spec_fences/a_statement_fragment-01.wzi");
const IDENTIFIER_FRAGMENT: &str =
    include_str!("fixtures/embedded/templates/spec_fences/an_identifier_fragment-01.wzi");
const INVALID_BINDING: &str =
    include_str!("fixtures/embedded/syntax-errors/spec_fences/a_binding_needs_a_pattern-01.wzi");
const BLOCK_CONTEXT_MARKER: &str = "__SPEC_FENCE_BODY__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Policy {
    Check,
    NoParse,
}

#[derive(Debug, PartialEq, Eq)]
struct Fence {
    line: usize,
    policy: Policy,
    body: String,
}

#[derive(Debug, PartialEq, Eq)]
struct MarkdownError {
    line: usize,
    message: String,
}

#[derive(Debug, PartialEq, Eq)]
enum FenceSyntax {
    Valid,
    Invalid(Vec<(usize, &'static str)>),
    UnneededOptOut,
}

#[derive(Clone, Copy)]
struct Opening<'a> {
    indent: usize,
    marker: u8,
    length: usize,
    info: &'a str,
}

struct ActiveFence {
    line: usize,
    indent: usize,
    marker: u8,
    length: usize,
    policy: Option<Policy>,
    is_wzi: bool,
    body: String,
}

fn markdown_files(root: &Path) -> Vec<PathBuf> {
    fn visit(path: &Path, files: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = fs::read_dir(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
            .map(|entry| entry.expect("spec directory entry").path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                visit(&entry, files);
            } else if entry.extension().is_some_and(|extension| extension == "md") {
                files.push(entry);
            }
        }
    }

    let mut files = Vec::new();
    visit(root, &mut files);
    files
}

fn markdown_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if matches!(bytes[index], b'\n' | b'\r') {
            lines.push(&text[start..index]);
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                index += 1;
            }
            start = index + 1;
        }
        index += 1;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn opening(line: &str) -> Option<Opening<'_>> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|byte| **byte == b' ').count();
    if indent > 3 {
        return None;
    }
    let marker = *bytes.get(indent)?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let length = bytes[indent..]
        .iter()
        .take_while(|byte| **byte == marker)
        .count();
    if length < 3 {
        return None;
    }
    let info = line[indent + length..].trim_matches([' ', '\t']);
    if marker == b'`' && info.contains('`') {
        return None;
    }
    Some(Opening {
        indent,
        marker,
        length,
        info,
    })
}

fn is_closing(line: &str, marker: u8, opening_length: usize) -> bool {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|byte| **byte == b' ').count();
    if indent > 3 || bytes.get(indent) != Some(&marker) {
        return false;
    }
    let length = bytes[indent..]
        .iter()
        .take_while(|byte| **byte == marker)
        .count();
    length >= opening_length
        && bytes[indent + length..]
            .iter()
            .all(|byte| matches!(byte, b' ' | b'\t'))
}

fn policy(info: &str) -> Result<Option<Policy>, String> {
    let mut words = info.split_ascii_whitespace();
    if words.next() != Some("wzi") {
        return Ok(None);
    }
    match (words.next(), words.next()) {
        (None, None) => Ok(Some(Policy::Check)),
        (Some("no-parse"), None) => Ok(Some(Policy::NoParse)),
        _ => Err(format!(
            "unknown Wizzy fence policy `{info}`; use `wzi` or `wzi no-parse`"
        )),
    }
}

fn strip_fence_indent(line: &str, indent: usize) -> &str {
    let removable = line
        .as_bytes()
        .iter()
        .take(indent)
        .take_while(|byte| **byte == b' ')
        .count();
    &line[removable..]
}

fn extract_wzi_fences(text: &str) -> Result<Vec<Fence>, Vec<MarkdownError>> {
    let mut fences = Vec::new();
    let mut errors = Vec::new();
    let mut active: Option<ActiveFence> = None;

    for (index, line) in markdown_lines(text).into_iter().enumerate() {
        let line_number = index + 1;
        if let Some(fence) = &mut active {
            if is_closing(line, fence.marker, fence.length) {
                let fence = active.take().expect("active fence");
                if let Some(policy) = fence.policy {
                    fences.push(Fence {
                        line: fence.line,
                        policy,
                        body: fence.body,
                    });
                }
            } else {
                fence.body.push_str(strip_fence_indent(line, fence.indent));
                fence.body.push('\n');
            }
            continue;
        }

        let Some(opening) = opening(line) else {
            continue;
        };
        let (policy, is_wzi) = match policy(opening.info) {
            Ok(policy) => (policy, policy.is_some()),
            Err(message) => {
                errors.push(MarkdownError {
                    line: line_number,
                    message,
                });
                (None, true)
            }
        };
        active = Some(ActiveFence {
            line: line_number,
            indent: opening.indent,
            marker: opening.marker,
            length: opening.length,
            policy,
            is_wzi,
            body: String::new(),
        });
    }

    if let Some(fence) = active
        && fence.is_wzi
    {
        errors.push(MarkdownError {
            line: fence.line,
            message: "unterminated Wizzy fence".to_string(),
        });
    }

    if errors.is_empty() {
        Ok(fences)
    } else {
        Err(errors)
    }
}

fn parser_diagnostics(source: &str) -> Vec<(usize, &'static str)> {
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let mut diagnostics = lexed.diagnostics;
    diagnostics.extend(parsed.diagnostics);
    diagnostics.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            let offset = (diagnostic.span.start as usize).min(source.len());
            let line = source[..offset]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1;
            (line, diagnostic.code)
        })
        .collect()
}

fn context_diagnostics(source: &str) -> Vec<(usize, &'static str)> {
    let module = parser_diagnostics(source);
    if module.is_empty() {
        return module;
    }

    let body = source.strip_suffix('\n').unwrap_or(source);
    let wrapped = BLOCK_CONTEXT.replacen(BLOCK_CONTEXT_MARKER, body, 1);
    let fragment = parser_diagnostics(&wrapped);
    if fragment.is_empty() {
        return fragment;
    }

    if fragment.len() < module.len() {
        fragment
            .into_iter()
            .map(|(line, code)| (line.saturating_sub(1).max(1), code))
            .collect()
    } else {
        module
    }
}

fn syntax_diagnostics(source: &str) -> Vec<(usize, &'static str)> {
    let whole = context_diagnostics(source);
    if whole.is_empty() {
        return whole;
    }

    let mut paragraphs = Vec::new();
    let mut paragraph = String::new();
    for line in source.lines() {
        if line.trim().is_empty() {
            if !paragraph.is_empty() {
                paragraphs.push(std::mem::take(&mut paragraph));
            }
        } else {
            paragraph.push_str(line);
            paragraph.push('\n');
        }
    }
    if !paragraph.is_empty() {
        paragraphs.push(paragraph);
    }
    if paragraphs.len() > 1
        && paragraphs
            .iter()
            .all(|paragraph| context_diagnostics(paragraph).is_empty())
    {
        Vec::new()
    } else {
        whole
    }
}

fn validate_fence(fence: &Fence) -> FenceSyntax {
    let diagnostics = syntax_diagnostics(&fence.body);
    match (fence.policy, diagnostics.is_empty()) {
        (Policy::Check, true) | (Policy::NoParse, false) => FenceSyntax::Valid,
        (Policy::Check, false) => FenceSyntax::Invalid(diagnostics),
        (Policy::NoParse, true) => FenceSyntax::UnneededOptOut,
    }
}

#[test]
fn every_claimed_spec_fence_is_valid_wizzy_syntax() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let spec = repository.join("docs/spec");
    let mut failures = Vec::new();
    let mut checked = 0;
    let mut skipped = 0;

    for path in markdown_files(&spec) {
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        let relative = path.strip_prefix(&repository).unwrap_or(&path);
        let fences = match extract_wzi_fences(&text) {
            Ok(fences) => fences,
            Err(errors) => {
                failures.extend(errors.into_iter().map(|error| {
                    format!("{}:{}: {}", relative.display(), error.line, error.message)
                }));
                continue;
            }
        };
        for fence in fences {
            match fence.policy {
                Policy::Check => checked += 1,
                Policy::NoParse => skipped += 1,
            }
            match validate_fence(&fence) {
                FenceSyntax::Valid => {}
                FenceSyntax::UnneededOptOut => failures.push(format!(
                    "{}:{}: `wzi no-parse` is unnecessary; this fence now parses",
                    relative.display(),
                    fence.line
                )),
                FenceSyntax::Invalid(diagnostics) => {
                    for (body_line, code) in diagnostics {
                        failures.push(format!(
                            "{}:{}: `{code}` in Wizzy fence opened on line {}",
                            relative.display(),
                            fence.line + body_line,
                            fence.line
                        ));
                    }
                }
            }
        }
    }

    assert!(
        checked + skipped >= 80,
        "only {} Wizzy fences found; is the Markdown scan working?",
        checked + skipped
    );
    assert!(
        failures.is_empty(),
        "every `wzi` fence in docs/spec must parse; use `wzi no-parse` only for an intentionally invalid or non-program fragment:\n{}",
        failures.join("\n")
    );
}

#[test]
fn extracts_long_and_indented_fences_with_commonmark_closers() {
    let markdown = format!(
        " ````wzi\r\n {} ```\r\n `````   \r\n  ~~~wzi no-parse\r  {}  ~~~~\r",
        VALID_MODULE.replace('\n', "\r\n"),
        IDENTIFIER_FRAGMENT.replace('\n', "\r"),
    );
    assert_eq!(
        extract_wzi_fences(&markdown),
        Ok(vec![
            Fence {
                line: 1,
                policy: Policy::Check,
                body: format!("{VALID_MODULE}```\n"),
            },
            Fence {
                line: 5,
                policy: Policy::NoParse,
                body: IDENTIFIER_FRAGMENT.to_string(),
            },
        ])
    );
}

#[test]
fn wrong_markers_and_trailing_text_do_not_close_a_fence() {
    let markdown = format!("~~~~wzi\n```\n~~~~ not a close\n{VALID_MODULE}~~~~\n",);
    assert_eq!(
        extract_wzi_fences(&markdown),
        Ok(vec![Fence {
            line: 1,
            policy: Policy::Check,
            body: format!("```\n~~~~ not a close\n{VALID_MODULE}"),
        }])
    );
}

#[test]
fn rejects_unknown_policies_and_unterminated_wizzy_fences() {
    let unknown_markdown = format!("```wzi no-parse extra\n{IDENTIFIER_FRAGMENT}```\n");
    let unknown = extract_wzi_fences(&unknown_markdown).expect_err("unknown policy must fail");
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].line, 1);
    assert!(unknown[0].message.contains("unknown Wizzy fence policy"));

    assert_eq!(
        extract_wzi_fences(&format!("~~~wzi\n{VALID_MODULE}")),
        Err(vec![MarkdownError {
            line: 1,
            message: "unterminated Wizzy fence".to_string(),
        }])
    );
}

#[test]
fn ignores_indented_code_and_backtick_bearing_info_strings() {
    let markdown = concat!(
        "    ```wzi\n",
        "    not a fence\n",
        "    ```\n",
        "```wzi`attribute\n",
        "also not a fence\n",
        "```\n",
    );
    assert_eq!(extract_wzi_fences(markdown), Ok(Vec::new()));
}

#[test]
fn claimed_invalid_syntax_is_not_hidden_by_the_opt_out() {
    let markdown = format!("```wzi\n{INVALID_BINDING}```\n```wzi no-parse\n{INVALID_BINDING}```\n");
    let fences = extract_wzi_fences(&markdown).expect("valid fence policies");
    assert!(!syntax_diagnostics(&fences[0].body).is_empty());
    assert_eq!(fences[1].policy, Policy::NoParse);
}

#[test]
fn accepts_both_modules_and_statement_fragments() {
    assert!(syntax_diagnostics(VALID_MODULE).is_empty());
    assert!(syntax_diagnostics(STATEMENT_FRAGMENT).is_empty());
}

#[test]
fn no_parse_is_a_ratchet_not_a_blanket_suppression() {
    let fence = Fence {
        line: 1,
        policy: Policy::NoParse,
        body: VALID_MODULE.to_string(),
    };
    assert_eq!(validate_fence(&fence), FenceSyntax::UnneededOptOut);
}
