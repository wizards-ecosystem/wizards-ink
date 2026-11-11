use crate::compiler_control::materialize::doubles::sampled_stops;
use super::*;

#[test]
fn closure_body_publication_is_total_and_rejects_partial_metadata() {
    let expr = ExprId(7);

    let structural = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        is_published_closure_body(&structural, &ModuleTables::default(), expr),
        Ok(false)
    );
    structural.try_publish().unwrap();

    let mut published = ModuleTables::default();
    published
        .bodies
        .insert(expr, crate::check::BodyInfo::default());
    published.closures.insert(
        expr,
        crate::check::ClosureInfo {
            escaping: false,
            captures: Vec::new(),
            capture_cells: HashSet::new(),
        },
    );
    let valid = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        is_published_closure_body(&valid, &published, expr),
        Ok(true)
    );
    valid.try_publish().unwrap();

    for tables in [
        ModuleTables {
            bodies: HashMap::from([(expr, crate::check::BodyInfo::default())]),
            ..ModuleTables::default()
        },
        ModuleTables {
            closures: HashMap::from([(
                expr,
                crate::check::ClosureInfo {
                    escaping: false,
                    captures: Vec::new(),
                    capture_cells: HashSet::new(),
                },
            )]),
            ..ModuleTables::default()
        },
    ] {
        let invalid = CompilerControl::new(CompilerProfile::default());
        assert_eq!(
            is_published_closure_body(&invalid, &tables, expr),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(invalid.poll(), Err(CompilerError::Invalidated));
        assert_eq!(invalid.try_publish(), Err(CompilerError::Invalidated));
    }
}

