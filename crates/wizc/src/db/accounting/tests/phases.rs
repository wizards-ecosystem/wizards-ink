use super::*;

#[test]
fn phase_accounts_are_bound_to_one_ledger_and_retire_on_completion() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let role = fixture.role(AnalysisPurpose::Check);
    let first_control = generous_control();
    let mut first = Ledger::new(first_control.clone());
    let account = first.begin(role, graph.lex.key()).unwrap();
    let second_control = generous_control();
    let mut second = Ledger::new(second_control.clone());
    assert_eq!(
        second.precharge(&account, graph.lex.exclusive),
        Err(CompilerError::Invalidated)
    );
    first.precharge(&account, graph.lex.exclusive).unwrap();
    first.admit(role, Arc::clone(&graph.lex)).unwrap();
    assert_eq!(
        first.precharge(&account, usage(1, 8)),
        Err(CompilerError::Invalidated)
    );
}

#[test]
fn active_and_completed_phases_cannot_begin_again() {
    for complete in [false, true] {
        let fixture = Fixture::new();
        let control = generous_control();
        let mut ledger = Ledger::new(control);
        let role = fixture.role(AnalysisPurpose::Check);
        let graph = graph(&fixture);
        let account = ledger.begin(role, graph.lex.key()).unwrap();
        if complete {
            ledger.precharge(&account, graph.lex.exclusive).unwrap();
            ledger.admit(role, Arc::clone(&graph.lex)).unwrap();
        }
        assert_eq!(
            ledger.begin(role, graph.lex.key()).err(),
            Some(CompilerError::Invalidated)
        );
    }
}

#[test]
fn stopped_ledger_returns_its_sticky_reason() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let role = fixture.role(AnalysisPurpose::Check);
    let graph = graph(&fixture);
    ledger.admit(role, Arc::clone(&graph.lex)).unwrap();
    assert!(control.cancel_handle().cancel());
    assert_eq!(
        ledger.lookup(role, graph.lex.key()).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ledger.begin(role, graph.parse.key()).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ledger.admit(role, Arc::clone(&graph.parse)).err(),
        Some(CompilerError::Cancelled)
    );
}

