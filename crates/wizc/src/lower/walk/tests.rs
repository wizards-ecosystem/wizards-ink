use super::*;

use crate::compiler_control::CompilerLimits;
use crate::db::phase::with_test_meter;
use crate::syntax::tree::{Child, Node, SyntaxTree};

fn role(role: Role) -> &'static str {
    match role {
        Role::Expr => "expr",
        Role::Pat => "pat",
        Role::Type => "type",
        Role::Block => "block",
        Role::Args => "args",
        Role::ClosureParams => "params",
        Role::StringParts => "parts",
        Role::MatchArm => "arm",
        _ => panic!("unexpected dependency role"),
    }
}

fn tree(kind: N, extra: bool) -> SyntaxTree {
    let kinds = [
        N::LiteralExpr,
        N::NameExpr,
        N::LiteralExpr,
        N::NameExpr,
        N::PathPat,
        N::PathType,
        N::ParamList,
        N::ArgList,
        N::Block,
        N::MapEntry,
        N::MatchArm,
        N::TypeArgList,
        N::MatchGuard,
        kind,
    ];
    let mut nodes: Vec<_> = kinds
        .into_iter()
        .enumerate()
        .map(|(index, kind)| Node {
            kind,
            span: Span::new(10 + index as u32, 11 + index as u32),
            children: Vec::new(),
        })
        .collect();
    nodes[9].children = vec![Child::Node(NodeId(1)), Child::Node(NodeId(0))];
    nodes[10].children = vec![
        Child::Node(NodeId(4)),
        Child::Node(NodeId(12)),
        Child::Token(4),
        Child::Node(NodeId(1)),
    ];
    nodes[11].children = vec![Child::Node(NodeId(5))];
    nodes[12].children = vec![Child::Node(NodeId(2))];
    let mut children = vec![
        Child::Node(NodeId(4)),
        Child::Token(0),
        Child::Token(2),
        Child::Node(NodeId(0)),
        Child::Node(NodeId(1)),
    ];
    if extra {
        children.extend([Child::Node(NodeId(2)), Child::Node(NodeId(3))]);
        nodes[9].children.push(Child::Node(NodeId(3)));
    }
    children.extend((5..12).map(|id| Child::Node(NodeId(id))));
    nodes[13].children = children;
    SyntaxTree {
        nodes,
        root: NodeId(13),
    }
}

#[test]
fn dependency_selection_keeps_order_and_recovered_extra_children() {
    let source = "= in =>";
    let lexed = crate::syntax::lex(source).unwrap();
    for extra in [false, true] {
        let mut all = vec![("expr", 0), ("expr", 1)];
        if extra {
            all.extend([("expr", 2), ("expr", 3)]);
        }
        all.push(("expr", 8));
        let cases = [
            (N::LiteralExpr, false, vec![]),
            (N::NameExpr, false, vec![]),
            (N::HoleExpr, false, vec![]),
            (N::ErrorTree, false, vec![]),
            (N::BreakStmt, false, vec![]),
            (N::ContinueStmt, false, vec![]),
            (N::StringExpr, false, vec![("parts", 13)]),
            (N::MapExpr, false, vec![("expr", 1), ("expr", 0)]),
            (
                N::ClosureExpr,
                false,
                vec![("params", 6), ("type", 5), ("expr", 8)],
            ),
            (N::Block, false, vec![("block", 13)]),
            (N::ParenExpr, false, vec![("expr", 0)]),
            (N::UnaryExpr, false, vec![("expr", 0)]),
            (N::FieldExpr, false, vec![("expr", 0)]),
            (N::TryExpr, false, vec![("expr", 0)]),
            (N::SpawnExpr, false, vec![("expr", 0)]),
            (N::ScopeExpr, false, vec![("expr", 0)]),
            (N::TupleExpr, false, all.clone()),
            (N::ListExpr, false, all),
            (N::BinaryExpr, false, vec![("expr", 0), ("expr", 1)]),
            (N::IndexExpr, false, vec![("expr", 0), ("expr", 1)]),
            (N::RangeExpr, false, vec![("expr", 0), ("expr", 1)]),
            (
                N::CallExpr,
                false,
                vec![("type", 5), ("args", 7), ("expr", 0)],
            ),
            (
                N::IfExpr,
                false,
                vec![
                    ("expr", 0),
                    ("expr", 1),
                    ("expr", if extra { 2 } else { 8 }),
                ],
            ),
            (N::MatchExpr, false, vec![("expr", 0), ("arm", 10)]),
            (N::ReturnStmt, false, vec![("expr", 0)]),
            (N::LetStmt, true, vec![("pat", 4), ("type", 5), ("expr", 0)]),
            (N::AssignStmt, true, vec![("expr", 0), ("expr", 1)]),
            (N::ExprStmt, true, vec![("expr", 0)]),
            (N::ForStmt, true, vec![("expr", 8), ("pat", 4), ("expr", 0)]),
            (N::WhileStmt, true, vec![("expr", 8), ("expr", 0)]),
            (N::LoopStmt, true, vec![("expr", 8)]),
            (N::BreakStmt, true, vec![("expr", 13)]),
            (N::ContinueStmt, true, vec![("expr", 13)]),
            (N::ReturnStmt, true, vec![("expr", 13)]),
            (N::AssertStmt, true, vec![("expr", 0), ("expr", 1)]),
        ];
        for (kind, statement, expected) in cases {
            let tree = tree(kind, extra);
            let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
                let lowerer = Lowerer::new(source, &lexed, &tree, meter)?;
                if statement {
                    lowerer.statement_dependencies(tree.root)
                } else {
                    lowerer.expr_dependencies(tree.root)
                }
            });
            let actual: Vec<_> = result
                .unwrap()
                .into_iter()
                .map(|input| (role(input.role), input.node.unwrap().0, input.span))
                .collect();
            let span = if kind == N::MapExpr {
                tree.nodes[9].span
            } else {
                tree.node(tree.root).span
            };
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(role, id)| (role, id, span))
                .collect();
            assert_eq!(actual, expected, "{kind:?}, extra={extra}");
        }
    }
}

