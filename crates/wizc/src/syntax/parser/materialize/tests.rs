use super::*;

use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits, CompilerUsage};
use crate::db::phase::with_test_meter;
use crate::diagnostics::Applicability;
use crate::syntax::kind::NodeKind::*;
use crate::syntax::parser::{Parser, T, parse_with_meter};

fn limits(work: u64, storage: u64) -> CompilerLimits {
    CompilerLimits {
        work,
        storage,
        ..CompilerLimits::default()
    }
}

fn budget(limits: CompilerLimits) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits,
    }
}

fn cursor_fixture<'source, 'meter, 'db>(
    source: &'source str,
    lexed: &'source Lexed,
    meter: &'meter PhaseMeter<'db>,
) -> Parser<'source, 'meter, 'db> {
    Parser {
        meter,
        source,
        lexed,
        significant: lexed
            .tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| !is_trivia(token.kind) && token.kind != T::Eof)
            .map(|(index, _)| index)
            .collect(),
        position: 0,
        events: Vec::new(),
        event_capacity: 0,
        diagnostics: Vec::new(),
        diagnostic_capacity: 0,
        unparsed_holes: Vec::new(),
        hole_capacity: 0,
        newlines_significant: true,
        depth: 0,
        depth_refusals: 0,
        reported_too_deep: false,
    }
}

fn old_span(lexed: &Lexed, nodes: &[Node], children: &[Child]) -> Span {
    let mut start = u32::MAX;
    let mut end = 0;
    for child in children {
        let span = match child {
            Child::Token(index) => {
                let token = lexed.tokens[*index as usize];
                if is_trivia(token.kind) || token.kind == T::Eof {
                    continue;
                }
                token.span
            }
            Child::Node(id) => {
                let span = nodes[id.0 as usize].span;
                if span.is_empty() {
                    continue;
                }
                span
            }
        };
        start = start.min(span.start);
        end = end.max(span.end);
    }
    if start != u32::MAX {
        return Span::new(start, end);
    }
    let at = children.first().map_or(0, |child| match child {
        Child::Token(index) => lexed.tokens[*index as usize].span.start,
        Child::Node(id) => nodes[id.0 as usize].span.start,
    });
    Span::new(at, at)
}

fn assert_refusal_budgets(source: &str, expected: &[&str]) {
    let lexed = crate::syntax::lex(source).unwrap();
    let run = |limits| {
        with_test_meter(limits, source, |meter, _| {
            parse_with_meter(source, &lexed, meter)
        })
    };
    let (result, usage) = run(CompilerLimits::V1);
    let parsed = result.unwrap();
    assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    assert_eq!(
        parsed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        expected
    );
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let limits = limits(work, storage);
        let (result, actual) = run(limits);
        if success {
            assert_eq!(result.unwrap().tree.reconstruct(&lexed, source), source);
            assert_eq!(actual, usage);
        } else {
            assert_eq!(result.unwrap_err(), budget(limits));
        }
    }
    let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, control| {
        control.cancel_handle().cancel();
        parse_with_meter(source, &lexed, meter)
    });
    assert_eq!(result.unwrap_err(), CompilerError::Cancelled);
}

#[test]
fn empty_parse_has_a_fixed_exclusive_bill_and_never_returns_a_partial_tree() {
    let lexed = crate::syntax::lex("").unwrap();
    let inspection_work = if cfg!(debug_assertions) {
        1 + 1 + 2 + 1
    } else {
        0
    };
    let inspection_storage = if cfg!(debug_assertions) {
        3 * 64 + 2 * 4 * 8
    } else {
        0
    };
    let expected = CompilerUsage {
        work: 12 + inspection_work,
        storage: 10 * 64 + 5 * 4 * 8 + inspection_storage,
        ..CompilerUsage::default()
    };
    for limits in [
        limits(expected.work, expected.storage),
        limits(expected.work + 1, expected.storage + 1),
    ] {
        let (result, usage) =
            with_test_meter(limits, "", |meter, _| parse_with_meter("", &lexed, meter));
        let parsed = result.unwrap();
        assert_eq!(usage, expected);
        assert!(parsed.diagnostics.is_empty());
        assert!(parsed.unparsed_holes.is_empty());
        assert_eq!(parsed.tree.root, NodeId(0));
        assert_eq!(parsed.tree.nodes.len(), 1);
        assert_eq!(parsed.tree.nodes[0].kind, Module);
        assert_eq!(parsed.tree.nodes[0].span, Span::new(0, 0));
        assert_eq!(parsed.tree.nodes[0].children, [Child::Token(0)]);
    }
    for limits in [
        limits(expected.work - 1, expected.storage),
        limits(expected.work, expected.storage - 1),
    ] {
        let (result, _) =
            with_test_meter(limits, "", |meter, _| parse_with_meter("", &lexed, meter));
        assert_eq!(result.unwrap_err(), budget(limits));
    }
}

