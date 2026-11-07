use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::diagnostics::{Applicability, FixIt, Label, Severity, TextEdit};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::tree::{Node, NodeId, SyntaxTree};

struct CancelAtSort(CompilerControl);

impl Budget for CancelAtSort {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.0.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.0.overflow_error()
    }

    fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.0.charge_sort(items, key_bytes)?;
        assert!(self.0.cancel_handle().cancel());
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.0.speculation()
    }
}

/// Each lexical complaint inside one of `unparsed_holes` is taken as made in that hole.
fn fixture(
    lexical: Vec<Diagnostic>,
    syntactic: Vec<Diagnostic>,
    unparsed_holes: Vec<Span>,
) -> (Lexed, Parsed) {
    let holes = lexical
        .iter()
        .enumerate()
        .filter_map(|(index, diagnostic)| {
            unparsed_holes
                .iter()
                .find(|hole| diagnostic.span.start >= hole.start && diagnostic.span.end <= hole.end)
                .map(|hole| (index as u32, hole.start))
        })
        .collect();
    let mut unparsed_holes: Vec<u32> = unparsed_holes.into_iter().map(|hole| hole.start).collect();
    unparsed_holes.sort_unstable();
    (
        Lexed {
            tokens: Vec::new(),
            diagnostics: lexical,
            holes,
            hole_parents: Vec::new(),
        },
        Parsed {
            tree: SyntaxTree {
                nodes: vec![Node {
                    kind: NodeKind::Module,
                    span: Span::new(0, 0),
                    children: Vec::new(),
                }],
                root: NodeId(0),
            },
            diagnostics: syntactic,
            unparsed_holes,
        },
    )
}

fn marker(code: &'static str, start: u32, end: u32) -> Diagnostic {
    Diagnostic::error(code, Span::new(start, end), "")
}

fn control(limits: CompilerLimits) -> CompilerControl {
    CompilerControl::new(limits.validate().unwrap())
}

#[test]
fn rejected_hole_diagnostics_end_before_the_following_statement() {
    let source = "fn f() {\nassert \"{\" == \"{\"\nlet next = 1;\n}\n";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    let diagnostics = diagnostics(&lexed, &parsed);
    assert_eq!(
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        ["unparsed-hole", "no-semicolons"]
    );
    assert_eq!(parsed.unparsed_holes.len(), 1);
    assert_eq!(
        parsed.unparsed_holes[0],
        source.find("\"{").unwrap() as u32 + 1
    );
    assert_eq!(diagnostics[0].fixits[0].edits.len(), 1);
    assert_eq!(diagnostics[0].fixits[0].edits[0].replacement, "{{");
    let control = control(CompilerLimits::V1);
    let metered = diagnostics_in(&control, &lexed, &parsed).unwrap();
    assert_eq!(metered, diagnostics);
    let mut visited = Vec::new();
    visit_in(&control, &lexed, &parsed, |diagnostic| {
        visited.push(diagnostic.code);
        Ok(())
    })
    .unwrap();
    visited.sort_unstable();
    assert_eq!(visited, ["no-semicolons", "unparsed-hole"]);

    // A hole that fails inside a hole that fails is marked once, though both went unparsed.
    let source = "fn f() {\nlet s = \"{\"{x y}\" y}\"\n}\n";
    let parsed = crate::syntax::parse(source).unwrap();
    let braces: Vec<u32> = source
        .match_indices("\"{")
        .map(|(at, _)| at as u32 + 1)
        .collect();
    assert_eq!(parsed.unparsed_holes, braces);
}

#[test]
fn rejected_format_spec_keeps_its_existing_primary_diagnostic() {
    let source = "fn f() {\nlet s = \"{n:.2\"\nlet next = 1\n}\n";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    assert!(parsed.unparsed_holes.is_empty());
    assert_eq!(
        diagnostics(&lexed, &parsed)
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        ["unterminated-format-spec"]
    );
}