#[test]
fn controlled_entry_has_exact_work_and_storage_boundaries() {
    fn run(
        budget: &dyn Budget,
        tables: &mut [ModuleTables],
        storage: &[TableStorage],
    ) -> Result<()> {
        let world = World::new();
        let ast = ast::Module::default();
        let modules = [(String::from("empty"), &ast)];
        check(budget, &world, &modules, tables, storage, None)
    }

    let measured = CompilerControl::new(CompilerProfile::default());
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    run(&measured, &mut tables, &storage).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.diagnostics, 0);

    let exact = limited(usage.work, usage.storage, 0);
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    run(&exact, &mut tables, &storage).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let mut tables = [ModuleTables::default()];
        let before = LinearSnapshot::of(&tables[0]);
        let storage = [TableStorage::default()];
        assert!(matches!(
            run(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(LinearSnapshot::of(&tables[0]), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn plan_maps_charge_each_hash_at_the_full_key_width() {
    fn usage<K: storage::PlanKey>(key: K) -> CompilerUsage {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut map = PlanMap::new(&budget).unwrap();
        map.set(&budget, key, empty_drop_list(&budget).unwrap())
            .unwrap();
        retire::finish(&budget, map, Ok(())).unwrap();
        budget.usage()
    }

    let expr = usage(ExprId(1));
    let span = usage(Span::new(1, 2));
    assert_eq!(span.work, expr.work + 8);
    assert_eq!(span.storage, expr.storage);
    assert_eq!(span.diagnostics, expr.diagnostics);
}

#[test]
fn staged_analysis_has_exact_and_one_under_resource_boundaries() {
    let measured = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    run_fixture(&measured, &mut tables, &storage).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.diagnostics, 2);
    assert_published(&tables);

    let exact = limited(usage.work, usage.storage, usage.diagnostics);
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    run_fixture(&exact, &mut tables, &storage).unwrap();
    assert_eq!(exact.usage(), usage);
    assert_published(&tables);

    let refusals = [
        limited(usage.work - 1, usage.storage, usage.diagnostics),
        limited(usage.work, usage.storage - 1, usage.diagnostics),
        limited(usage.work, usage.storage, usage.diagnostics - 1),
    ];
    for budget in refusals {
        let mut tables = fixture_tables(2);
        let before = snapshots(&tables);
        let storage = fixture_storage(2);
        assert!(matches!(
            run_fixture(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn nested_body_and_map_publication_has_exact_atomic_boundaries() {
    let measured = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(2);
    add_nested_body_targets(&mut tables);
    let storage = fixture_storage(2);
    run_nested_fixture(&measured, &mut tables, &storage).unwrap();
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: NESTED_FIXTURE_WORK,
            storage: NESTED_FIXTURE_STORAGE,
            diagnostics: NESTED_FIXTURE_DIAGNOSTICS,
            ..CompilerUsage::default()
        }
    );
    assert_nested_published(&tables);

    let exact = limited(
        NESTED_FIXTURE_WORK,
        NESTED_FIXTURE_STORAGE,
        NESTED_FIXTURE_DIAGNOSTICS,
    );
    let mut tables = fixture_tables(2);
    add_nested_body_targets(&mut tables);
    let storage = fixture_storage(2);
    run_nested_fixture(&exact, &mut tables, &storage).unwrap();
    assert_eq!(exact.usage(), usage);
    assert_nested_published(&tables);

    for budget in [
        limited(
            NESTED_FIXTURE_WORK - 1,
            NESTED_FIXTURE_STORAGE,
            NESTED_FIXTURE_DIAGNOSTICS,
        ),
        limited(
            NESTED_FIXTURE_WORK,
            NESTED_FIXTURE_STORAGE - 1,
            NESTED_FIXTURE_DIAGNOSTICS,
        ),
        limited(
            NESTED_FIXTURE_WORK,
            NESTED_FIXTURE_STORAGE,
            NESTED_FIXTURE_DIAGNOSTICS - 1,
        ),
    ] {
        let mut tables = fixture_tables(2);
        add_nested_body_targets(&mut tables);
        let before = snapshots(&tables);
        let storage = fixture_storage(2);
        assert!(matches!(
            run_nested_fixture(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn initially_cancelled_analysis_does_not_publish_or_claim_storage() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    let mut tables = fixture_tables(2);
    let before = snapshots(&tables);
    let storage = fixture_storage(2);
    assert!(matches!(
        run_fixture(&budget, &mut tables, &storage),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(budget.usage(), CompilerUsage::default());
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn every_staged_owner_is_admitted_before_error_cancellation_or_panic() {
    let success = AdmissionBudget::new(None);
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    run_fixture(&success, &mut tables, &storage).unwrap();
    let admissions = success.admitted.borrow().clone();
    assert!(admissions.len() > 20);
    assert!(admissions.iter().all(|work| *work > 0));
    assert_published(&tables);

    for target in sampled_stops(admissions.len()) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut tables = fixture_tables(2);
            let before = snapshots(&tables);
            let storage = fixture_storage(2);
            assert_injected_stop(stop, || run_fixture(&budget, &mut tables, &storage));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(snapshots(&tables), before);
            assert_storage_settled(&storage, 0);
        }
    }
}

#[test]
fn every_walker_and_merge_owner_is_admitted_before_abnormal_exit() {
    let (ast, body) = mixed_shape(10);
    let success = AdmissionBudget::new(None);
    let mut tables = fixture_tables(1);
    let storage = fixture_storage(1);
    run_walker_and_merge_fixture(&success, &ast, body, &mut tables, &storage).unwrap();
    let admissions = success.admitted.borrow().clone();
    assert!(admissions.len() > 100);
    assert!(admissions.iter().all(|work| *work > 0));

    for target in sampled_stops(admissions.len()) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut tables = fixture_tables(1);
            let before = snapshots(&tables);
            let storage = fixture_storage(1);
            assert_injected_stop(stop, || {
                run_walker_and_merge_fixture(&budget, &ast, body, &mut tables, &storage)
            });
            assert_eq!(budget.seen.get(), target);
            assert_eq!(snapshots(&tables), before);
            assert_storage_settled(&storage, 0);
        }
    }
}

#[test]
fn terminal_publication_stop_is_atomic_across_all_modules() {
    let measured = PollBudget::new();
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    let output = staged_outputs(&measured, 2).unwrap();
    measured.reset();
    publish(&measured, &mut tables, &storage, output).unwrap();
    let terminal_poll = measured.polls.get();
    assert!(terminal_poll > 1);
    assert_published(&tables);

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let mut tables = fixture_tables(2);
        let before = snapshots(&tables);
        let storage = fixture_storage(2);
        let output = staged_outputs(&budget, 2).unwrap();
        budget.stop_at(terminal_poll, stop);
        assert_injected_stop(stop, || publish(&budget, &mut tables, &storage, output));
        assert_eq!(budget.polls.get(), terminal_poll);
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);

        let retry = CompilerControl::new(CompilerProfile::default());
        run_fixture(&retry, &mut tables, &storage).unwrap();
        assert_published(&tables);
        assert_storage_settled(&storage, 4);
    }
}

#[test]
fn malformed_publication_lengths_leave_every_table_unchanged() {
    for (table_count, storage_count, output_count) in [(2, 2, 1), (2, 1, 2)] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut tables = fixture_tables(table_count);
        let before = snapshots(&tables);
        let storage = fixture_storage(storage_count);
        let output = staged_outputs(&budget, output_count).unwrap();
        assert!(matches!(
            publish(&budget, &mut tables, &storage, output),
            Err(CompilerError::Invalidated)
        ));
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn duplicate_body_patch_is_rejected_before_any_publication() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(1);
    let before = snapshots(&tables);
    let storage = fixture_storage(1);
    let mut output = staged_outputs(&budget, 1).unwrap();
    output[0].temps.start_body(&budget, body_key(0)).unwrap();
    assert!(matches!(
        publish(&budget, &mut tables, &storage, output),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn late_module_conflict_keeps_prepared_earlier_modules_unpublished() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(2);
    tables[1].linear_temps.insert(temp_key(1), 999);
    let before = snapshots(&tables);
    let storage = fixture_storage(2);
    let output = staged_outputs(&budget, 2).unwrap();
    assert!(matches!(
        publish(&budget, &mut tables, &storage, output),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn late_merge_cancellation_keeps_all_module_tables_unpublished() {
    let ty = Ty::Int;
    let measured = PollBudget::new();
    let (left, right) = merge_states(&measured, &ty, 64).unwrap();
    measured.reset();
    let merged = merge(&measured, left, right).unwrap();
    let terminal_merge_poll = measured.polls.get();
    assert!(terminal_merge_poll > 1);
    merged.finish(&measured).unwrap();

    let budget = PollBudget::new();
    let mut tables = fixture_tables(2);
    let before = snapshots(&tables);
    let storage = fixture_storage(2);
    let output = staged_outputs(&budget, 2).unwrap();
    let (left, right) = merge_states(&budget, &ty, 64).unwrap();
    budget.stop_at(terminal_merge_poll, InjectedStop::Cancel);
    let result = (|| {
        let merged = merge(&budget, left, right)?;
        merged.finish(&budget)?;
        publish(&budget, &mut tables, &storage, output)
    })();
    assert!(matches!(result, Err(CompilerError::Cancelled)));
    assert_eq!(budget.polls.get(), terminal_merge_poll);
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}