#[test]
fn missing_and_method_receivers_keep_their_dependency_positions() {
    let source = "= in =>";
    let lexed = crate::syntax::lex(source).unwrap();
    for (kind, expected) in [
        (N::UnaryExpr, vec!["expr"]),
        (N::BinaryExpr, vec!["expr", "expr"]),
        (N::CallExpr, vec!["args", "expr"]),
    ] {
        let mut tree = tree(kind, false);
        tree.nodes[13].children.clear();
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            Lowerer::new(source, &lexed, &tree, meter)?.expr_dependencies(tree.root)
        });
        let actual: Vec<_> = result
            .unwrap()
            .into_iter()
            .map(|input| (role(input.role), input.node, input.span))
            .collect();
        assert_eq!(
            actual,
            expected
                .into_iter()
                .map(|role| (role, None, tree.node(tree.root).span))
                .collect::<Vec<_>>()
        );
    }
    let mut tree = tree(N::CallExpr, true);
    tree.nodes[0].kind = N::FieldExpr;
    tree.nodes[0].children = vec![Child::Node(NodeId(1))];
    let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
        Lowerer::new(source, &lexed, &tree, meter)?.expr_dependencies(tree.root)
    });
    let actual: Vec<_> = result
        .unwrap()
        .into_iter()
        .map(|input| (role(input.role), input.node))
        .collect();
    assert_eq!(
        actual,
        [
            ("type", Some(NodeId(5))),
            ("args", Some(NodeId(7))),
            ("expr", Some(NodeId(1)))
        ]
    );
}

#[test]
fn dependency_selection_refusal_and_cancellation_keep_completed_prefix() {
    let source = "= in =>";
    let lexed = crate::syntax::lex(source).unwrap();
    for (kind, statement) in [(N::LetStmt, true), (N::CallExpr, false)] {
        let tree = tree(kind, true);
        let run = |limits: CompilerLimits, cancel: bool| {
            with_test_meter(limits, source, |meter, control| {
                let mut lowerer = Lowerer::new(source, &lexed, &tree, meter)?;
                push(
                    meter,
                    &mut lowerer.completed,
                    &mut lowerer.capacity.completed,
                    Built::Expr(ExprId(91)),
                )?;
                let pointer = lowerer.completed.as_ptr();
                if cancel {
                    assert!(control.cancel_handle().cancel());
                }
                let result = if statement {
                    lowerer.statement_dependencies(tree.root)
                } else {
                    lowerer.expr_dependencies(tree.root)
                };
                assert_eq!(lowerer.completed.len(), 1);
                assert!(matches!(lowerer.completed[0], Built::Expr(ExprId(91))));
                assert_eq!(lowerer.completed.as_ptr(), pointer);
                assert!(lowerer.diagnostics.is_empty());
                result
            })
        };
        let (result, usage) = run(CompilerLimits::V1, false);
        result.unwrap();
        for work in 0..usage.work {
            let limits = CompilerLimits {
                work,
                ..CompilerLimits::V1
            };
            assert!(matches!(
                run(limits, false).0,
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
        for storage in 0..usage.storage {
            let limits = CompilerLimits {
                storage,
                ..CompilerLimits::V1
            };
            assert!(matches!(
                run(limits, false).0,
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
        assert_eq!(
            run(CompilerLimits::V1, true).0.err(),
            Some(CompilerError::Cancelled)
        );
    }
}
