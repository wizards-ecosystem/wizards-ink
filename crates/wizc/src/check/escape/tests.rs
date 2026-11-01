mod metering;

use super::*;

use crate::compiler_control::CompilerControl;
use crate::compiler_control::CompilerProfile;
use crate::span::Span;

fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(module.exprs.len() as u32);
    module.exprs.push(ast::Expr {
        kind,
        span: Span::new(0, 0),
    });
    id
}

#[test]
fn deep_direct_calls_escape_only_across_a_closure_or_task_boundary() {
    std::thread::spawn(|| {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut module = ast::Module::default();
        let callee = append(&mut module, ExprKind::Name("callback".into()));
        let mut body = append(
            &mut module,
            ExprKind::Call {
                callee,
                type_args: Vec::new(),
                args: Vec::new(),
            },
        );
        for _ in 0..20_000 {
            body = append(
                &mut module,
                ExprKind::Block(Block {
                    statements: Vec::new(),
                    tail: Some(body),
                }),
            );
        }
        let closure = append(
            &mut module,
            ExprKind::Closure {
                params: Vec::new(),
                return_type: None,
                body,
            },
        );
        let spawn = append(&mut module, ExprKind::Spawn(body));
        for (expr, expected) in [(body, false), (closure, true), (spawn, true)] {
            let mut walk = Walk {
                budget: &budget,
                module: &module,
                name: "callback",
                escapes: false,
            };
            walk.expr(expr).unwrap();
            assert_eq!(walk.escapes, expected);
        }
    })
    .join()
    .expect("escape traversal fits the ordinary thread stack");
}

#[test]
fn deep_shadowing_patterns_still_make_a_parameter_escape() {
    std::thread::spawn(|| {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut module = ast::Module::default();
        module.pats.push(ast::Pat {
            kind: PatKind::Path {
                segments: vec![ast::Name {
                    text: "callback".into(),
                    span: Span::new(0, 0),
                }],
                args: None,
            },
            span: Span::new(0, 0),
        });
        let mut pat = PatId(0);
        for _ in 0..20_000 {
            let next = PatId(module.pats.len() as u32);
            module.pats.push(ast::Pat {
                kind: PatKind::Tuple(vec![pat]),
                span: Span::new(0, 0),
            });
            pat = next;
        }
        let walk = Walk {
            budget: &budget,
            module: &module,
            name: "callback",
            escapes: false,
        };
        assert!(walk.pat_binds(pat).unwrap());
        assert!(
            !Walk {
                name: "other",
                ..walk
            }
            .pat_binds(pat)
            .unwrap()
        );
    })
    .join()
    .expect("escape pattern traversal fits the ordinary thread stack");
}