#[test]
fn wrapping_a_finished_node_links_forward_without_moving_events() {
    let lexed = crate::syntax::lex("").unwrap();
    let (result, usage) = with_test_meter(CompilerLimits::default(), "", |meter, control| {
        let mut parser = cursor_fixture("", &lexed, meter);
        let opened = parser.open()?;
        let closed = parser.close(opened, LiteralExpr)?;
        let before = control.usage();
        let wrapper = parser.open_before(closed)?;
        assert_eq!(control.usage().work, 5);
        assert_eq!(control.usage().storage, 416);
        assert_eq!(wrapper.index, 2);
        assert!(matches!(
            parser.events.as_slice(),
            [
                Event::Open {
                    kind: LiteralExpr,
                    forward_parent: Some(2)
                },
                Event::Close,
                Event::Open {
                    kind: ErrorTree,
                    forward_parent: None
                }
            ]
        ));
        assert_eq!(control.usage().work - before.work, 2);
        assert_eq!(control.usage().storage - before.storage, 128);
        let outer = parser.close(wrapper, FieldExpr)?;
        let again = parser.open_before(closed)?;
        assert_eq!(again.index, 4);
        assert!(matches!(
            parser.events[2],
            Event::Open {
                kind: FieldExpr,
                forward_parent: Some(2)
            }
        ));
        assert!(matches!(
            parser.events[outer.index],
            Event::Open {
                kind: FieldExpr,
                ..
            }
        ));
        Ok(())
    });
    result.unwrap();
    assert_eq!(usage.work, 14);
    assert_eq!(usage.storage, 704);

    let limited = limits(4, 416);
    let (result, _) = with_test_meter(limited, "", |meter, _| {
        let mut parser = cursor_fixture("", &lexed, meter);
        let opened = parser.open()?;
        let closed = parser.close(opened, LiteralExpr)?;
        let result = parser.open_before(closed);
        assert!(matches!(
            parser.events.as_slice(),
            [
                Event::Open {
                    kind: LiteralExpr,
                    forward_parent: None
                },
                Event::Close
            ]
        ));
        result.map(|_| ())
    });
    assert_eq!(result.unwrap_err(), budget(limited));
}

#[test]
fn the_tree_pass_is_charged_and_observes_cancellation() {
    let lexed = crate::syntax::lex("").unwrap();
    let events = || {
        [
            Event::Open {
                kind: Module,
                forward_parent: None,
            },
            Event::Close,
        ]
    };
    let (result, usage) = with_test_meter(limits(6, 384), "", |meter, _| {
        materialize_tree(&lexed, &mut events(), meter)
    });
    assert_eq!(result.unwrap().nodes.len(), 1);
    assert_eq!(usage.work, 6);
    assert_eq!(usage.storage, 384);
    let limited = limits(5, 384);
    let (result, _) = with_test_meter(limited, "", |meter, _| {
        materialize_tree(&lexed, &mut events(), meter)
    });
    assert_eq!(result.unwrap_err(), budget(limited));

    let (result, usage) = with_test_meter(limits(6, 384), "", |meter, control| {
        assert!(control.cancel_handle().cancel());
        materialize_tree(&lexed, &mut events(), meter)
    });
    assert_eq!(result.unwrap_err(), CompilerError::Cancelled);
    assert_eq!(usage, CompilerUsage::default());
}

