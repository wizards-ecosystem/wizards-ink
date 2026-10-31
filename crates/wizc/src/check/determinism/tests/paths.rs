use super::*;

struct PathConcatCase {
    workspace: Workspace<'static>,
    path: PathId,
    replacement: ValueId,
}

fn path_concat_case(budget: &dyn Budget, width: usize) -> Result<PathConcatCase, CompilerError> {
    let mut workspace = Workspace::new(budget)?;
    let result = (|| {
        let mut path = None;
        for index in (0..width).rev() {
            budget.work(1)?;
            let field = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            path = workspace.path_prepend(budget, Projection::Field(field), path)?;
        }
        let site = Site::new(ModuleId(world::STD_MODULES as u32), Span::new(10, 11));
        let mut replacement = workspace.begin_value();
        workspace.value_push_external(budget, &mut replacement, site, None)?;
        let replacement = workspace.finish_value_build(budget, replacement)?;
        Ok((path, replacement))
    })();
    match result {
        Ok((path, replacement)) => Ok(PathConcatCase {
            workspace,
            path,
            replacement,
        }),
        Err(error) => match retire::finish(budget, workspace, Err(error)) {
            Ok(()) => unreachable!("a failed path fixture cannot succeed"),
            Err(error) => Err(error),
        },
    }
}

fn assert_replaced_path(
    budget: &dyn Budget,
    workspace: &Workspace<'_>,
    value: ValueId,
    expected: PathId,
) {
    let entries: Vec<_> = workspace.value_known_entries(value).collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        workspace.path_cmp(budget, entries[0].0, expected).unwrap(),
        Ordering::Equal
    );
}

#[test]
fn deep_path_replacement_is_linear_exact_and_atomic() {
    let run = |width| {
        let setup = CompilerControl::new(CompilerProfile::default());
        let PathConcatCase {
            mut workspace,
            path,
            replacement,
        } = path_concat_case(&setup, width).unwrap();
        let operation = CompilerControl::new(CompilerProfile::default());
        let value = workspace
            .value_replace(&operation, None, path, replacement)
            .unwrap();
        let usage = operation.usage();
        let inspect = CompilerControl::new(CompilerProfile::default());
        assert_replaced_path(&inspect, &workspace, value, path);
        retire::finish(&inspect, workspace, Ok(())).unwrap();
        usage
    };
    let small = run(64);
    let large = run(256);
    assert!(large.work < small.work * 6, "{small:?} {large:?}");
    assert!(large.storage < small.storage * 6, "{small:?} {large:?}");

    let setup = CompilerControl::new(CompilerProfile::default());
    let PathConcatCase {
        mut workspace,
        path,
        replacement,
    } = path_concat_case(&setup, 64).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    workspace
        .value_replace(&measured, None, path, replacement)
        .unwrap();
    let usage = measured.usage();
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    let setup = CompilerControl::new(CompilerProfile::default());
    let PathConcatCase {
        mut workspace,
        path,
        replacement,
    } = path_concat_case(&setup, 64).unwrap();
    let exact = limited(usage.work, usage.storage, 0);
    workspace
        .value_replace(&exact, None, path, replacement)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let setup = CompilerControl::new(CompilerProfile::default());
        let PathConcatCase {
            mut workspace,
            path,
            replacement,
        } = path_concat_case(&setup, 64).unwrap();
        let value_count = workspace.value_count();
        assert!(matches!(
            workspace.value_replace(&budget, None, path, replacement),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.value_count(), value_count);
        let cleanup = CompilerControl::new(CompilerProfile::default());
        retire::finish(&cleanup, workspace, Ok(())).unwrap();
    }

    let success = PollBudget::new();
    let setup = CompilerControl::new(CompilerProfile::default());
    let PathConcatCase {
        mut workspace,
        path,
        replacement,
    } = path_concat_case(&setup, 8).unwrap();
    workspace
        .value_replace(&success, None, path, replacement)
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 20);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let setup = CompilerControl::new(CompilerProfile::default());
            let PathConcatCase {
                mut workspace,
                path,
                replacement,
            } = path_concat_case(&setup, 8).unwrap();
            let value_count = workspace.value_count();
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .value_replace(&budget, None, path, replacement)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(workspace.value_count(), value_count);
            let cleanup = CompilerControl::new(CompilerProfile::default());
            retire::finish(&cleanup, workspace, Ok(())).unwrap();
        }
    }
}
