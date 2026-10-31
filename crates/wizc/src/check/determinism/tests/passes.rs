use super::*;

#[derive(Debug, PartialEq, Eq)]
struct FullPassPhaseUsage {
    outputs_construction: CompilerUsage,
    workspace_construction: CompilerUsage,
    channel_shapes: CompilerUsage,
    deterministic_reach: CompilerUsage,
    checker_scan: CompilerUsage,
    workspace_retirement: CompilerUsage,
    output_publication: CompilerUsage,
}

impl FullPassPhaseUsage {
    fn total(&self) -> CompilerUsage {
        [
            self.outputs_construction,
            self.workspace_construction,
            self.channel_shapes,
            self.deterministic_reach,
            self.checker_scan,
            self.workspace_retirement,
            self.output_publication,
        ]
        .into_iter()
        .try_fold(CompilerUsage::default(), CompilerUsage::checked_add)
        .expect("full-pass phase usage overflow")
    }
}

fn full_pass_phase_usage(fixture: &mut Fixture) -> (FullPassPhaseUsage, usize) {
    let Fixture {
        modules: module_data,
        world,
        tables,
        storage,
        effects,
    } = fixture;
    let modules: Vec<_> = module_data
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let outputs_control = CompilerControl::new(CompilerProfile::default());
    let workspace_control = CompilerControl::new(CompilerProfile::default());
    let shapes_control = CompilerControl::new(CompilerProfile::default());
    let reach_control = CompilerControl::new(CompilerProfile::default());
    let scan_control = CompilerControl::new(CompilerProfile::default());
    let retirement_control = CompilerControl::new(CompilerProfile::default());
    let publication_control = CompilerControl::new(CompilerProfile::default());

    let mut outputs = Outputs::new(&outputs_control, tables.len()).unwrap();
    let mut workspace = Workspace::new(&workspace_control).unwrap();
    ChannelShapes::solve(&shapes_control, world, &mut workspace, None).unwrap();
    deterministic_reach(
        &reach_control,
        world,
        &modules,
        tables,
        &mut workspace,
        None,
    )
    .unwrap();
    {
        let mut checker = Checker {
            budget: &scan_control,
            world,
            modules: &modules,
            tables,
            effects,
            workspace: &mut workspace,
            outputs: &mut outputs,
            reads: None,
            recorded: None,
            bindings: None,
        };
        checker.scan().unwrap();
    }
    let scalar_roots = workspace
        .types
        .values
        .iter()
        .filter(|ty| {
            matches!(
                ty,
                Ty::Int
                    | Ty::Float
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Never
                    | Ty::Error
                    | Ty::Param(_)
                    | Ty::Var(_)
            )
        })
        .count();
    retire::finish(&retirement_control, workspace, Ok(())).unwrap();
    outputs
        .publish(&publication_control, tables, storage)
        .unwrap();

    (
        FullPassPhaseUsage {
            outputs_construction: outputs_control.usage(),
            workspace_construction: workspace_control.usage(),
            channel_shapes: shapes_control.usage(),
            deterministic_reach: reach_control.usage(),
            checker_scan: scan_control.usage(),
            workspace_retirement: retirement_control.usage(),
            output_publication: publication_control.usage(),
        },
        scalar_roots,
    )
}

fn determinism_usage(work: u64, storage: u64, diagnostics: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        diagnostics,
        ..CompilerUsage::default()
    }
}

