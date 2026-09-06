use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::span::Span;

fn control(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn expr(module: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(module.exprs.len() as u32);
    module.exprs.push(ast::Expr {
        kind,
        span: Span::new(0, 0),
    });
    id
}

fn walk(budget: &dyn Budget, module: &ast::Module, body: ExprId) -> Result<bool, CompilerError> {
    let mut walk = Walk {
        budget,
        module,
        name: "x",
        escapes: false,
    };
    walk.expr(body)?;
    Ok(walk.escapes)
}

#[test]
fn scalar_walk_exact_refusal_and_cancel_do_not_hide_a_typed_stop() {
    let mut module = ast::Module::default();
    let body = expr(&mut module, ExprKind::Int(0));
    let exact = control(8, 96);
    assert!(!walk(&exact, &module, body).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 8,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    for (work, storage) in [(7, 96), (8, 95)] {
        let stopped = control(work, storage);
        let error = walk(&stopped, &module, body).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(stopped.try_publish(), Err(error));
    }
    let stopped = control(8, 96);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(walk(&stopped, &module, body), Err(CompilerError::Cancelled));
    assert_eq!(stopped.usage(), CompilerUsage::default());
}

#[test]
fn direct_call_and_nested_boundaries_keep_their_distinct_results() {
    let mut module = ast::Module::default();
    let callee = expr(&mut module, ExprKind::Name("x".into()));
    let direct = expr(
        &mut module,
        ExprKind::Call {
            callee,
            type_args: Vec::new(),
            args: Vec::new(),
        },
    );
    let closure = expr(
        &mut module,
        ExprKind::Closure {
            params: Vec::new(),
            ret: None,
            body: direct,
        },
    );
    let spawn = expr(&mut module, ExprKind::Spawn(direct));
    for (body, expected, work, storage) in [
        (direct, false, 13, 96),
        (closure, true, 19, 160),
        (spawn, true, 18, 160),
        (callee, true, 11, 96),
    ] {
        let exact = control(work, storage);
        assert_eq!(walk(&exact, &module, body).unwrap(), expected);
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn early_shadowing_retires_pending_patterns_and_growth_retains_capacity() {
    let mut module = ast::Module::default();
    module.pats.push(ast::Pat {
        kind: PatKind::Path {
            segments: vec![ast::Name {
                text: "x".into(),
                span: Span::new(0, 0),
            }],
            args: None,
        },
        span: Span::new(0, 0),
    });
    module.pats.push(ast::Pat {
        kind: PatKind::Tuple(vec![PatId(0), PatId(0)]),
        span: Span::new(0, 0),
    });
    let exact = control(21, 224);
    let walker = Walk {
        budget: &exact,
        module: &module,
        name: "x",
        escapes: false,
    };
    assert!(walker.pat_binds(PatId(1)).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 21,
            storage: 224,
            ..CompilerUsage::default()
        }
    );
    let child = expr(&mut module, ExprKind::Int(0));
    let list = expr(&mut module, ExprKind::List(vec![child; 5]));
    let exact = control(43, 448);
    assert!(!walk(&exact, &module, list).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 43,
            storage: 448,
            ..CompilerUsage::default()
        }
    );
    let stopped = control(42, 448);
    assert!(matches!(
        walk(&stopped, &module, list),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn empty_and_nonplain_parameters_do_not_visit_an_unused_body() {
    let mut module = ast::Module::default();
    module.pats.push(ast::Pat {
        kind: PatKind::Tuple(Vec::new()),
        span: Span::new(0, 0),
    });
    let mut def = ast::FnDef {
        site: ast::ItemId::Item(0),
        docs: String::new(),
        name: ast::Name {
            text: "f".into(),
            span: Span::new(0, 0),
        },
        generics: Vec::new(),
        params: Vec::new(),
        ret: None,
        uses: None,
        sig_end: 0,
        body: ExprId(0),
        is_pub: false,
        span: Span::new(0, 0),
    };
    let empty = control(1, 0);
    assert!(
        nonescaping_params_in(&empty, &module, &def)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        empty.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
    def.params.push(ast::Param {
        pattern: PatId(0),
        inout: false,
        ty: ast::TypeId(0),
        default: None,
    });
    let exact = control(4, 96);
    assert_eq!(
        nonescaping_params_in(&exact, &module, &def).unwrap(),
        [false]
    );
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 4,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    let stopped = control(3, 96);
    assert!(matches!(
        nonescaping_params_in(&stopped, &module, &def),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}
