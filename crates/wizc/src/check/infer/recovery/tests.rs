use super::super::tests::append_expr;
use super::*;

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
        is_ref: false,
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
fn descendant_call_summaries_keep_receiver_and_argument_marks_distinct() {
    let world = World::new();
    let mut ast = ast::Module::default();
    let missing_receiver = append_expr(&mut ast, ExprKind::Missing);
    let ordinary_receiver = append_expr(&mut ast, ExprKind::Name("receiver".to_owned()));
    let missing_argument = append_expr(&mut ast, ExprKind::Missing);
    let value = append_expr(&mut ast, ExprKind::Int(1));
    let first = method(&mut ast, missing_receiver, vec![value]);
    let inner = method(&mut ast, ordinary_receiver, vec![missing_argument]);
    let second = method(&mut ast, ordinary_receiver, vec![inner]);
    let root = append_expr(&mut ast, ExprKind::Tuple(vec![first, second]));
    let mut bindings = Bindings::default();
    bindings.push_scope();
    let declaration = Span::new(20, 28);
    bindings.bind("receiver".to_owned(), vec![declaration]);
    let report = Recovery::new(&world, ModuleId(0), &ast).call(
        root,
        &[argument(first), argument(second)],
        bindings,
    );
    assert!(report.missing);
    assert_eq!(
        report.inputs,
        [(first, false), (inner, true), (second, true), (root, true)]
    );
    assert_eq!(report.uses, HashSet::from([declaration]));
}

#[test]
fn lexical_recovery_observes_declarations_before_and_after_each_shadowing_scope() {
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
            stmts: vec![ast::Stmt {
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
                pattern: parameter_pat,
                ty: None,
            }],
            ret: None,
            body: read,
        },
    );
    let iteration = append_expr(
        &mut ast,
        ExprKind::Block(ast::Block {
            stmts: vec![ast::Stmt {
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
        },
    );
    let root = append_expr(
        &mut ast,
        ExprKind::Tuple(vec![block, closure, iteration, matching, read]),
    );
    let mut bindings = Bindings::default();
    bindings.push_scope();
    bindings.bind("x".to_owned(), vec![outer]);
    let mut recovery = Recovery::new(&world, ModuleId(0), &ast);
    let mut uses = HashSet::new();
    assert!(!recovery.input_expr(root, &mut bindings, &mut uses));
    assert_eq!(
        uses,
        HashSet::from([outer, local, parameter, iterator, arm])
    );
    assert_eq!(bindings.resolve("x"), Some([outer].as_slice()));
    assert_eq!(bindings.scopes.len(), 1);
}

#[test]
fn recovery_pattern_roles_preserve_conservative_variant_and_alternative_bindings() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "enum Token { Red }\nfn main() {}".to_owned(),
    );
    assert!(module.syntax_diagnostics().is_empty());
    let checked = crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0);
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
    let recovery = Recovery::new(&checked.world, checked.entry, &ast);
    for (role, expected) in [
        (PatternRole::Let, vec![second]),
        (PatternRole::Match, vec![outer, first]),
        (PatternRole::Mark, vec![outer]),
    ] {
        let mut bindings = Bindings::default();
        bindings.push_scope();
        bindings.bind("Red".to_owned(), vec![outer]);
        recovery.bind_recovery_pattern(alternatives, role, &mut bindings);
        assert_eq!(bindings.resolve("Red"), Some(expected.as_slice()));
    }
}

#[test]
fn deep_recovery_walks_keep_source_order_on_a_default_thread() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let first_hole = append_expr(&mut ast, ExprKind::Hole);
        let name = append_expr(&mut ast, ExprKind::Name("outer".to_owned()));
        let missing = append_expr(&mut ast, ExprKind::Missing);
        let last_hole = append_expr(&mut ast, ExprKind::Hole);
        let mut root = append_expr(
            &mut ast,
            ExprKind::Tuple(vec![first_hole, name, missing, last_hole]),
        );
        for _ in 0..20_000 {
            root = append_expr(
                &mut ast,
                ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(root),
                }),
            );
        }
        let mut holes = Vec::new();
        let mut saw_missing = false;
        collect_recovery_marks(&ast, root, &mut holes, &mut saw_missing);
        assert_eq!(holes, [first_hole, last_hole]);
        assert!(saw_missing);
        let declaration = Span::new(100, 105);
        let mut bindings = Bindings::default();
        bindings.push_scope();
        bindings.bind("outer".to_owned(), vec![declaration]);
        let mut uses = HashSet::new();
        let mut recovery = Recovery::new(&world, ModuleId(0), &ast);
        assert!(recovery.input_expr(root, &mut bindings, &mut uses));
        assert_eq!(uses, HashSet::from([declaration]));
        assert_eq!(bindings.resolve("outer"), Some([declaration].as_slice()));
        assert_eq!(bindings.scopes.len(), 1);
    })
    .join()
    .unwrap();
}