#[test]
fn forward_parents_open_the_outermost_wrapper_first() {
    let source = "a.b.c";
    let lexed = crate::syntax::lex(source).unwrap();
    let (result, _) = with_test_meter(CompilerLimits::default(), source, |meter, _| {
        let mut parser = cursor_fixture(source, &lexed, meter);
        let name = parser.open()?;
        parser.advance()?;
        let mut closed = parser.close(name, NameExpr)?;
        for _ in 0..2 {
            let field = parser.open_before(closed)?;
            parser.advance()?;
            parser.advance()?;
            closed = parser.close(field, FieldExpr)?;
        }
        materialize_tree(&lexed, &mut parser.events, meter)
    });
    let tree = result.unwrap();
    let root = &tree.nodes[tree.root.0 as usize];
    assert_eq!(root.kind, FieldExpr);
    assert_eq!(root.span, Span::new(0, 5));
    let Child::Node(inner) = root.children[0] else {
        panic!("the outer field wraps the inner one");
    };
    assert_eq!(tree.nodes[inner.0 as usize].kind, FieldExpr);
    assert_eq!(tree.nodes[inner.0 as usize].span, Span::new(0, 3));
    let Child::Node(name) = tree.nodes[inner.0 as usize].children[0] else {
        panic!("the inner field wraps the name");
    };
    assert_eq!(tree.nodes[name.0 as usize].kind, NameExpr);
    assert_eq!(tree.nodes[name.0 as usize].span, Span::new(0, 1));
}

#[test]
fn speculative_type_reads_restore_syntax_state_without_refunding_work() {
    for source in ["<Int>(0)", "<Int> + 0"] {
        let lexed = crate::syntax::lex(source).unwrap();
        let (result, _) = with_test_meter(CompilerLimits::default(), source, |meter, control| {
            let mut parser = cursor_fixture(source, &lexed, meter);
            for _ in 0..2 {
                let before = control.usage();
                assert_eq!(parser.type_application_ahead()?, source == "<Int>(0)");
                assert_eq!(parser.position, 0);
                assert!(parser.events.is_empty());
                assert!(parser.diagnostics.is_empty());
                assert_eq!(parser.depth, 0);
                assert_eq!(parser.depth_refusals, 0);
                assert!(!parser.reported_too_deep);
                assert!(parser.newlines_significant);
                assert!(control.usage().work > before.work);
                assert!(control.usage().storage > before.storage);
            }
            Ok(())
        });
        result.unwrap();
    }
}

#[test]
fn metered_fixits_preserve_the_answer_and_diagnostic_refusal_is_typed() {
    let source = "fn main() { \"{hello world}\" }\n";
    let lexed = crate::syntax::lex(source).unwrap();
    let (result, usage) = with_test_meter(CompilerLimits::default(), source, |meter, _| {
        parse_with_meter(source, &lexed, meter)
    });
    let parsed = result.unwrap();
    assert_eq!(usage.diagnostics, 1);
    assert_eq!(parsed.diagnostics.len(), 1);
    let diagnostic = &parsed.diagnostics[0];
    assert_eq!(diagnostic.code, "unparsed-hole");
    assert_eq!(
        diagnostic.message,
        "this `{` opens an interpolation hole, and what follows is not an expression"
    );
    assert_eq!(diagnostic.fixits.len(), 1);
    let fixit = &diagnostic.fixits[0];
    assert_eq!(fixit.message, "write `{{` and `}}` for literal braces");
    assert_eq!(fixit.applicability, Applicability::MaybeIncorrect);
    let open = u32::try_from(source.find("\"{").unwrap() + 1).unwrap();
    let close = u32::try_from(source.find("world}").unwrap() + 5).unwrap();
    assert_eq!(fixit.edits.len(), 2);
    assert_eq!(fixit.edits[0].span, Span::new(open, open + 1));
    assert_eq!(fixit.edits[0].replacement, "{{");
    assert_eq!(fixit.edits[1].span, Span::new(close, close + 1));
    assert_eq!(fixit.edits[1].replacement, "}}");

    let limited = CompilerLimits {
        diagnostics: 0,
        ..CompilerLimits::default()
    };
    let (result, _) = with_test_meter(limited, source, |meter, _| {
        parse_with_meter(source, &lexed, meter)
    });
    assert_eq!(result.unwrap_err(), budget(limited));
}

