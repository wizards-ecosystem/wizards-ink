use super::*;

fn checker<'a>(
    checked: &'a crate::check::Checked,
    modules: &'a [(String, &'a ast::Module)],
) -> Checker<'a> {
    Checker {
        world: &checked.world,
        modules,
        tables: &checked.module_tables,
        effects: &checked.effects,
        channel_shapes: ChannelShapes::solve(&checked.world),
        reaches_scope: deterministic_reach(&checked.world, modules, &checked.module_tables),
        diagnostics: Vec::new(),
    }
}

fn main_facts(checked: &crate::check::Checked, modules: &[(String, &ast::Module)]) -> ScopeFacts {
    let main = checked
        .world
        .fns
        .iter()
        .find(|info| info.name == "main")
        .unwrap();
    let mut checker = checker(checked, modules);
    let site = Site::new(main.module, main.span);
    let mut env = Env::default();
    let mut state = WalkState::scope(ScopeFacts::new(main.module, main.span), Vec::new());
    checker.walk_expr(
        main.module,
        main.body,
        &mut env,
        Owner::Scope(site),
        &mut state,
    );
    assert!(state.active_calls.is_empty());
    assert!(state.call_context.is_empty());
    assert!(state.returns.is_empty());
    assert!(state.loops.is_empty());
    assert_eq!(state.type_args.len(), 1);
    state.facts.unwrap()
}

#[test]
fn deep_helper_contexts_preserve_channel_owners_on_default_stack() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let mut asts: Vec<_> = modules
        .iter()
        .map(|module| (module.name.clone(), module.ast().clone()))
        .collect();
    std::thread::spawn(move || {
        let refs: Vec<_> = asts.iter().map(|(name, ast)| (name.clone(), ast)).collect();
        let before = main_facts(&checked, &refs);
        assert_eq!(before.channels.len(), 1);
        assert_eq!(before.channels.values().next().unwrap().sends.len(), 2);
        let body = checked
            .world
            .fns
            .iter()
            .find(|info| info.name == "produce")
            .unwrap()
            .body;
        let ast = &mut asts[0].1;
        let original = ast.expr(body).clone();
        let mut inside = ExprId(ast.exprs.len() as u32);
        ast.exprs.push(original);
        for _ in 0..2_048 {
            let wrapper = ExprId(ast.exprs.len() as u32);
            ast.exprs.push(ast::Expr {
                kind: ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(inside),
                }),
                span: Span::new(100_000 + wrapper.0 * 2, 100_001 + wrapper.0 * 2),
            });
            inside = wrapper;
        }
        ast.exprs[body.0 as usize].kind = ExprKind::Block(ast::Block {
            stmts: Vec::new(),
            tail: Some(inside),
        });
        let refs: Vec<_> = asts.iter().map(|(name, ast)| (name.clone(), ast)).collect();
        assert_eq!(main_facts(&checked, &refs), before);
    })
    .join()
    .unwrap();
}

#[test]
fn nested_type_projections_use_the_default_stack() {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    std::thread::spawn(move || {
        let refs: Vec<_> = modules
            .iter()
            .map(|module| (module.name.clone(), module.ast()))
            .collect();
        let checker = checker(&checked, &refs);
        let mut ty = Ty::Chan(Box::new(Ty::Int));
        for _ in 0..1_024 {
            ty = Ty::List(Box::new(ty));
        }
        let site = Site::new(ModuleId(world::STD_MODULES as u32), Span::new(0, 1));
        let found = checker.external_value(&ty, site);
        assert!(checker.ty_may_hold_channel(&ty));
        assert!(found.unknown.is_empty());
        assert_eq!(found.known.len(), 1);
        let (path, channels) = found.known.iter().next().unwrap();
        assert_eq!(path.len(), 1_024);
        assert_eq!(
            channels,
            &BTreeSet::from([ChannelId::External {
                site,
                path: path.clone()
            }])
        );
        assert!(checker.cleanup_leaves(&ty, &[]).is_empty());
    })
    .join()
    .unwrap();
}

#[test]
fn deep_callable_captures_clone_and_drop_on_default_stack() {
    std::thread::spawn(|| {
        let module = ModuleId(world::STD_MODULES as u32);
        let mut value = CallableValue {
            targets: vec![Callable::Named(FnId(7))],
            unknown: true,
        };
        for depth in 0..4_096 {
            value = CallableValue {
                targets: vec![
                    Callable::Builtin(BuiltinId(3)),
                    Callable::Closure {
                        module,
                        expr: ExprId(depth),
                        captures: vec![ChannelValue::unknown()],
                        capture_callables: vec![value],
                    },
                ],
                unknown: depth % 2 == 0,
            };
        }
        let copy = value.clone();
        let mut here = &copy;
        for depth in (0..4_096).rev() {
            assert_eq!(here.unknown, depth % 2 == 0);
            assert!(matches!(here.targets[0], Callable::Builtin(BuiltinId(3))));
            let Callable::Closure {
                expr,
                captures,
                capture_callables,
                ..
            } = &here.targets[1]
            else {
                panic!("nested capture");
            };
            assert_eq!(*expr, ExprId(depth));
            assert_eq!(captures, &[ChannelValue::unknown()]);
            here = &capture_callables[0];
        }
        assert!(here.unknown);
        assert!(matches!(
            here.targets.as_slice(),
            [Callable::Named(FnId(7))]
        ));
        drop(copy);
        drop(value);
    })
    .join()
    .unwrap();
}
