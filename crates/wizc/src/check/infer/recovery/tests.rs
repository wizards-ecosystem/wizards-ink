use super::*;

use crate::check::infer::tests::append_expr;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile};

fn name(text: &str, span: Span) -> ast::Name {
    ast::Name {
        text: text.to_owned(),
        span,
    }
}

fn pattern(ast: &mut ast::Module, text: &str, span: Span) -> PatId {
    let id = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind: ast::PatKind::Path {
            segments: vec![name(text, span)],
            args: None,
        },
        span,
    });
    id
}

fn argument(value: ExprId) -> ast::Arg {
    ast::Arg {
        label: None,
        value,
        by_ref: false,
        base: false,
    }
}

fn method(ast: &mut ast::Module, base: ExprId, args: Vec<ExprId>) -> ExprId {
    append_expr(
        ast,
        ExprKind::MethodCall {
            base,
            name: name("call", Span::new(10, 14)),
            type_args: Vec::new(),
            args: args.into_iter().map(argument).collect(),
            optional: false,
            access_span: None,
            open_paren_span: None,
        },
    )
}

#[test]
fn finite_recovery_marks_keep_holes_separate_from_missing_nodes() {
    let control = CompilerControl::new(CompilerProfile::default());
    let mut ast = ast::Module::default();
    let hole = append_expr(&mut ast, ExprKind::Hole);
    let value = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let missing = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    let root = append_expr(&mut ast, ExprKind::Tuple(vec![hole, value, missing]));
    let mut holes = Vec::new();
    let mut capacity = 0;
    let mut saw_missing = false;
    collect_recovery_marks(
        &control,
        &ast,
        root,
        &mut holes,
        &mut capacity,
        &mut saw_missing,
    )
    .unwrap();
    assert_eq!(holes, [hole]);
    assert!(saw_missing);
}

#[test]
fn stopped_recovery_does_not_enter_the_expression_or_change_bindings() {
    let control = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let mut ast = ast::Module::default();
    let read = append_expr(&mut ast, ExprKind::Name("value".into()));
    let declaration = Span::new(20, 25);
    let mut bindings = Bindings::default();
    bindings.push_scope(&control).unwrap();
    bindings
        .bind(&control, "value".into(), vec![declaration])
        .unwrap();
    assert_eq!(
        bindings.resolve(&control, "value").unwrap(),
        Some([declaration].as_slice())
    );
    let mut recovery = Recovery::new(&control, &world, ModuleId(0), &ast, None);
    let mut uses = HashSet::new();
    let mut capacity = 0;
    let usage = control.usage();
    assert!(control.cancel_handle().cancel());
    assert_eq!(
        recovery.input_expr(read, &mut bindings, &mut uses, &mut capacity),
        Err(CompilerError::Cancelled),
    );
    assert_eq!(control.usage(), usage);
    assert_eq!(bindings.scopes.len(), 1);
    assert!(uses.is_empty());
    assert!(recovery.inputs.is_empty());
}

#[test]
fn descendant_call_summaries_keep_receiver_and_argument_marks_distinct() {
    let control = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let mut ast = ast::Module::default();
    let missing_receiver = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    let ordinary_receiver = append_expr(&mut ast, ExprKind::Name("receiver".to_owned()));
    let missing_argument = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    let value = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let first = method(&mut ast, missing_receiver, vec![value]);
    let inner = method(&mut ast, ordinary_receiver, vec![missing_argument]);
    let second = method(&mut ast, ordinary_receiver, vec![inner]);
    let root = append_expr(&mut ast, ExprKind::Tuple(vec![first, second]));
    let mut bindings = Bindings::default();
    bindings.push_scope(&control).unwrap();
    let declaration = Span::new(20, 28);
    bindings
        .bind(&control, "receiver".to_owned(), vec![declaration])
        .unwrap();
    let report = Recovery::new(&control, &world, ModuleId(0), &ast, None)
        .call(root, &[argument(first), argument(second)], bindings)
        .unwrap();
    assert!(report.missing);
    assert_eq!(
        report.inputs,
        [(first, false), (inner, true), (second, true), (root, true)]
    );
    assert_eq!(report.uses, HashSet::from([declaration]));
}

