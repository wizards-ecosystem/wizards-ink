use super::*;

struct EnvMergeCase {
    workspace: Workspace<'static>,
    left: EnvId,
    right: EnvId,
    left_value: ValueId,
    right_value: ValueId,
}

fn env_merge_case() -> EnvMergeCase {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let left_value = workspace
        .value_created(&budget, Site::new(module, Span::new(1, 2)), None)
        .unwrap();
    let right_value = workspace
        .value_created(&budget, Site::new(module, Span::new(2, 3)), None)
        .unwrap();

    let mut left_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut left_captures, left_value, None)
        .unwrap();
    let left = workspace
        .env_from_capture_build(&budget, left_captures)
        .unwrap();
    let left = workspace
        .env_bind_local(&budget, left, 9, left_value, 41)
        .unwrap();

    let mut right_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut right_captures, right_value, None)
        .unwrap();
    let right = workspace
        .env_from_capture_build(&budget, right_captures)
        .unwrap();
    let right = workspace
        .env_bind_local(&budget, right, 9, right_value, 99)
        .unwrap();

    EnvMergeCase {
        workspace,
        left,
        right,
        left_value,
        right_value,
    }
}

fn assert_env_merge_parents(case: &EnvMergeCase) {
    let inspect = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        case.workspace.env_local(&inspect, case.left, 9).unwrap(),
        Some(case.left_value)
    );
    assert_eq!(
        case.workspace
            .env_local_born(&inspect, case.left, 9)
            .unwrap(),
        Some(41)
    );
    assert_eq!(
        case.workspace.env_capture(&inspect, case.left, 0).unwrap(),
        Some(case.left_value)
    );
    assert_eq!(
        case.workspace.env_local(&inspect, case.right, 9).unwrap(),
        Some(case.right_value)
    );
    assert_eq!(
        case.workspace.env_capture(&inspect, case.right, 0).unwrap(),
        Some(case.right_value)
    );
}

fn assert_merged_environment(case: &EnvMergeCase, merged: EnvId) {
    let inspect = CompilerControl::new(CompilerProfile::default());
    assert!(
        case.workspace
            .env_local(&inspect, merged, 9)
            .unwrap()
            .flatten()
            .is_some()
    );
    assert_eq!(
        case.workspace.env_local_born(&inspect, merged, 9).unwrap(),
        Some(41)
    );
    assert!(
        case.workspace
            .env_capture(&inspect, merged, 0)
            .unwrap()
            .flatten()
            .is_some()
    );
    assert_env_merge_parents(case);
}

