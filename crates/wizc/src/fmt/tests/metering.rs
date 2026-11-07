use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::fmt::*;
use crate::span::Span;
use crate::syntax::token::Token;
use crate::syntax::tree::Node;

#[test]
fn collecting_a_leaf_child_has_an_independent_slot_bill() {
    let lexed = Lexed {
        tokens: vec![Token {
            kind: T::Ident,
            span: Span::new(0, 1),
        }],
        diagnostics: Vec::new(),
        holes: Vec::new(),
        hole_parents: Vec::new(),
    };
    let tree = SyntaxTree {
        nodes: vec![Node {
            kind: N::NameExpr,
            span: Span::new(0, 1),
            children: vec![Child::Token(0)],
        }],
        root: NodeId(0),
    };
    for (work, storage) in [(2, 32), (3, 33), (1, 32), (2, 31)] {
        let control = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let builder = Builder {
            budget: &control,
            source: "x",
            lexed: &lexed,
            tree: &tree,
            arena: Arena::new(&control),
            cursor: 0,
            emitted_any: false,
            in_hole: false,
            pending: Buffer::new(),
            completed: Buffer::new(),
        };
        let result = builder.significant_children(tree.root);
        if work >= 2 && storage >= 32 {
            let children = result.unwrap();
            assert!(matches!(&*children, [SignificantChild::Token(0)]));
            assert_eq!(
                control.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 32,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}
