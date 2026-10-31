use super::*;

struct LocalUpdateCase {
    workspace: Workspace<'static>,
    env: EnvId,
    first: ValueId,
    second: ValueId,
    callable: CallableValueId,
    updates: LocalUpdates,
}

fn local_update_case(budget: &dyn Budget) -> Result<LocalUpdateCase, CompilerError> {
    let mut workspace = Workspace::new(budget)?;
    let result = (|| {
        let module = ModuleId(world::STD_MODULES as u32);
        let first = workspace.value_created(budget, Site::new(module, Span::new(1, 2)), None)?;
        let second = workspace.value_created(budget, Site::new(module, Span::new(2, 3)), None)?;
        let callable = workspace.callable_single(budget, CallableTarget::Named(FnId(0)))?;
        let mut captures = workspace.begin_captures(budget)?;
        workspace.push_capture(budget, &mut captures, first, callable)?;
        let env = workspace.env_from_capture_build(budget, captures)?;
        let env = workspace.env_bind_local(budget, env, 2, first, 1)?;
        let env = workspace.env_set_local_callable(budget, env, 2, callable)?;
        let updates = local_updates(
            budget,
            &[(3, first, 3), (1, first, 1), (3, second, 4), (2, second, 2)],
        )?;
        Ok((env, first, second, callable, updates))
    })();
    match result {
        Ok((env, first, second, callable, updates)) => Ok(LocalUpdateCase {
            workspace,
            env,
            first,
            second,
            callable,
            updates,
        }),
        Err(error) => match retire::finish(budget, workspace, Err(error)) {
            Ok(()) => unreachable!("a failed local update fixture cannot succeed"),
            Err(error) => Err(error),
        },
    }
}