#[test]
fn persistent_environments_preserve_extreme_slots_nested_options_and_parent_snapshots() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let first = workspace
        .value_created(&budget, Site::new(module, Span::new(1, 2)), None)
        .unwrap();
    let second = workspace
        .value_created(&budget, Site::new(module, Span::new(2, 3)), None)
        .unwrap();

    let mut captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut captures, None, None)
        .unwrap();
    workspace
        .push_capture(&budget, &mut captures, first, None)
        .unwrap();
    let captured = workspace.env_from_capture_build(&budget, captures).unwrap();
    assert_eq!(
        workspace.env_capture(&budget, captured, 0).unwrap(),
        Some(None)
    );
    assert_eq!(
        workspace.env_capture(&budget, captured, 1).unwrap(),
        Some(first)
    );
    assert_eq!(workspace.env_capture(&budget, captured, 2).unwrap(), None);

    let parent = workspace
        .env_bind_local(&budget, captured, 0, first, 11)
        .unwrap();
    let parent = workspace
        .env_bind_local(&budget, parent, u32::MAX, second, 12)
        .unwrap();
    let child = workspace
        .env_set_local_value(&budget, parent, 0, second)
        .unwrap();
    let child = workspace
        .env_set_capture_value(&budget, child, 0, second)
        .unwrap();

    assert_eq!(
        workspace.env_local(&budget, parent, 0).unwrap(),
        Some(first)
    );
    assert_eq!(
        workspace.env_local(&budget, parent, u32::MAX).unwrap(),
        Some(second)
    );
    assert_eq!(
        workspace.env_local(&budget, child, 0).unwrap(),
        Some(second)
    );
    assert_eq!(
        workspace.env_local_born(&budget, child, 0).unwrap(),
        Some(11)
    );
    assert_eq!(
        workspace.env_capture(&budget, parent, 0).unwrap(),
        Some(None)
    );
    assert_eq!(
        workspace.env_capture(&budget, child, 0).unwrap(),
        Some(second)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn environment_merge_has_exact_and_one_under_resource_boundaries() {
    let mut measured_case = env_merge_case();
    let measured = CompilerControl::new(CompilerProfile::default());
    let merged = measured_case
        .workspace
        .env_merge(&measured, measured_case.left, measured_case.right)
        .unwrap();
    assert_merged_environment(&measured_case, merged);
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, measured_case.workspace, Ok(())).unwrap();

    let mut exact_case = env_merge_case();
    let exact = limited(usage.work, usage.storage, 0);
    let merged = exact_case
        .workspace
        .env_merge(&exact, exact_case.left, exact_case.right)
        .unwrap();
    assert_merged_environment(&exact_case, merged);
    assert_eq!(exact.usage(), usage);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, exact_case.workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let mut case = env_merge_case();
        let envs = case.workspace.env_count();
        assert!(matches!(
            case.workspace.env_merge(&budget, case.left, case.right),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(case.workspace.env_count(), envs);
        assert_env_merge_parents(&case);
        let cleanup = CompilerControl::new(CompilerProfile::default());
        retire::finish(&cleanup, case.workspace, Ok(())).unwrap();
    }
}

#[test]
fn environment_merge_handles_every_abnormal_wrapper_boundary() {
    let mut success_case = env_merge_case();
    let success = PollBudget::new();
    success_case
        .workspace
        .env_merge(&success, success_case.left, success_case.right)
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, success_case.workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let mut case = env_merge_case();
            let envs = case.workspace.env_count();
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                case.workspace
                    .env_merge(&budget, case.left, case.right)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert_eq!(case.workspace.env_count(), envs);
            assert_env_merge_parents(&case);
            let cleanup = CompilerControl::new(CompilerProfile::default());
            retire::finish(&cleanup, case.workspace, Ok(())).unwrap();
        }
    }

    let mut success_case = env_merge_case();
    let success = AdmissionBudget::new(None);
    success_case
        .workspace
        .env_merge(&success, success_case.left, success_case.right)
        .unwrap();
    let admissions = success.seen.get();
    assert!(admissions > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, success_case.workspace, Ok(())).unwrap();

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let mut case = env_merge_case();
            let envs = case.workspace.env_count();
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || {
                case.workspace
                    .env_merge(&budget, case.left, case.right)
                    .map(|_| ())
            });
            assert_eq!(budget.seen.get(), target);
            assert_eq!(case.workspace.env_count(), envs);
            assert_env_merge_parents(&case);
            let cleanup = CompilerControl::new(CompilerProfile::default());
            retire::finish(&cleanup, case.workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn environment_merge_keeps_capture_alignment_left_birth_and_fast_paths() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let first = workspace
        .value_created(&budget, Site::new(module, Span::new(1, 2)), None)
        .unwrap();
    let second = workspace
        .value_created(&budget, Site::new(module, Span::new(2, 3)), None)
        .unwrap();

    let mut left_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut left_captures, first, None)
        .unwrap();
    workspace
        .push_capture(&budget, &mut left_captures, None, None)
        .unwrap();
    let left = workspace
        .env_from_capture_build(&budget, left_captures)
        .unwrap();
    let left = workspace
        .env_bind_local(&budget, left, 9, first, 41)
        .unwrap();

    let mut right_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut right_captures, second, None)
        .unwrap();
    let right = workspace
        .env_from_capture_build(&budget, right_captures)
        .unwrap();
    let right = workspace
        .env_bind_local(&budget, right, 9, second, 99)
        .unwrap();

    let before = (workspace.local_binding_count(), workspace.env_count());
    assert_eq!(workspace.env_merge(&budget, left, left).unwrap(), left);
    assert_eq!(
        (workspace.local_binding_count(), workspace.env_count()),
        before
    );
    assert_eq!(workspace.env_merge(&budget, None, right).unwrap(), right);

    let merged = workspace.env_merge(&budget, left, right).unwrap();
    assert_eq!(
        workspace.env_local_born(&budget, merged, 9).unwrap(),
        Some(41)
    );
    assert!(workspace.env_capture(&budget, merged, 0).unwrap().is_some());
    assert_eq!(
        workspace.env_capture(&budget, merged, 1).unwrap(),
        Some(None)
    );
    assert_eq!(workspace.env_capture(&budget, merged, 2).unwrap(), None);
    assert_eq!(
        workspace.env_capture(&budget, left, 0).unwrap(),
        Some(first)
    );
    assert_eq!(
        workspace.env_capture(&budget, right, 0).unwrap(),
        Some(second)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn every_point_environment_update_poll_preserves_the_parent_root() {
    fn fixture(
        budget: &dyn Budget,
    ) -> Result<(Workspace<'static>, EnvId, ValueId, ValueId), CompilerError> {
        let mut workspace = Workspace::new(budget)?;
        let module = ModuleId(world::STD_MODULES as u32);
        let first = workspace.value_created(budget, Site::new(module, Span::new(1, 2)), None)?;
        let second = workspace.value_created(budget, Site::new(module, Span::new(2, 3)), None)?;
        let env = workspace.env_bind_local(budget, None, 7, first, 1)?;
        Ok((workspace, env, first, second))
    }

    let budget = PollBudget::new();
    let (mut workspace, env, _, second) = fixture(&budget).unwrap();
    budget.reset(None);
    workspace
        .env_set_local_value(&budget, env, 7, second)
        .unwrap();
    let polls = budget.polls.get();
    assert!(polls > 1);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let (mut workspace, env, first, second) = fixture(&budget).unwrap();
            let state = (
                workspace.local_binding_count(),
                workspace.env_count(),
                workspace.env_capacities(),
            );
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_set_local_value(&budget, env, 7, second)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert_eq!(
                (
                    workspace.local_binding_count(),
                    workspace.env_count(),
                    workspace.env_capacities(),
                ),
                state
            );
            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(workspace.env_local(&inspect, env, 7).unwrap(), Some(first));
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn every_capture_callable_update_poll_preserves_the_parent_root() {
    fn fixture(
        budget: &dyn Budget,
    ) -> Result<(Workspace<'static>, EnvId, CallableValueId, CallableValueId), CompilerError> {
        let mut workspace = Workspace::new(budget)?;
        let original = workspace.callable_single(budget, CallableTarget::Named(FnId(0)))?;
        let replacement =
            workspace.callable_single(budget, CallableTarget::Builtin(BuiltinId(0)))?;
        let mut captures = workspace.begin_captures(budget)?;
        workspace.push_capture(budget, &mut captures, None, original)?;
        let env = workspace.env_from_capture_build(budget, captures)?;
        Ok((workspace, env, original, replacement))
    }

    let budget = PollBudget::new();
    let (mut workspace, env, original, replacement) = fixture(&budget).unwrap();
    budget.reset(None);
    let updated = workspace
        .env_set_capture_callable(&budget, env, 0, replacement)
        .unwrap();
    let polls = budget.polls.get();
    assert!(polls > 1);
    assert_eq!(
        workspace.env_capture_callable(&budget, env, 0).unwrap(),
        Some(original)
    );
    assert_eq!(
        workspace.env_capture_callable(&budget, updated, 0).unwrap(),
        Some(replacement)
    );
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let (mut workspace, env, original, replacement) = fixture(&budget).unwrap();
            let state = (
                workspace.local_binding_count(),
                workspace.env_count(),
                workspace.env_capacities(),
            );
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_set_capture_callable(&budget, env, 0, replacement)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert_eq!(
                (
                    workspace.local_binding_count(),
                    workspace.env_count(),
                    workspace.env_capacities(),
                ),
                state
            );
            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(
                workspace.env_capture_callable(&inspect, env, 0).unwrap(),
                Some(original)
            );
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}