#[test]
fn collectors_preserve_stable_order_complete_payloads_and_hole_boundaries() {
    let lexical_tie = Diagnostic {
        code: "lexical-tie",
        severity: Severity::Warning,
        span: Span::new(4, 6),
        message: "a warning with \u{3bb}".to_string(),
        labels: vec![
            Label {
                span: Span::new(1, 2),
                message: "first label".to_string(),
            },
            Label {
                span: Span::new(6, 6),
                message: String::new(),
            },
        ],
        fixits: vec![
            FixIt {
                message: "replace and remove".to_string(),
                applicability: Applicability::MachineApplicable,
                edits: vec![
                    TextEdit {
                        span: Span::new(4, 6),
                        replacement: "\u{3bb}".to_string(),
                    },
                    TextEdit {
                        span: Span::new(8, 9),
                        replacement: String::new(),
                    },
                ],
            },
            FixIt {
                message: "insert".to_string(),
                applicability: Applicability::MaybeIncorrect,
                edits: vec![TextEdit {
                    span: Span::new(6, 6),
                    replacement: ")".to_string(),
                }],
            },
        ],
    };
    let parser_tie = marker("parser-tie", 4, 6);
    let wide = marker("same-start-wide", 4, 7);
    let left = marker("left-overlap", 9, 11);
    let right = marker("right-overlap", 19, 21);
    let late = marker("late", 30, 31);
    let early = marker("early", 1, 2);
    let parser_in_hole = marker("parser-in-hole", 12, 13);
    let (lexed, parsed) = fixture(
        vec![
            late.clone(),
            marker("contained", 12, 13),
            lexical_tie.clone(),
            right.clone(),
            marker("whole-hole", 10, 20),
            left.clone(),
            wide.clone(),
            marker("empty-at-hole-end", 20, 20),
        ],
        vec![parser_tie.clone(), parser_in_hole.clone(), early.clone()],
        vec![Span::new(40, 45), Span::new(10, 20)],
    );
    let original = (lexed.clone(), parsed.clone());
    let expected = vec![
        early,
        lexical_tie,
        parser_tie,
        wide,
        left,
        parser_in_hole,
        right,
        late,
    ];
    let meter = control(CompilerLimits {
        diagnostics: 0,
        ..CompilerLimits::V1
    });
    assert_eq!(diagnostics(&lexed, &parsed), expected);
    assert_eq!(diagnostics_in(&meter, &lexed, &parsed).unwrap(), expected);
    assert_eq!(meter.usage().diagnostics, 0);
    assert_eq!((lexed, parsed), original);
}

#[test]
fn exact_projection_limits_refuse_the_whole_answer_after_partial_preparation() {
    let (lexed, parsed) = fixture(
        vec![marker("later", 2, 3)],
        vec![marker("earlier", 0, 1)],
        Vec::new(),
    );
    let expected = vec![marker("earlier", 0, 1), marker("later", 2, 3)];
    for (work, storage, succeeds) in [(55, 160, true), (54, 160, false), (55, 159, false)] {
        let meter = control(CompilerLimits {
            work,
            storage,
            diagnostics: 0,
            ..CompilerLimits::V1
        });
        let answer = diagnostics_in(&meter, &lexed, &parsed);
        if succeeds {
            assert_eq!(answer.unwrap(), expected);
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: 55,
                    storage: 160,
                    ..CompilerUsage::default()
                }
            );
            meter.try_publish().unwrap();
        } else {
            let error = answer.expect_err("no partial projection");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert!(meter.usage().storage >= 96);
            assert_eq!(meter.try_publish(), Err(error.clone()));
            assert_eq!(diagnostics_in(&meter, &lexed, &parsed), Err(error));
        }
        assert_eq!(meter.usage().diagnostics, 0);
        assert_eq!(diagnostics(&lexed, &parsed), expected);
    }
    let fresh = control(CompilerLimits::V1);
    assert_eq!(diagnostics_in(&fresh, &lexed, &parsed).unwrap(), expected);
}

#[test]
fn cancellation_rejects_empty_and_fully_prepared_projections() {
    let cancelled = control(CompilerLimits::V1);
    assert!(cancelled.cancel_handle().cancel());
    let (empty_lexed, empty_parsed) = fixture(Vec::new(), Vec::new(), Vec::new());
    assert_eq!(
        diagnostics_in(&cancelled, &empty_lexed, &empty_parsed),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());

    let (lexed, parsed) = fixture(
        vec![marker("later", 2, 3)],
        vec![marker("earlier", 0, 1)],
        Vec::new(),
    );
    let meter = CancelAtSort(control(CompilerLimits::V1));
    assert_eq!(
        diagnostics_in(&meter, &lexed, &parsed),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        meter.0.usage(),
        CompilerUsage {
            work: 55,
            storage: 160,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(meter.0.try_publish(), Err(CompilerError::Cancelled));
    let fresh = control(CompilerLimits::V1);
    assert_eq!(
        diagnostics_in(&fresh, &lexed, &parsed).unwrap(),
        diagnostics(&lexed, &parsed)
    );
}