#[test]
fn accumulated_spans_match_the_old_scan_for_real_recovered_and_wrapped_trees() {
    for source in [
        "",
        "  // trivia\n",
        "fn f() { a.b.c + (1 * 2) }",
        "fn f() { f(1, @) }",
        "fn f() { let x = ; x }",
        "fn f() { \"value {x.a}\" }",
        "fn f( {",
        "fn f() {}\n // tail",
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            parse_with_meter(source, &lexed, meter)
        });
        let parsed = result.unwrap();
        for node in &parsed.tree.nodes {
            assert_eq!(
                node.span,
                old_span(&lexed, &parsed.tree.nodes, &node.children),
                "{source:?}: {:?}",
                node.kind
            );
        }
    }
}

#[test]
fn accumulator_refusal_and_cancellation_leave_the_child_unattached() {
    for cancelled in [false, true] {
        let (result, _) = with_test_meter(limits(1, 96), "", |meter, control| {
            let mut frame = TreeFrame {
                kind: Module,
                children: Vec::new(),
                child_capacity: 0,
                extent: Span::new(u32::MAX, 0),
                first_start: None,
            };
            if cancelled {
                assert!(control.cancel_handle().cancel());
            }
            let result = frame.push(Child::Token(0), Span::new(7, 9), true, meter);
            assert!(frame.children.is_empty());
            assert_eq!(frame.extent, Span::new(u32::MAX, 0));
            assert_eq!(frame.first_start, None);
            result
        });
        assert_eq!(
            result.unwrap_err(),
            if cancelled {
                CompilerError::Cancelled
            } else {
                budget(limits(1, 96))
            }
        );
    }
}

#[test]
fn scalar_extent_preserves_empty_tokens_nodes_and_max_sentinel() {
    use crate::syntax::token::Token;
    let mut lexed = crate::syntax::lex("").unwrap().as_ref().clone();
    lexed.tokens = vec![
        Token {
            kind: T::Whitespace,
            span: Span::new(3, 8),
        },
        Token {
            kind: T::Ident,
            span: Span::new(10, 10),
        },
        Token {
            kind: T::Eof,
            span: Span::new(20, 20),
        },
        Token {
            kind: T::Ident,
            span: Span::new(u32::MAX, u32::MAX),
        },
    ];
    let nodes = vec![Node {
        kind: ErrorTree,
        span: Span::new(7, 7),
        children: Vec::new(),
    }];
    let cases = [
        vec![],
        vec![Child::Token(0), Child::Token(2)],
        vec![Child::Node(NodeId(0)), Child::Token(2)],
        vec![Child::Token(0), Child::Token(1)],
        vec![Child::Token(0), Child::Token(3)],
    ];
    for children in cases {
        let (result, _) = with_test_meter(CompilerLimits::V1, "", |meter, _| {
            let mut frame = TreeFrame {
                kind: Module,
                children: Vec::new(),
                child_capacity: 0,
                extent: Span::new(u32::MAX, 0),
                first_start: None,
            };
            for child in &children {
                let (span, significant) = match child {
                    Child::Token(index) => {
                        let token = lexed.tokens[*index as usize];
                        (token.span, !is_trivia(token.kind) && token.kind != T::Eof)
                    }
                    Child::Node(id) => {
                        let span = nodes[id.0 as usize].span;
                        (span, !span.is_empty())
                    }
                };
                frame.push(*child, span, significant, meter)?;
            }
            let actual = if frame.extent.start == u32::MAX {
                let at = frame.first_start.unwrap_or(0);
                Span::new(at, at)
            } else {
                frame.extent
            };
            assert_eq!(actual, old_span(&lexed, &nodes, &children));
            Ok(())
        });
        result.unwrap();
    }
}

