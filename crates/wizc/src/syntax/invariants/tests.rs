use super::*;

use crate::compiler_control::{CompilerLimits, CompilerUsage};
use crate::db::phase::with_test_meter;

const VALID: &str = include_str!("../../../../../examples/v0.2/resources.wzi");
const RECOVERED: &str = include_str!(
    "../../../tests/fixtures/embedded/syntax-errors/type-syntax/opaque_is_a_keyword_not_a_name-01.wzi"
);

#[test]
fn rejected_named_functions_keep_lossless_headers_defaults_and_nested_bodies() {
    use crate::syntax::kind::NodeKind;
    let source = "fn main() {\nfn helper<T: Copy>(x: read T, y: inout Int, z: Int = {\nfn nested(v: Int) -> Int { v }\n0\n}) -> T uses io { x }\nlet after = 1\n}\nfn next() {}\n";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    assert_eq!(
        parsed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        ["local-named-function", "local-named-function"]
    );
    assert_eq!(
        parsed
            .tree
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::RejectedFunction)
            .count(),
        2
    );
    assert_eq!(
        parsed
            .tree
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::FnItem)
            .count(),
        2
    );
    assert!(
        !parsed
            .tree
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::ClosureExpr)
    );
    let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
        tree(source, &lexed, &parsed.tree, meter)
    });
    assert!(result.unwrap());
}

#[test]
fn rejected_delimiters_keep_lossless_tokens_and_surrounding_owners() {
    use crate::syntax::{kind::NodeKind, token::TokenKind};
    for source in [
        "fn f() {\nassert \"{\" == \"{\"\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{if true { \"broken\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{match n { _ => \"broken\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{[: \"broken\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"\"\"\n{(\"broken\nremaining\n\"\"\"\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{n:.2\"\nlet next = 1\n}\n",
        "fn f() {\nlet s = \"{(\"broken",
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            Ok(super::lexed(source, &lexed, meter)? && tree(source, &lexed, &parsed.tree, meter)?)
        });
        assert!(result.unwrap());
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
        assert!(
            lexed
                .tokens
                .iter()
                .any(|token| token.kind == TokenKind::HoleRejected)
        );
        for token in &lexed.tokens {
            if matches!(
                token.kind,
                TokenKind::StringRejected | TokenKind::HoleRejected
            ) {
                assert!(token.span.is_empty());
            }
        }
        assert!(
            parsed
                .tree
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::RejectedStringExpr),
            "{source}"
        );
        if let Some(next) = source.find("let next") {
            let body = parsed
                .tree
                .nodes
                .iter()
                .find(|node| {
                    node.kind == NodeKind::Block
                        && node.span.start as usize == source.find('{').unwrap()
                })
                .unwrap();
            assert!(
                body.children.iter().any(|child| match child {
                    Child::Node(id) => {
                        let node = parsed.tree.node(*id);
                        node.kind == NodeKind::LetStmt && node.span.start == next as u32
                    }
                    Child::Token(_) => false,
                }),
                "{source}"
            );
        }
        if let Some(closer) = source.rfind("\"\"\"") {
            assert!(lexed.tokens.iter().any(|token| {
                token.kind == TokenKind::StringClose && token.span.start == closer as u32
            }));
        }
    }
}