#[test]
fn a_closure_parameter_with_a_rejected_pattern_cuts_the_input_short() {
    let control = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let mut ast = ast::Module::default();
    let retained = append_expr(&mut ast, ExprKind::Name("outer".to_owned()));
    let pattern = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind: ast::PatKind::Missing(vec![retained]),
        span: Span::new(1, 2),
    });
    let body = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let closure = append_expr(
        &mut ast,
        ExprKind::Closure {
            params: vec![ast::ClosureParam {
                pat: pattern,
                ty: None,
            }],
            return_type: None,
            body,
        },
    );
    let mut bindings = Bindings::default();
    bindings.push_scope(&control).unwrap();
    let declaration = Span::new(20, 25);
    bindings
        .bind(&control, "outer".to_owned(), vec![declaration])
        .unwrap();
    let report = Recovery::new(&control, &world, ModuleId(0), &ast, None)
        .call(closure, &[argument(closure)], bindings)
        .unwrap();
    assert!(report.missing);
    assert_eq!(report.uses, HashSet::from([declaration]));
}

#[test]
fn lexical_recovery_observes_declarations_before_and_after_each_shadowing_scope() {
    let control = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let mut ast = ast::Module::default();
    let outer = Span::new(100, 101);
    let local = Span::new(200, 201);
    let parameter = Span::new(202, 203);
    let iterator = Span::new(204, 205);
    let arm = Span::new(206, 207);
    let local_pat = pattern(&mut ast, "x", local);
    let parameter_pat = pattern(&mut ast, "x", parameter);
    let iterator_pat = pattern(&mut ast, "x", iterator);
    let arm_pat = pattern(&mut ast, "x", arm);
    let read = append_expr(&mut ast, ExprKind::Name("x".to_owned()));
    let block = append_expr(
        &mut ast,
        ExprKind::Block(ast::Block {
            statements: vec![ast::Stmt {
                kind: ast::StmtKind::Let {
                    mutable: false,
                    target: local_pat,
                    ty: None,
                    value: read,
                },
                span: local,
            }],
            tail: Some(read),
        }),
    );
    let closure = append_expr(
        &mut ast,
        ExprKind::Closure {
            params: vec![ast::ClosureParam {
                pat: parameter_pat,
                ty: None,
            }],
            return_type: None,
            body: read,
        },
    );
    let iteration = append_expr(
        &mut ast,
        ExprKind::Block(ast::Block {
            statements: vec![ast::Stmt {
                kind: ast::StmtKind::Loop(ast::LoopKind::Iter {
                    inout: false,
                    pat: iterator_pat,
                    iterable: read,
                    body: read,
                }),
                span: iterator,
            }],
            tail: None,
        }),
    );
    let matching = append_expr(
        &mut ast,
        ExprKind::Match {
            scrutinee: read,
            arms: vec![ast::MatchArm {
                pat: arm_pat,
                guard: Some(read),
                body: read,
            }],
            source: ast::MatchSource::Match,
        },
    );
    let root = append_expr(
        &mut ast,
        ExprKind::Tuple(vec![block, closure, iteration, matching, read]),
    );
    let mut bindings = Bindings::default();
    bindings.push_scope(&control).unwrap();
    bindings
        .bind(&control, "x".to_owned(), vec![outer])
        .unwrap();
    let mut recovery = Recovery::new(&control, &world, ModuleId(0), &ast, None);
    let mut uses = HashSet::new();
    let mut uses_capacity = 0;
    assert!(
        !recovery
            .input_expr(root, &mut bindings, &mut uses, &mut uses_capacity)
            .unwrap()
    );
    assert_eq!(
        uses,
        HashSet::from([outer, local, parameter, iterator, arm])
    );
    assert_eq!(
        bindings.resolve(&control, "x").unwrap(),
        Some([outer].as_slice())
    );
    assert_eq!(bindings.scopes.len(), 1);
}

#[test]
fn recovery_pattern_roles_preserve_conservative_variant_and_alternative_bindings() {
    let control = CompilerControl::new(CompilerProfile::default());
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "enum Token { Red }\nfn main() {}".to_owned(),
    )
    .unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let checked =
        crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
    assert!(checked.tables(checked.entry).diagnostics.is_empty());
    let mut ast = ast::Module::default();
    let outer = Span::new(100, 103);
    let first = Span::new(200, 203);
    let second = Span::new(300, 303);
    let first_pat = pattern(&mut ast, "Red", first);
    let second_pat = pattern(&mut ast, "Red", second);
    let alternatives = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind: ast::PatKind::Or(vec![first_pat, second_pat]),
        span: first,
    });
    let recovery = Recovery::new(&control, &checked.world, checked.entry, &ast, None);
    for (role, expected) in [
        (PatternRole::Let, vec![second]),
        (PatternRole::Match, vec![outer, first]),
        (PatternRole::Mark, vec![outer]),
    ] {
        let mut bindings = Bindings::default();
        bindings.push_scope(&control).unwrap();
        bindings
            .bind(&control, "Red".to_owned(), vec![outer])
            .unwrap();
        recovery
            .bind_recovery_pattern(alternatives, role, &mut bindings)
            .unwrap();
        assert_eq!(
            bindings.resolve(&control, "Red").unwrap(),
            Some(expected.as_slice())
        );
    }
}