#[test]
fn canonical_phase_usage_reads_the_live_entry_and_refuses_invalid_accounts() {
    for invalid in 0..4 {
        let fixture = Fixture::new();
        let graph = graph(&fixture);
        let control = generous_control();
        let mut ledger = Ledger::new(control.clone());
        let mut account = ledger
            .begin(fixture.role(AnalysisPurpose::Check), graph.lex.key())
            .unwrap();
        assert_eq!(
            ledger.charged_with(&control, &account).unwrap(),
            CompilerUsage::default()
        );
        ledger.precharge(&account, usage(2, 16)).unwrap();
        ledger.precharge(&account, usage(3, 24)).unwrap();
        assert_eq!(
            ledger.charged_with(&control, &account).unwrap(),
            usage(5, 40)
        );
        let before = control.usage();
        let charged = ledger.entries[0].charged;
        match invalid {
            0 => account.brand = Arc::new(()),
            1 => account.index = usize::MAX,
            2 => ledger.entries[0].begun = false,
            3 => {
                ledger.entries[0].completed = Some(graph.lex);
            }
            _ => unreachable!(),
        }
        assert_eq!(
            ledger.charged_with(&control, &account),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(
            ledger.charged_with(&control, &account),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(ledger.entries[0].charged, charged);
        assert_eq!(control.usage(), before);
    }
}

#[test]
fn canonical_phase_snapshot_preserves_usage_on_error_cancellation_and_panic() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let account = ledger
        .begin(fixture.role(AnalysisPurpose::Check), graph.lex.key())
        .unwrap();
    ledger.precharge(&account, usage(5, 40)).unwrap();
    let cancelled = ProbeBudget::new(generous_control(), Fault::CancelBeforePoll(1));
    assert_eq!(
        ledger.charged_with(&cancelled, &account),
        Err(CompilerError::Cancelled)
    );
    let refused = self::control(0, 0);
    let error = refused.work(1).unwrap_err();
    assert_eq!(ledger.charged_with(&refused, &account), Err(error));
    let panicking = ProbeBudget::new(generous_control(), Fault::None)
        .watching(|| panic!("injected snapshot poll panic"));
    assert!(
        catch_unwind(AssertUnwindSafe(
            || ledger.charged_with(&panicking, &account)
        ))
        .is_err()
    );
    assert_eq!(
        ledger.charged_with(&control, &account).unwrap(),
        usage(5, 40)
    );
}

#[test]
fn scalar_phase_admissions_match_full_usage_and_abnormal_commit_boundaries() {
    for amount in [0, 7] {
        for storage in [false, true] {
            for invalid in 0..5 {
                for fault in [
                    Fault::None,
                    Fault::CancelBeforePoll(1),
                    Fault::PanicAfterCharge(1),
                ] {
                    let fixture = Fixture::new();
                    let graph = graph(&fixture);
                    let role = fixture.role(AnalysisPurpose::Check);
                    let mut scalar = Ledger::new(generous_control());
                    let mut full = Ledger::new(generous_control());
                    let mut scalar_account = scalar.begin(role, graph.lex.key()).unwrap();
                    let mut full_account = full.begin(role, graph.lex.key()).unwrap();
                    for (ledger, account) in [
                        (&mut scalar, &mut scalar_account),
                        (&mut full, &mut full_account),
                    ] {
                        match invalid {
                            0 => {}
                            1 => account.brand = Arc::new(()),
                            2 => account.index = usize::MAX,
                            3 => ledger.entries[0].begun = false,
                            4 => ledger.entries[0].completed = Some(Arc::clone(&graph.lex)),
                            _ => unreachable!(),
                        }
                    }
                    let scalar_budget = ProbeBudget::new(generous_control(), fault);
                    let full_budget = ProbeBudget::new(generous_control(), fault);
                    let left = catch_unwind(AssertUnwindSafe(|| {
                        if storage {
                            scalar.precharge_storage_with(&scalar_budget, &scalar_account, amount)
                        } else {
                            scalar.precharge_work_with(&scalar_budget, &scalar_account, amount)
                        }
                    }));
                    let right = catch_unwind(AssertUnwindSafe(|| {
                        full.precharge_with(
                            &full_budget,
                            &full_account,
                            if storage {
                                usage(0, amount)
                            } else {
                                usage(amount, 0)
                            },
                        )
                    }));
                    match (left, right) {
                        (Ok(left), Ok(right)) => assert_eq!(left, right),
                        (Err(_), Err(_)) => {}
                        _ => panic!("scalar and full admissions disagree"),
                    }
                    assert_eq!(scalar.entries[0].charged, full.entries[0].charged);
                    assert_eq!(scalar_budget.control.usage(), full_budget.control.usage());
                    assert_eq!(
                        *scalar_budget.charged.borrow(),
                        *full_budget.charged.borrow()
                    );
                    assert_eq!(scalar_budget.polls.get(), full_budget.polls.get());
                }
            }
        }
    }
}

#[test]
fn scalar_phase_admissions_preserve_exact_limits_and_overflow() {
    for storage in [false, true] {
        for limit in [6, 7] {
            let fixture = Fixture::new();
            let graph = graph(&fixture);
            let role = fixture.role(AnalysisPurpose::Check);
            let mut scalar = Ledger::new(generous_control());
            let mut full = Ledger::new(generous_control());
            let scalar_account = scalar.begin(role, graph.lex.key()).unwrap();
            let full_account = full.begin(role, graph.lex.key()).unwrap();
            let scalar_budget = if storage {
                control(100, limit)
            } else {
                control(limit, 100)
            };
            let full_budget = if storage {
                control(100, limit)
            } else {
                control(limit, 100)
            };
            let left = if storage {
                scalar.precharge_storage_with(&scalar_budget, &scalar_account, 7)
            } else {
                scalar.precharge_work_with(&scalar_budget, &scalar_account, 7)
            };
            let right = full.precharge_with(
                &full_budget,
                &full_account,
                if storage { usage(0, 7) } else { usage(7, 0) },
            );
            assert_eq!(left, right);
            assert_eq!(left.is_ok(), limit == 7);
            assert_eq!(scalar.entries[0].charged, full.entries[0].charged);
            assert_eq!(scalar_budget.usage(), full_budget.usage());
        }
        let fixture = Fixture::new();
        let graph = graph(&fixture);
        let role = fixture.role(AnalysisPurpose::Check);
        let mut scalar = Ledger::new(generous_control());
        let mut full = Ledger::new(generous_control());
        let scalar_account = scalar.begin(role, graph.lex.key()).unwrap();
        let full_account = full.begin(role, graph.lex.key()).unwrap();
        let prior = if storage {
            usage(0, u64::MAX)
        } else {
            usage(u64::MAX, 0)
        };
        scalar.entries[0].charged = prior;
        full.entries[0].charged = prior;
        let scalar_budget = generous_control();
        let full_budget = generous_control();
        let left = if storage {
            scalar.precharge_storage_with(&scalar_budget, &scalar_account, 1)
        } else {
            scalar.precharge_work_with(&scalar_budget, &scalar_account, 1)
        };
        let right = full.precharge_with(
            &full_budget,
            &full_account,
            if storage { usage(0, 1) } else { usage(1, 0) },
        );
        assert_eq!(left, right);
        assert!(left.is_err());
        assert_eq!(scalar.entries[0].charged, prior);
        assert_eq!(full.entries[0].charged, prior);
        assert_eq!(scalar_budget.usage(), full_budget.usage());
    }
}