#[test]
fn live_multiline_holes_and_nested_strings_keep_real_delimiters() {
    use crate::syntax::{kind::NodeKind, token::TokenKind};
    for source in [
        "fn f() {\nlet s = \"{if true {\n1\n} else {\n2\n}}\"\ns\n}\n",
        "fn f() {\nlet s = \"{match n {\n_ => \"ok\"\n}}\"\ns\n}\n",
        "fn f() {\nlet s = \"{\n\"\"\"\ntext\n\"\"\"\n}\"\ns\n}\n",
        "fn f() {\nlet s = \"{([1, 2])[0]}\"\ns\n}\n",
        "fn f() {\nlet s = \"{{}} {\"a\\\"b\"}\"\nlet raw_text = raw\"{\"\ns\n}\n",
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        assert!(
            lexed.diagnostics.is_empty(),
            "{source}: {:?}",
            lexed.diagnostics
        );
        assert!(
            parsed.diagnostics.is_empty(),
            "{source}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
        assert!(!lexed.tokens.iter().any(|token| {
            matches!(
                token.kind,
                TokenKind::HoleRejected | TokenKind::StringRejected
            )
        }));
        assert!(!parsed.tree.nodes.iter().any(|node| {
            matches!(
                node.kind,
                NodeKind::RejectedStringExpr | NodeKind::RejectedStringHole
            )
        }));
    }
}

#[test]
fn rejected_markers_stranded_after_trivia_do_not_widen_the_module() {
    for (source, end) in [
        ("\"{\"a\"\"\"\n ", 8),
        ("requires{\"\"\"{ ", 13),
        ("unsafe\"\"{\"{\"\" ", 13),
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
        let root = parsed.tree.root;
        assert_eq!(parsed.tree.node(root).span, Span::new(0, end));
        let mut widened = parsed.tree.clone();
        widened.nodes[root.0 as usize].span.end = source.len() as u32;
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            Ok(tree(source, &lexed, &parsed.tree, meter)?
                && !tree(source, &lexed, &widened, meter)?)
        });
        assert!(result.unwrap(), "{source:?}");
    }
}

#[test]
fn source_and_recovered_trees_retain_exact_tokens_and_significant_spans() {
    for source in ["", "  \n", "\"界 {1 + @}\"", VALID, RECOVERED] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            Ok(super::lexed(source, &lexed, meter)? && tree(source, &lexed, &parsed.tree, meter)?)
        });
        assert!(result.unwrap());
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    }
}

#[test]
fn wrong_ranges_indices_cycles_and_duplicate_tokens_are_refused() {
    let source = "1 + 2";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    for corrupt in 0..6 {
        let mut lexed = (*lexed).clone();
        let mut syntax = parsed.tree.clone();
        match corrupt {
            0 => lexed.tokens[0].span.end = source.len() as u32 + 1,
            1 => syntax.root = NodeId(u32::MAX),
            2 => syntax.nodes[syntax.root.0 as usize]
                .children
                .push(Child::Node(syntax.root)),
            3 => syntax.nodes[syntax.root.0 as usize]
                .children
                .push(Child::Token(0)),
            4 => syntax.nodes[syntax.root.0 as usize]
                .children
                .push(Child::Node(NodeId(u32::MAX))),
            _ => syntax.nodes[syntax.root.0 as usize].span = Span::new(0, 0),
        }
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            tree(source, &lexed, &syntax, meter)
        });
        assert!(!result.unwrap(), "corruption {corrupt}");
    }
}

#[test]
fn invariant_inspection_has_exact_and_one_under_work_and_storage_boundaries() {
    let source = "1 + 2";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    let run = |limits| {
        with_test_meter(limits, source, |meter, _| {
            tree(source, &lexed, &parsed.tree, meter)
        })
    };
    let (baseline, usage) = run(CompilerLimits::V1);
    assert!(baseline.unwrap());
    assert!(usage.work > 0 && usage.storage > 0);
    for (work, storage, succeeds) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let (result, actual) = run(CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        });
        if succeeds {
            assert!(result.unwrap());
            assert_eq!(actual, usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    assert_eq!(
        run(CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        })
        .1,
        CompilerUsage::default()
    );
}

#[test]
fn cancellation_and_invariant_panic_do_not_publish_a_result() {
    let lexed = crate::syntax::lex("1").unwrap();
    let parsed = crate::syntax::parse("1").unwrap();
    let (result, _) = with_test_meter(CompilerLimits::V1, "1", |meter, control| {
        control.cancel_handle().cancel();
        tree("1", &lexed, &parsed.tree, meter)
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    let mut corrupted = parsed.tree.clone();
    corrupted.root = NodeId(u32::MAX);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_test_meter(CompilerLimits::V1, "1", |meter, _| {
            assert!(tree("1", &lexed, &corrupted, meter)?);
            Ok(())
        })
    }));
    assert!(panic.is_err());
    assert_eq!(crate::syntax::parse("1").unwrap().tree, parsed.tree);
}
