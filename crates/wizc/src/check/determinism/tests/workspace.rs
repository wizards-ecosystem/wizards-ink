use super::*;

fn staged_outputs(budget: &dyn Budget, count: usize) -> Result<Outputs, CompilerError> {
    let mut outputs = Outputs::new(budget, count)?;
    let result = (|| {
        for index in 0..count {
            budget.work(1)?;
            let module = ModuleId(
                u32::try_from(world::STD_MODULES + index).map_err(|_| budget.overflow_error())?,
            );
            let diagnostic = retire::diagnostic(
                budget,
                Severity::Error,
                "determinism-test",
                Span::new(index as u32, index as u32 + 1),
                format_args!("module {index}"),
            )?;
            outputs.push(budget, module, diagnostic)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(outputs),
        Err(error) => Err(outputs.reject(budget, error)),
    }
}

fn empty_tables(count: usize) -> Vec<ModuleTables> {
    (0..count).map(|_| ModuleTables::default()).collect()
}

fn storage_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
    let int = Ty::Int;
    let boolean = Ty::Bool;
    let mut workspace = Workspace::new(budget)?;
    let result = (|| {
        let module = ModuleId(world::STD_MODULES as u32);
        let scope = Site::new(module, Span::new(0, 100));
        let first_site = Site::new(module, Span::new(10, 11));
        let second_site = Site::new(module, Span::new(20, 21));
        let path =
            workspace.path_prepend(budget, Projection::Element(IndexKey::Str("alpha")), None)?;
        let first = workspace.value_created(budget, first_site, None)?;
        let mut second = workspace.begin_value();
        workspace.value_push_external(budget, &mut second, second_site, path)?;
        let second = workspace.finish_value_build(budget, second)?;
        let merged = workspace.value_merge(budget, first, second)?;
        let unknown = workspace.value_with_unknown_path(budget, path)?;

        let named = workspace.callable_single(budget, CallableTarget::Named(FnId(0)))?;
        let builtin = workspace.callable_single(budget, CallableTarget::Builtin(BuiltinId(0)))?;
        let callable = workspace.callable_merge(budget, named, builtin)?;
        let mut captures = BindingBatch::new(budget)?;
        captures.push_capture(budget, merged, callable)?;
        captures.push_capture(budget, unknown, named)?;
        let env = workspace.env_from_capture_build(budget, captures)?;
        let left = workspace.env_bind_local(budget, env, 7, merged, 1)?;
        let right = workspace.env_bind_local(budget, env, 7, unknown, 2)?;
        let env = workspace.env_merge(budget, left, right)?;
        assert!(workspace.env_local(budget, env, 7)?.flatten().is_some());
        let updates = local_updates(budget, &[(8, merged, 3), (7, merged, 4), (8, unknown, 5)])?;
        let env = workspace.env_bind_local_updates(budget, env, updates)?;
        assert_eq!(workspace.env_local(budget, env, 7)?, Some(merged));
        assert_eq!(workspace.env_local(budget, env, 8)?, Some(unknown));

        let mut entries = None;
        entries = workspace.map_push(
            budget,
            entries,
            IndexKey::Str("alpha"),
            Some(TypeRef::Borrowed(&int)),
            merged,
        )?;
        let nested = workspace.map_push(
            budget,
            None,
            IndexKey::Str("nested"),
            Some(TypeRef::Borrowed(&boolean)),
            unknown,
        )?;
        entries = workspace.map_push(
            budget,
            entries,
            IndexKey::Str("beta"),
            Some(TypeRef::Borrowed(&boolean)),
            unknown,
        )?;
        let (nested_key, _, _, nested_parent) = workspace.map_entry(nested).unwrap();
        assert!(matches!(
            (nested_key, nested_parent),
            (IndexKey::Str("nested"), None)
        ));
        let (second_key, _, _, first) = workspace.map_entry(entries).unwrap();
        let (first_key, _, _, end) = workspace.map_entry(first).unwrap();
        assert!(matches!(second_key, IndexKey::Str("beta")));
        assert!(matches!((first_key, end), (IndexKey::Str("alpha"), None)));

        let mut facts = workspace.facts_start(module, scope, ast::ExprId(0));
        let first_task = TaskOwner::Spawn {
            site: first_site,
            context: None,
        };
        workspace.fact_driver(budget, &mut facts, first_task, first_site)?;
        workspace.fact_driver(
            budget,
            &mut facts,
            TaskOwner::SpawnMany {
                site: second_site,
                of: Some(LoopAt {
                    body: scope,
                    context: None,
                }),
                activation: None,
                context: None,
            },
            second_site,
        )?;
        workspace.fact_channel(
            budget,
            &mut facts,
            merged,
            first_task,
            first_site,
            ChannelRole::Send,
        )?;
        workspace.fact_channel(
            budget,
            &mut facts,
            merged,
            TaskOwner::Spawn {
                site: second_site,
                context: None,
            },
            second_site,
            ChannelRole::Send,
        )?;
        workspace.fact_unknown(budget, &mut facts, UnknownKind::Cleanup, second_site)?;
        assert_eq!(facts.drivers.len, 2);
        assert_eq!(facts.channels.len, 2);
        assert_eq!(facts.unknown.len, 1);

        let formula = workspace.emit_canonical_formula(budget, false, &[1, 2])?;
        assert_eq!(workspace.formula_params(workspace.formula(formula)), [1, 2]);
        Ok(())
    })();
    retire::finish(budget, workspace, result)
}

#[test]
fn outputs_admit_the_shell_and_every_module_slot_before_construction() {
    const ADMISSIONS: [u64; 7] = [2, 5, 1, 5, 1, 5, 1];

    let success = AdmissionBudget::new(None);
    let outputs = Outputs::new(&success, 3).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);
    let error = outputs.reject(&success, CompilerError::Invalidated);
    assert!(matches!(error, CompilerError::Invalidated));

    for target in 1..=ADMISSIONS.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || Outputs::new(&budget, 3).map(|_| ()));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &ADMISSIONS[..target]);
        }
    }
}