#[test]
fn local_updates_merge_once_and_keep_the_last_value_and_existing_callable() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        first,
        second,
        callable,
        updates,
        ..
    } = local_update_case(&budget).unwrap();
    assert_eq!(workspace.local_binding_count(), 3);
    assert_eq!(workspace.env_count(), 3);
    assert_eq!(workspace.env_capture(&budget, env, 0).unwrap(), Some(first));
    assert_eq!(
        workspace.env_capture_callable(&budget, env, 0).unwrap(),
        Some(callable)
    );

    let env = workspace
        .env_bind_local_updates(&budget, env, updates)
        .unwrap();
    assert_eq!(workspace.local_binding_count(), 6);
    assert_eq!(workspace.env_count(), 4);
    assert_eq!(workspace.env_local(&budget, env, 1).unwrap(), Some(first));
    assert_eq!(workspace.env_local_born(&budget, env, 1).unwrap(), Some(1));
    assert_eq!(workspace.env_local(&budget, env, 2).unwrap(), Some(second));
    assert_eq!(
        workspace.env_local_callable(&budget, env, 2).unwrap(),
        Some(callable)
    );
    assert_eq!(workspace.env_local_born(&budget, env, 2).unwrap(), Some(2));
    assert_eq!(workspace.env_local(&budget, env, 3).unwrap(), Some(second));
    assert_eq!(workspace.env_local_born(&budget, env, 3).unwrap(), Some(4));
    assert_eq!(workspace.env_capture(&budget, env, 0).unwrap(), Some(first));
    assert_eq!(
        workspace.env_capture_callable(&budget, env, 0).unwrap(),
        Some(callable)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn every_local_update_poll_is_atomic_on_failure_cancellation_and_panic() {
    const POLLS: usize = 194;

    let success = PollBudget::new();
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&success).unwrap();
    success.reset(None);
    workspace
        .env_bind_local_updates(&success, env, updates)
        .unwrap();
    assert_eq!(success.polls.get(), POLLS);
    retire::finish(&success, workspace, Ok(())).unwrap();

    for target in 1..=POLLS {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let LocalUpdateCase {
                mut workspace,
                env,
                first,
                callable,
                updates,
                ..
            } = local_update_case(&budget).unwrap();
            let local_count = workspace.local_binding_count();
            let env_count = workspace.env_count();
            let capacities = workspace.env_capacities();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_bind_local_updates(&budget, env, updates)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(workspace.local_binding_count(), local_count);
            assert_eq!(workspace.env_count(), env_count);
            assert_eq!(workspace.env_capacities(), capacities);

            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(workspace.env_local(&inspect, env, 1).unwrap(), None);
            assert_eq!(workspace.env_local(&inspect, env, 2).unwrap(), Some(first));
            assert_eq!(
                workspace.env_local_callable(&inspect, env, 2).unwrap(),
                Some(callable)
            );
            assert_eq!(workspace.env_local_born(&inspect, env, 2).unwrap(), Some(1));
            assert_eq!(workspace.env_local(&inspect, env, 3).unwrap(), None);
            assert_eq!(
                workspace.env_capture(&inspect, env, 0).unwrap(),
                Some(first)
            );
            assert_eq!(
                workspace.env_capture_callable(&inspect, env, 0).unwrap(),
                Some(callable)
            );
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn local_update_batch_has_exact_resource_and_admission_boundaries() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&setup).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    workspace
        .env_bind_local_updates(&measured, env, updates)
        .unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    let setup = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&setup).unwrap();
    let exact = limited(usage.work, usage.storage, 0);
    workspace
        .env_bind_local_updates(&exact, env, updates)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let setup = CompilerControl::new(CompilerProfile::default());
        let LocalUpdateCase {
            mut workspace,
            env,
            first,
            callable,
            updates,
            ..
        } = local_update_case(&setup).unwrap();
        let local_count = workspace.local_binding_count();
        let env_count = workspace.env_count();
        let capacities = workspace.env_capacities();
        assert!(matches!(
            workspace.env_bind_local_updates(&budget, env, updates),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.local_binding_count(), local_count);
        assert_eq!(workspace.env_count(), env_count);
        assert_eq!(workspace.env_capacities(), capacities);

        let inspect = CompilerControl::new(CompilerProfile::default());
        assert_eq!(workspace.env_local(&inspect, env, 1).unwrap(), None);
        assert_eq!(workspace.env_local(&inspect, env, 2).unwrap(), Some(first));
        assert_eq!(
            workspace.env_local_callable(&inspect, env, 2).unwrap(),
            Some(callable)
        );
        assert_eq!(
            workspace.env_capture(&inspect, env, 0).unwrap(),
            Some(first)
        );
        assert_eq!(
            workspace.env_capture_callable(&inspect, env, 0).unwrap(),
            Some(callable)
        );
        retire::finish(&inspect, workspace, Ok(())).unwrap();
    }

    let setup = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&setup).unwrap();
    let admissions = AdmissionBudget::new(None);
    workspace
        .env_bind_local_updates(&admissions, env, updates)
        .unwrap();
    let expected_admissions = admissions.admitted.borrow().clone();
    assert_eq!(expected_admissions.len(), 77);
    assert_eq!(expected_admissions[0], 2);
    assert!(expected_admissions[1..5].iter().all(|work| *work == 1));
    assert_eq!(expected_admissions[5], 4);
    assert_eq!(expected_admissions[6], 2);
    assert!(
        expected_admissions[7..expected_admissions.len() - 1]
            .iter()
            .all(|work| *work == 1)
    );
    assert_eq!(expected_admissions.last(), Some(&36));
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=expected_admissions.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let setup = CompilerControl::new(CompilerProfile::default());
            let LocalUpdateCase {
                mut workspace,
                env,
                first,
                callable,
                updates,
                ..
            } = local_update_case(&setup).unwrap();
            let local_count = workspace.local_binding_count();
            let env_count = workspace.env_count();
            let capacities = workspace.env_capacities();
            let admissions = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_bind_local_updates(&admissions, env, updates)
                    .map(|_| ())
            });
            assert_eq!(admissions.seen.get(), target);
            assert_eq!(
                admissions.admitted.borrow().as_slice(),
                &expected_admissions[..target]
            );
            assert_eq!(workspace.local_binding_count(), local_count);
            assert_eq!(workspace.env_count(), env_count);
            assert_eq!(workspace.env_capacities(), capacities);

            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(workspace.env_local(&inspect, env, 1).unwrap(), None);
            assert_eq!(workspace.env_local(&inspect, env, 2).unwrap(), Some(first));
            assert_eq!(
                workspace.env_capture(&inspect, env, 0).unwrap(),
                Some(first)
            );
            assert_eq!(
                workspace.env_capture_callable(&inspect, env, 0).unwrap(),
                Some(callable)
            );
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}
