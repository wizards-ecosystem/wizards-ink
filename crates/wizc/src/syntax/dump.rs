//! A canonical text form of what the syntax layer makes of a source, which the Wizzy frontend writes too.

use std::fmt::Write as _;

use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::syntax::lexer::Lexed;
use crate::syntax::tree::{Child, NodeId, SyntaxTree};

/// The lexer's tokens, its diagnostics, and which of them were made inside which interpolation hole.
pub fn lexed(lexed: &Lexed) -> String {
    let mut text = String::new();
    for token in &lexed.tokens {
        line(
            &mut text,
            format_args!(
                "token {} {} {}",
                canonical(&format!("{:?}", token.kind)),
                token.span.start,
                token.span.end
            ),
        );
    }
    for diagnostic in &lexed.diagnostics {
        write_diagnostic(&mut text, diagnostic);
    }
    for (index, brace) in &lexed.holes {
        line(&mut text, format_args!("inside {index} {brace}"));
    }
    for (brace, parent) in &lexed.hole_parents {
        match parent {
            Some(parent) => line(&mut text, format_args!("hole {brace} {parent}")),
            None => line(&mut text, format_args!("hole {brace} -")),
        }
    }
    text
}

/// The tree from its root, depth first: a node, its token and node children in order, then `end`. No node
/// is named by its index, so how a tree numbers its nodes is its own affair.
pub fn parsed(tree: &SyntaxTree, diagnostics: &[Diagnostic]) -> String {
    let mut text = String::new();
    write_node(&mut text, tree, tree.root);
    for diagnostic in diagnostics {
        write_diagnostic(&mut text, diagnostic);
    }
    text
}

/// The formatter's canonical text as one quoted line, or `format refused` where it formats nothing.
pub fn formatted(text: Option<&str>) -> String {
    match text {
        Some(text) => format!(
            "format {}
",
            quoted(text)
        ),
        None => "format refused
"
        .to_string(),
    }
}

fn write_node(text: &mut String, tree: &SyntaxTree, id: NodeId) {
    let node = tree.node(id);
    line(
        text,
        format_args!(
            "node {} {} {}",
            canonical(&format!("{:?}", node.kind)),
            node.span.start,
            node.span.end
        ),
    );
    for child in &node.children {
        match child {
            Child::Node(id) => write_node(text, tree, *id),
            Child::Token(index) => line(text, format_args!("token {index}")),
        }
    }
    text.push_str("end\n");
}

fn line(text: &mut String, arguments: std::fmt::Arguments<'_>) {
    let _ = text.write_fmt(arguments);
    text.push('\n');
}

fn write_diagnostic(text: &mut String, diagnostic: &Diagnostic) {
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    line(
        text,
        format_args!(
            "diagnostic {severity} {} {} {} {}",
            diagnostic.code,
            diagnostic.span.start,
            diagnostic.span.end,
            quoted(&diagnostic.message)
        ),
    );
    for label in &diagnostic.labels {
        line(
            text,
            format_args!(
                "label {} {} {}",
                label.span.start,
                label.span.end,
                quoted(&label.message)
            ),
        );
    }
    for fixit in &diagnostic.fixits {
        let applicability = match fixit.applicability {
            Applicability::MachineApplicable => "machine",
            Applicability::MaybeIncorrect => "maybe",
        };
        line(
            text,
            format_args!("fixit {applicability} {}", quoted(&fixit.message)),
        );
        for edit in &fixit.edits {
            line(
                text,
                format_args!(
                    "edit {} {} {}",
                    edit.span.start,
                    edit.span.end,
                    quoted(&edit.replacement)
                ),
            );
        }
    }
}

/// A kind's name as a Wizzy enum variant spells it: no capital directly after another (`LParen` is `Lparen`).
fn canonical(name: &str) -> String {
    let mut previous_upper = false;
    name.chars()
        .map(|character| {
            let shown = if previous_upper {
                character.to_ascii_lowercase()
            } else {
                character
            };
            previous_upper = character.is_ascii_uppercase();
            shown
        })
        .collect()
}

/// Text between quotes, with only the quote, the backslash and control characters escaped.
fn quoted(message: &str) -> String {
    let mut text = String::from("\"");
    for character in message.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            character if (character as u32) < 0x20 || character as u32 == 0x7f => {
                let _ = write!(text, "\\u{{{:X}}}", character as u32);
            }
            character => text.push(character),
        }
    }
    text.push('"');
    text
}