#[test]
fn outputs_handle_every_fixed_construction_poll() {
    const CONSTRUCTION_POLLS: usize = 8;

    let success = PollBudget::new();
    let outputs = Outputs::new(&success, 3).unwrap();
    assert_eq!(success.polls.get(), CONSTRUCTION_POLLS);
    let error = outputs.reject(&success, CompilerError::Invalidated);
    assert!(matches!(error, CompilerError::Invalidated));

    for target in 1..=CONSTRUCTION_POLLS {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || Outputs::new(&budget, 3).map(|_| ()));
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
        }
    }
}

#[test]
fn every_two_module_publication_poll_is_atomic_on_abnormal_exit() {
    const PUBLICATION_POLLS: usize = 3;

    let success = PollBudget::new();
    let outputs = staged_outputs(&success, 2).unwrap();
    let mut tables = empty_tables(2);
    let storage = table_storage(2);
    success.reset(None);
    outputs.publish(&success, &mut tables, &storage).unwrap();
    assert_eq!(success.polls.get(), PUBLICATION_POLLS);
    assert!(tables.iter().all(|table| table.diagnostics.len() == 1));
    assert!(
        storage
            .iter()
            .all(|storage| storage.diagnostic_capacity() == 4)
    );

    for target in 1..=PUBLICATION_POLLS {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let outputs = staged_outputs(&budget, 2).unwrap();
            let mut tables = empty_tables(2);
            let storage = table_storage(2);
            budget.reset(Some((target, stop)));
            assert_stop(stop, || outputs.publish(&budget, &mut tables, &storage));
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
            assert!(
                storage
                    .iter()
                    .all(|storage| storage.diagnostic_capacity() == 0)
            );
        }
    }
}

#[test]
fn every_representative_flat_owner_is_admitted_before_abnormal_exit() {
    let success = AdmissionBudget::new(None);
    storage_fixture(&success).unwrap();
    let admissions = success.admitted.borrow().clone();
    assert!(admissions.len() > 40);
    assert!(admissions.iter().all(|work| *work > 0));
    assert_eq!(admissions[0], EMPTY_WORKSPACE_RETIREMENT);

    for target in 1..=admissions.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || storage_fixture(&budget));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &admissions[..target]);
        }
    }
}

#[test]
fn every_representative_workspace_poll_handles_abnormal_exit() {
    let success = PollBudget::new();
    storage_fixture(&success).unwrap();
    let polls = success.polls.get();
    assert!(polls > 40);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || storage_fixture(&budget));
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
        }
    }
}
