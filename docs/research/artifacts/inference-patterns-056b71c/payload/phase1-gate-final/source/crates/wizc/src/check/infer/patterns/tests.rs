use super::*;

fn module() -> ast::Module {
    let mut ast = ast::Module::default();
    ast.exprs.push(ast::Expr {
        kind: ExprKind::Int(0),
        span: Span::new(0, 100),
    });
    ast
}

fn pattern(ast: &mut ast::Module, kind: ast::PatKind) -> PatId {
    let id = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind,
        span: Span::new(id.0 * 2 + 1, id.0 * 2 + 2),
    });
    id
}

fn name(ast: &mut ast::Module, text: &str) -> PatId {
    let span = Span::new(ast.pats.len() as u32 * 2 + 1, ast.pats.len() as u32 * 2 + 2);
    pattern(
        ast,
        ast::PatKind::Path {
            segments: vec![ast::Name {
                text: text.to_owned(),
                span,
            }],
            args: None,
        },
    )
}

fn with_pair(ast: ast::Module, test: impl FnOnce(&mut Checker<'_>, &mut Checker<'_>)) {
    let mut world = World::new();
    let module = world.register_module("main", &ast, &mut Vec::new());
    let mut left_tables = ModuleTables::default();
    let mut right_tables = ModuleTables::default();
    let mut left = Checker::new(&world, module, &ast, &[], &mut left_tables, vec![], vec![]);
    let mut right = Checker::new(&world, module, &ast, &[], &mut right_tables, vec![], vec![]);
    left.push_body(ExprId(0), Ty::Int, false);
    right.push_body(ExprId(0), Ty::Int, false);
    test(&mut left, &mut right);
    left.assert_settled();
    right.assert_settled();
}

#[test]
fn destructuring_preserves_reserved_parameter_slots_and_binding_order() {
    let mut ast = module();
    let left = name(&mut ast, "left");
    let ignored = pattern(&mut ast, ast::PatKind::Wildcard(vec![]));
    let right = name(&mut ast, "right");
    let tuple = pattern(&mut ast, ast::PatKind::Tuple(vec![left, ignored, right]));
    let direct = name(&mut ast, "direct");
    with_pair(ast, |checker, _| {
        let ty = Ty::Tuple(vec![Ty::Int, Ty::Bool, Ty::Str]);
        let tuple_slot = checker.reserve_param(false, ty.clone());
        let direct_slot = checker.reserve_param(true, Ty::Bool);
        checker.bind_binder_pattern(tuple, &ty, false, true, Some(tuple_slot));
        checker.bind_binder_pattern(direct, &Ty::Bool, true, true, Some(direct_slot));
        assert_eq!(checker.body().locals.len(), 5);
        for (pat, slot) in [(left, 2), (ignored, 3), (right, 4), (direct, 1)] {
            assert_eq!(checker.tables.pat_res[&pat], PatRes::Binding(slot));
        }
        assert_eq!(
            checker
                .tables
                .bindings
                .iter()
                .map(|binding| (binding.name.as_str(), binding.assignable, binding.is_param))
                .collect::<Vec<_>>(),
            [
                ("left", false, true),
                ("right", false, true),
                ("direct", true, true)
            ]
        );
        assert!(checker.body().locals.iter().all(|local| local.used));
        assert!(checker.tables.diagnostics.is_empty());
    });
}

#[test]
fn binder_mode_is_local_to_each_pattern_operation() {
    let mut ast = module();
    let mutable = name(&mut ast, "mutable");
    let ordinary = name(&mut ast, "ordinary");
    let literal = pattern(&mut ast, ast::PatKind::LitInt(0));
    with_pair(ast, |checker, _| {
        checker.bind_binder_pattern(mutable, &Ty::Int, true, false, None);
        checker.bind_pattern(ordinary, &Ty::Int, None);
        checker.bind_pattern(literal, &Ty::Int, None);
        assert!(checker.tables.bindings[0].assignable);
        assert!(!checker.tables.bindings[1].assignable);
        assert!(checker.tables.diagnostics.is_empty());
        checker.bind_binder_pattern(literal, &Ty::Int, false, false, None);
        checker.bind_pattern(literal, &Ty::Int, None);
        assert_eq!(checker.tables.diagnostics.len(), 1);
        assert_eq!(checker.tables.diagnostics[0].code, "refutable-binder");
    });
}

#[test]
fn alternatives_share_new_slots_and_preserve_outer_bindings() {
    let mut ast = module();
    let first = name(&mut ast, "value");
    let second = name(&mut ast, "value");
    let either = pattern(&mut ast, ast::PatKind::Or(vec![first, second]));
    with_pair(ast, |checker, _| {
        checker.declare("outer", false, false, Ty::Bool, Span::new(0, 1));
        checker.bind_pattern(either, &Ty::Int, None);
        assert_eq!(checker.body().locals.len(), 2);
        assert_eq!(checker.tables.pat_res[&first], PatRes::Binding(1));
        assert_eq!(checker.tables.pat_res[&second], PatRes::Binding(1));
        assert_eq!(
            checker.body().scopes[0],
            [("outer".to_owned(), 0), ("value".to_owned(), 1)]
        );
        assert!(checker.tables.diagnostics.is_empty());
    });
}

#[test]
fn partial_pattern_work_rolls_back_on_exit_and_unwind() {
    let mut ast = module();
    let first = name(&mut ast, "first");
    let ignored = pattern(&mut ast, ast::PatKind::Wildcard(vec![]));
    let literal = pattern(&mut ast, ast::PatKind::LitInt(0));
    let last = name(&mut ast, "last");
    let tuple = pattern(
        &mut ast,
        ast::PatKind::Tuple(vec![first, ignored, literal, last]),
    );
    with_pair(ast, |checker, untouched| {
        for unwind in [false, true] {
            for after in 1..=5 {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut transaction = InferenceTxn::new(checker, true);
                    let mut owner = Patterns::new(
                        &mut transaction,
                        Mode::Binder {
                            mutable: true,
                            is_param: false,
                        },
                    );
                    owner.pattern(
                        tuple,
                        Ty::Tuple(vec![Ty::Int, Ty::Bool, Ty::Bool, Ty::Str]),
                        None,
                    );
                    for _ in 0..after {
                        assert!(owner.step());
                    }
                    if unwind {
                        panic!("interrupted pattern operation");
                    }
                }));
                assert_eq!(result.is_err(), unwind);
                checker.assert_same(untouched);
            }
        }
        {
            let mut outer = InferenceTxn::new(checker, true);
            {
                let mut inner = InferenceTxn::new(&mut outer, true);
                Patterns::new(&mut inner, Mode::Match).bind(
                    tuple,
                    &Ty::Tuple(vec![Ty::Int, Ty::Bool, Ty::Int, Ty::Str]),
                    None,
                );
                inner.commit();
            }
            assert_eq!(outer.body().locals.len(), 3);
        }
        checker.assert_same(untouched);
    });
}
