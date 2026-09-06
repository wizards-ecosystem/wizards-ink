use super::*;

fn push(ast: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(ast.exprs.len() as u32);
    ast.exprs.push(ast::Expr {
        kind,
        span: Span::new(100_000 + id.0 * 2, 100_001 + id.0 * 2),
    });
    id
}

fn function_plans(
    world: &World,
    ast: &ast::Module,
    tables: &ModuleTables,
    function: FnId,
) -> (Drops, Drops) {
    let body = world.fn_info(function).body;
    let mut walk = Walk::new(world, ast, tables);
    walk.enter_fn(function);
    let flow = walk.expr(body);
    walk.leave_block(flow, ast.expr(body).span, Some(body));
    let (diagnostics, plans) = walk.finish();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    (plans.0, plans.1)
}

#[test]
fn deep_value_contexts_preserve_live_sibling_cleanup_on_default_stack() {
    let ledger = include_str!("../../../tests/fixtures/embedded/programs/resources/module-01.wzi");
    let source = format!(
        "{ledger}\nfn main() uses io {{\nlet first = Ledger(name: \"first\")\n\
         let second = Ledger(name: \"second\")\nclose(first)\n}}"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let mut checked = crate::project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    );
    let world = checked.world;
    let mut tables = checked.module_tables.remove(0);
    let mut ast = modules[0].ast().clone();
    std::thread::spawn(move || {
        let before = function_plans(&world, &ast, &tables, function);
        let body = world.fn_info(function).body;
        let ExprKind::Block(block) = &ast.expr(body).kind else {
            panic!("function block");
        };
        let mut tail = block.tail.expect("the consuming call is the tail");
        let mut wrappers = Vec::new();
        for _ in 0..2_048 {
            tail = push(
                &mut ast,
                ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(tail),
                }),
            );
            wrappers.push(ast.expr(tail).span);
        }
        let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else {
            unreachable!();
        };
        block.tail = Some(tail);
        let slots = tables.bodies[&body].slots;
        collect::allocate_body_temps(&ast, &mut tables, body, body);
        assert_eq!(tables.bodies[&body].slots, slots);
        let after = function_plans(&world, &ast, &tables, function);
        assert_eq!(after.0, before.0);
        for (span, drops) in &before.1 {
            assert_eq!(after.1.get(span), Some(drops));
        }
        let sibling = &before.0[&ast.expr(body).span];
        assert_eq!(sibling.len(), 1);
        for span in &wrappers {
            assert_eq!(after.1.get(span), Some(sibling));
        }
        assert_eq!(after.1.len(), before.1.len() + wrappers.len());
    })
    .join()
    .unwrap();
}

#[test]
fn deep_branch_loop_and_closure_contexts_use_the_default_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let tables = ModuleTables::default();
        let condition = push(&mut ast, ExprKind::Bool(false));
        let mut body = push(&mut ast, ExprKind::Tuple(Vec::new()));
        let pattern = ast::PatId(0);
        ast.pats.push(ast::Pat {
            kind: ast::PatKind::Wildcard(Vec::new()),
            span: Span::new(0, 1),
        });
        for depth in 0..1_024 {
            body = match depth % 5 {
                0 => push(
                    &mut ast,
                    ExprKind::If {
                        cond: condition,
                        then_branch: body,
                        else_branch: None,
                    },
                ),
                1 => push(
                    &mut ast,
                    ExprKind::Match {
                        scrutinee: condition,
                        arms: vec![ast::MatchArm {
                            pat: pattern,
                            guard: Some(condition),
                            body,
                        }],
                    },
                ),
                2 => push(
                    &mut ast,
                    ExprKind::Block(ast::Block {
                        stmts: vec![ast::Stmt {
                            kind: StmtKind::Loop(ast::LoopKind::While { condition, body }),
                            span: Span::new(0, 1),
                        }],
                        tail: None,
                    }),
                ),
                3 => {
                    let callee = push(
                        &mut ast,
                        ExprKind::Closure {
                            params: Vec::new(),
                            ret: None,
                            body,
                        },
                    );
                    push(
                        &mut ast,
                        ExprKind::Call {
                            callee,
                            type_args: Vec::new(),
                            args: Vec::new(),
                        },
                    )
                }
                _ => push(
                    &mut ast,
                    ExprKind::Scope {
                        body,
                        deterministic: false,
                    },
                ),
            };
        }
        let mut walk = Walk::new(&world, &ast, &tables);
        walk.open_block();
        let flow = walk.expr(body);
        assert!(flow == Flow::Normal);
        walk.leave_block(flow, ast.expr(body).span, None);
        assert!(walk.blocks.is_empty());
        assert!(walk.loop_floors.is_empty());
        assert!(walk.break_states.is_empty());
        let (diagnostics, (drops, unwind, _)) = walk.finish();
        assert!(diagnostics.is_empty());
        assert!(drops.is_empty());
        assert!(unwind.is_empty());
    })
    .join()
    .unwrap();
}