#[test]
fn deep_recovery_walks_keep_source_order_on_a_default_thread() {
    std::thread::spawn(|| {
        let control = CompilerControl::new(CompilerProfile::default());
        let world = World::new();
        let mut ast = ast::Module::default();
        let first_hole = append_expr(&mut ast, ExprKind::Hole);
        let name = append_expr(&mut ast, ExprKind::Name("outer".to_owned()));
        let missing = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
        let last_hole = append_expr(&mut ast, ExprKind::Hole);
        let mut root = append_expr(
            &mut ast,
            ExprKind::Tuple(vec![first_hole, name, missing, last_hole]),
        );
        for _ in 0..20_000 {
            root = append_expr(
                &mut ast,
                ExprKind::Block(ast::Block {
                    statements: Vec::new(),
                    tail: Some(root),
                }),
            );
        }
        let mut holes = Vec::new();
        let mut saw_missing = false;
        let mut hole_capacity = 0;
        collect_recovery_marks(
            &control,
            &ast,
            root,
            &mut holes,
            &mut hole_capacity,
            &mut saw_missing,
        )
        .unwrap();
        assert_eq!(holes, [first_hole, last_hole]);
        assert!(saw_missing);
        let declaration = Span::new(100, 105);
        let mut bindings = Bindings::default();
        bindings.push_scope(&control).unwrap();
        bindings
            .bind(&control, "outer".to_owned(), vec![declaration])
            .unwrap();
        let mut uses = HashSet::new();
        let mut uses_capacity = 0;
        let mut recovery = Recovery::new(&control, &world, ModuleId(0), &ast, None);
        assert!(
            recovery
                .input_expr(root, &mut bindings, &mut uses, &mut uses_capacity)
                .unwrap()
        );
        assert_eq!(uses, HashSet::from([declaration]));
        assert_eq!(
            bindings.resolve(&control, "outer").unwrap(),
            Some([declaration].as_slice())
        );
        assert_eq!(bindings.scopes.len(), 1);
    })
    .join()
    .unwrap();
}

#[test]
fn nested_missing_marks_keep_holes_and_name_uses_without_recursive_walks() {
    std::thread::spawn(|| {
        let control = CompilerControl::new(CompilerProfile::default());
        let world = World::new();
        let mut ast = ast::Module::default();
        let first = append_expr(&mut ast, ExprKind::Hole);
        let read = append_expr(&mut ast, ExprKind::Name("value".into()));
        let last = append_expr(&mut ast, ExprKind::Hole);
        let mut root = append_expr(&mut ast, ExprKind::Missing(vec![first, read, last]));
        for _ in 0..20_000 {
            root = append_expr(&mut ast, ExprKind::Missing(vec![root]));
        }
        let mut holes = Vec::new();
        let mut missing = false;
        collect_recovery_marks(&control, &ast, root, &mut holes, &mut 0, &mut missing).unwrap();
        assert_eq!(holes, [first, last]);
        assert!(missing);
        let declaration = Span::new(20, 25);
        let mut bindings = Bindings::default();
        bindings.push_scope(&control).unwrap();
        bindings
            .bind(&control, "value".into(), vec![declaration])
            .unwrap();
        let mut uses = HashSet::new();
        let mut recovery = Recovery::new(&control, &world, ModuleId(0), &ast, None);
        assert!(
            recovery
                .input_expr(root, &mut bindings, &mut uses, &mut 0)
                .unwrap()
        );
        assert_eq!(uses, HashSet::from([declaration]));
        assert!(control.cancel_handle().cancel());
        assert_eq!(
            collect_recovery_marks(&control, &ast, root, &mut holes, &mut 0, &mut missing),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(holes, [first, last]);
    })
    .join()
    .unwrap();
}