#[test]
fn contextual_refusals_reconstruct_under_exact_parser_budgets() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/syntax-errors/faucet/continuations_and_raw-01.wzi"
    );
    assert_refusal_budgets(
        source,
        &[
            "no-word-operators",
            "no-word-operators",
            "no-pointers",
            "no-pointers",
            "no-pointers",
            "no-pointers",
            "expected-expression",
            "no-pointers",
            "expected-expression",
        ],
    );
}

#[test]
fn refused_bit_assignment_keeps_two_tokens_and_exact_parser_budgets() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/syntax-errors/faucet/bit_assignment-01.wzi"
    );
    let lexed = crate::syntax::lex(source).unwrap();
    assert_eq!(
        lexed
            .tokens
            .windows(2)
            .filter(|pair| {
                matches!(pair[0].kind, T::Amp | T::Pipe)
                    && pair[1].kind == T::Eq
                    && pair[0].span.end == pair[1].span.start
            })
            .count(),
        9
    );
    assert_refusal_budgets(
        source,
        &[
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "no-bit-assignment",
            "expected-expression",
            "no-bit-assignment",
            "expected-expression",
            "expected-expression",
            "expected",
            "expected-expression",
            "expected",
            "no-bit-assignment",
        ],
    );
}

#[test]
fn rejected_holes_and_missing_match_arrows_have_exact_parser_budgets() {
    for source in [
        "fn f() {\nassert \"{\" == \"{\"\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{if true { \"broken\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{match n { _ => \"broken\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{[: \"broken\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"\"\"\n{(\"broken\nremaining\n\"\"\"\nlet next = 1\n}\n",
    ] {
        assert_refusal_budgets(source, &["unparsed-hole"]);
    }
    let source = "fn f() {\nmatch c {\n\"{\" => \"}\"\n_ => \"\"\n}\n}\n";
    assert_refusal_budgets(source, &["pattern-string-hole", "expected"]);
    let parsed = crate::syntax::parse(source).unwrap();
    let arms: Vec<_> = parsed
        .tree
        .nodes
        .iter()
        .filter(|node| node.kind == MatchArm)
        .collect();
    assert_eq!(arms.len(), 2);
    assert_eq!(arms[1].span.start as usize, source.find("_ =>").unwrap());
    assert!(parsed.unparsed_holes.is_empty());
}

#[test]
fn rejected_function_worklists_have_exact_budgets_and_cancel_without_a_tree() {
    assert_refusal_budgets(
        "fn main() {\nfn helper<T: Copy>(x: read T, y: Int = {\nfn nested() {}\n1\n}) -> T uses io { x }\nlet after = 2\n}\n",
        &["local-named-function", "local-named-function"],
    );
    std::thread::spawn(|| {
        let mut source = "fn main() {\n".to_owned();
        for _ in 0..60 {
            source.push_str("fn helper(x: Int = {\n");
        }
        source.push_str("0\n");
        for _ in 0..60 {
            source.push_str("}) { x }\n0\n");
        }
        source.push_str("}\n");
        let parsed = crate::syntax::parse(&source).unwrap();
        assert_eq!(parsed.diagnostics.len(), 60);
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code == "local-named-function")
        );
    })
    .join()
    .expect("rejected function defaults stay on the parser worklist");
}

#[test]
fn recovery_scans_leave_rejected_delimiters_for_their_owners() {
    let source = "\"{([\"broken\nlet next = 1\n";
    let lexed = crate::syntax::lex(source).unwrap();
    for balanced in [false, true] {
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            let mut parser = cursor_fixture(source, &lexed, meter);
            parser.position = 2;
            assert_eq!(parser.nth(0)?, T::LParen);
            if balanced {
                parser.skip_balanced(false)?;
            } else {
                parser.sync_statement()?;
            }
            assert_eq!(parser.nth(0)?, T::StringRejected);
            let before = parser.position;
            parser.sync_statement()?;
            parser.skip_balanced(false)?;
            assert_eq!(parser.position, before);
            Ok(())
        });
        result.unwrap();
    }
}