#[test]
fn full_pass_phase_bills_compose_to_the_integrated_total() {
    let mut fixture = Fixture::new(ALIASED);
    let mut slices = 0;
    for (module, tables) in fixture.modules.iter().zip(&fixture.tables) {
        for (index, expr) in module.ast().exprs.iter().enumerate() {
            let id = ExprId(index.try_into().unwrap());
            if tables.index_kind.get(&id) != Some(&super::super::IndexKind::ListSlice)
                || !tables.linear_temps.contains_key(&id)
            {
                continue;
            }
            let ExprKind::Index { base, .. } = expr.kind else {
                unreachable!("a checked slice belongs to an index expression")
            };
            let slot = tables.linear_temps[&base];
            for plans in [&tables.drops, &tables.unwind_drops] {
                let drop = plans[&expr.span]
                    .iter()
                    .find(|drop| drop.slot == slot)
                    .unwrap();
                assert_eq!(drop.ty, Ty::List(Box::new(Ty::Param(0))));
                assert!(drop.moved.is_empty());
            }
            slices += 1;
        }
    }
    assert_eq!(slices, 1);
    let mut cursor = None;
    for (module_index, (module, tables)) in fixture.modules.iter().zip(&fixture.tables).enumerate()
    {
        for expr in &module.ast().exprs {
            let ExprKind::Block(block) = &expr.kind else {
                continue;
            };
            for statement in &block.stmts {
                let ast::StmtKind::Loop(ast::LoopKind::Iter {
                    inout: false,
                    iterable,
                    ..
                }) = statement.kind
                else {
                    continue;
                };
                if !tables.linear_exprs.contains_key(&iterable) {
                    continue;
                }
                let slot = tables.iter_slots[&iterable];
                let drops = &tables.drops[&statement.span];
                assert_eq!(drops.len(), 1);
                assert_eq!(drops[0].slot, slot);
                assert_eq!(drops[0].ty, Ty::List(Box::new(Ty::Param(0))));
                assert!(drops[0].moved.is_empty());
                assert!(
                    tables
                        .unwind_drops
                        .get(&statement.span)
                        .is_none_or(|drops| drops.iter().all(|drop| drop.slot != slot))
                );
                assert!(cursor.replace((module_index, statement.span)).is_none());
            }
        }
    }
    let (cursor_module, cursor_span) = cursor.expect("the prelude map cursor");
    let (usage, scalar_roots) = full_pass_phase_usage(&mut fixture);
    assert_eq!(scalar_roots, 67);
    let expected = FullPassPhaseUsage {
        outputs_construction: determinism_usage(15, 224, 0),
        workspace_construction: determinism_usage(74, 2_368, 0),
        channel_shapes: determinism_usage(1_072, 16_424, 0),
        deterministic_reach: determinism_usage(1_584, 20_000, 0),
        checker_scan: determinism_usage(120_238, 1_374_004, 1),
        workspace_retirement: determinism_usage(20_424, 5_792, 0),
        output_publication: determinism_usage(19, 32, 0),
    };
    assert_eq!(usage, expected);
    assert_eq!(expected.total(), determinism_usage(143_426, 1_418_844, 1));
    assert_eq!(
        fixture.diagnostics()[0].code,
        "deterministic-channel-aliased"
    );
    let mut without_cursor = Fixture::new(ALIASED);
    assert_eq!(
        without_cursor.tables[cursor_module]
            .drops
            .remove(&cursor_span)
            .unwrap()
            .len(),
        1
    );
    let (prior, scalar_roots) = full_pass_phase_usage(&mut without_cursor);
    assert_eq!(scalar_roots, 66);
    let expected_prior = FullPassPhaseUsage {
        checker_scan: determinism_usage(120_101, 1_372_332, 1),
        workspace_retirement: determinism_usage(20_410, 5_568, 0),
        ..expected
    };
    assert_eq!(prior, expected_prior);
    assert_eq!(prior.total(), determinism_usage(143_275, 1_416_948, 1));
}

#[test]
fn full_pass_has_fixed_exact_and_one_under_resource_boundaries() {
    const WORK: u64 = 143_426;
    const STORAGE: u64 = 1_418_844;
    const DIAGNOSTICS: u64 = 1;

    let measured = CompilerControl::new(CompilerProfile::default());
    let mut fixture = Fixture::new(ALIASED);
    fixture.run(&measured).unwrap();
    assert_eq!(
        measured.usage(),
        CompilerUsage {
            work: WORK,
            storage: STORAGE,
            diagnostics: DIAGNOSTICS,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        fixture.diagnostics()[0].code,
        "deterministic-channel-aliased"
    );

    let exact = limited(WORK, STORAGE, DIAGNOSTICS);
    let mut fixture = Fixture::new(ALIASED);
    fixture.run(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: WORK,
            storage: STORAGE,
            diagnostics: DIAGNOSTICS,
            ..CompilerUsage::default()
        }
    );

    for budget in [
        limited(WORK - 1, STORAGE, DIAGNOSTICS),
        limited(WORK, STORAGE - 1, DIAGNOSTICS),
        limited(WORK, STORAGE, DIAGNOSTICS - 1),
    ] {
        let mut fixture = Fixture::new(ALIASED);
        let before = fixture.diagnostics();
        assert!(matches!(
            fixture.run(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(fixture.diagnostics(), before);
        assert!(fixture.storage_is_unpublished());
    }
}
