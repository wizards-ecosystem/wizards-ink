use super::*;

const TUPLE_BINDING: &str = r#"
fn main() {
    let (a, b, c, d, e, f, g, h) = (1, 2, 3, 4, 5, 6, 7, 8)
}
"#;

#[derive(Clone, Copy)]
struct PatternBindObservation {
    locals: usize,
    envs: usize,
    bound: bool,
}

fn bind_tuple_pattern(
    budget: &dyn Budget,
    fixture: &mut Fixture,
) -> Result<PatternBindObservation, CompilerError> {
    let (module, pat) = {
        let info = fixture
            .world
            .fns
            .iter()
            .find(|info| info.name == "main")
            .unwrap();
        let module = info.module;
        let ast = fixture.modules[module.0 as usize - world::STD_MODULES].ast();
        let ExprKind::Block(body) = &ast.expr(info.body).kind else {
            panic!("main body");
        };
        let StmtKind::Let { target, .. } = &body.statements[0].kind else {
            panic!("tuple binding");
        };
        (module, *target)
    };
    let modules: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut outputs = Outputs::new(&setup, fixture.tables.len()).unwrap();
    let mut workspace = Workspace::new(&setup).unwrap();
    let value = workspace.value_unknown(&setup).unwrap();
    let result = {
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
        checker.bind_pattern(module, pat, value, None, 7)
    };
    if result.is_err() {
        assert_eq!(workspace.local_binding_count(), 0);
        assert_eq!(workspace.env_count(), 0);
    }
    let result = result.map(|env| PatternBindObservation {
        locals: workspace.local_binding_count(),
        envs: workspace.env_count(),
        bound: env.is_some(),
    });
    let cleanup = CompilerControl::new(CompilerProfile::default());
    let result = retire::finish(&cleanup, workspace, result);
    assert!(matches!(
        outputs.reject(&cleanup, CompilerError::Invalidated),
        CompilerError::Invalidated
    ));
    result
}

#[test]
fn tuple_pattern_batch_handles_every_poll_and_exact_resource_boundary() {
    let success = PollBudget::new();
    let mut fixture = Fixture::new(TUPLE_BINDING);
    let observation = bind_tuple_pattern(&success, &mut fixture).unwrap();
    assert_eq!(observation.locals, 8);
    assert_eq!(observation.envs, 1);
    assert!(observation.bound);
    let polls = success.polls.get();
    assert!(polls > 20);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            let mut fixture = Fixture::new(TUPLE_BINDING);
            let before = fixture.diagnostics();
            assert_stop(stop, || {
                bind_tuple_pattern(&budget, &mut fixture).map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(fixture.diagnostics(), before);
            assert!(fixture.storage_is_unpublished());
        }
    }

    let measured = CompilerControl::new(CompilerProfile::default());
    let mut fixture = Fixture::new(TUPLE_BINDING);
    bind_tuple_pattern(&measured, &mut fixture).unwrap();
    let usage = measured.usage();
    let exact = limited(usage.work, usage.storage, 0);
    let mut fixture = Fixture::new(TUPLE_BINDING);
    bind_tuple_pattern(&exact, &mut fixture).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let mut fixture = Fixture::new(TUPLE_BINDING);
        let before = fixture.diagnostics();
        assert!(matches!(
            bind_tuple_pattern(&budget, &mut fixture),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(fixture.diagnostics(), before);
        assert!(fixture.storage_is_unpublished());
    }
}
