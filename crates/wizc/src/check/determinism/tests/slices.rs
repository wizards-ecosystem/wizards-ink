use super::*;

fn slice_place_check(source: &str) -> Checked {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    assert!(modules[0].syntax_diagnostics().is_empty());
    crate::project::check_modules(&modules, 0).unwrap()
}

fn assign_slice_place(budget: &dyn Budget, fixture: &Fixture) -> Result<(), CompilerError> {
    let info = fixture
        .world
        .fns
        .iter()
        .find(|info| info.name == "main")
        .unwrap();
    let ast = fixture.modules[info.module.0 as usize - world::STD_MODULES].ast();
    let ExprKind::Block(body) = &ast.expr(info.body).kind else {
        unreachable!()
    };
    let StmtKind::Assign { target, .. } = body.statements[1].kind else {
        unreachable!()
    };
    let StmtKind::Let {
        target: binding, ..
    } = body.statements[0].kind
    else {
        unreachable!()
    };
    let PatRes::Binding(slot) =
        fixture.tables[info.module.0 as usize - world::STD_MODULES].pattern_resolutions[&binding]
    else {
        unreachable!()
    };
    let modules: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut outputs = Outputs::new(&setup, fixture.tables.len()).unwrap();
    let mut workspace = Workspace::new(&setup).unwrap();
    let original = workspace
        .value_created(&setup, Site::new(info.module, Span::new(0, 1)), None)
        .unwrap();
    let original = workspace
        .value_prefixed(
            &setup,
            original,
            Projection::Element(IndexKey::Int(crate::numeric::Exact::from_i64(3))),
        )
        .unwrap();
    let replacement = workspace
        .value_created(&setup, Site::new(info.module, Span::new(2, 3)), None)
        .unwrap();
    let replacement = workspace
        .value_prefixed(
            &setup,
            replacement,
            Projection::Element(IndexKey::Int(crate::numeric::Exact::from_i64(0))),
        )
        .unwrap();
    let original_env = workspace
        .env_bind_local(&setup, None, slot, original, 0)
        .unwrap();
    let mut env = original_env;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut checker = Checker {
            budget,
            world: &fixture.world,
            modules: &modules,
            tables: &fixture.tables,
            effects: &fixture.effects,
            workspace: &mut workspace,
            outputs: &mut outputs,
            reads: None,
            recorded: None,
            bindings: None,
        };
        checker.assign_place(info.module, target, replacement, &mut env)
    }));
    let inspect = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        workspace.env_local(&inspect, original_env, slot).unwrap(),
        Some(original)
    );
    if matches!(result, Ok(Ok(true))) {
        let updated = workspace.env_local(&inspect, env, slot).unwrap().flatten();
        let entries = workspace.value_known_entries(updated).collect::<Vec<_>>();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .all(|(path, _)| workspace.path_tail(*path).is_none())
        );
        assert!(entries.iter().any(|(path, _)| matches!(
            workspace.path_first(*path),
            Some(Projection::Element(IndexKey::Any))
        )));
        assert!(entries.iter().any(|(path, _)| matches!(
            workspace.path_first(*path),
            Some(Projection::Element(IndexKey::Int(value))) if value == crate::numeric::Exact::from_i64(3)
        )));
    } else {
        assert_eq!(env, original_env);
    }
    retire::finish(&inspect, workspace, Ok(())).unwrap();
    outputs.reject(&inspect, CompilerError::Invalidated);
    match result {
        Ok(result) => result.map(|updated| assert!(updated)),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[test]
fn mutating_slice_places_are_checked_through_composed_windows() {
    for collection in [
        "row.xs[1..3]",
        "row.xs[0..3][1..3]",
        "row.xs[0..3][0..3][1..3]",
    ] {
        let source = format!(
            r#"
resource Row {{ xs: List<()> }}
fn close(row: Row) uses io {{
    match row {{ Row(xs: xs) => print("remaining {{xs}}") }}
}}
fn main() uses io {{
    var row = Row(xs: [(), (), ()])
    for inout item in &{collection} {{ panic("loop stopped") }}
}}
"#
        );
        let checked = slice_place_check(&source);
        assert!(
            !checked.has_errors(),
            "{collection}: {:?}",
            checked.module_tables()
        );
    }
}

#[test]
fn slice_place_updates_retain_channel_owners_at_the_same_collection_depth() {
    for update in [
        "channels[0..1] = [replacement]",
        "channels[0..2][0..1] = [replacement]",
        "channels[0..2][0] = replacement",
        "for inout item in &channels[0..1] { item = replacement }",
    ] {
        let source = format!(
            r#"
fn main() {{
    let original: Channel<Int> = channel(2)
    let replacement: Channel<Int> = channel(2)
    var channels = [original, original]
    {update}
    scope deterministic {{
        let first = spawn {{ channels[0].send(1) }}
        let second = spawn {{ replacement.send(2) }}
        first.join()
        second.join()
    }}
}}
"#
        );
        let checked = slice_place_check(&source);
        let diagnostics = &checked.module_tables()[0].diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "nondeterministic-channel"),
            "{update}: {diagnostics:?}"
        );
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code == "nondeterministic-channel"),
            "{update}: {diagnostics:?}"
        );
    }
}

#[test]
fn slice_place_publication_handles_limits_and_every_abnormal_exit() {
    let fixture =
        Fixture::new("fn main() {\n var items = [1, 2, 3, 4]\n items[0..4][1..3] = [5, 6]\n}\n");
    let measured = CompilerControl::new(CompilerProfile::default());
    assign_slice_place(&measured, &fixture).unwrap();
    let usage = measured.usage();
    let exact = limited(usage.work, usage.storage, 0);
    assign_slice_place(&exact, &fixture).unwrap();
    assert_eq!(exact.usage(), usage);
    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        assert!(matches!(
            assign_slice_place(&budget, &fixture),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let admissions = AdmissionBudget::new(None);
    assign_slice_place(&admissions, &fixture).unwrap();
    for target in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || assign_slice_place(&budget, &fixture));
            assert_eq!(budget.seen.get(), target);
        }
    }
    let polls = PollBudget::new();
    assign_slice_place(&polls, &fixture).unwrap();
    for target in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || assign_slice_place(&budget, &fixture));
            assert!(budget.triggered.get());
        }
    }
}
