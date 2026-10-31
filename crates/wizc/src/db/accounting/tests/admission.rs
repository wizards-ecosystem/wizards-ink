use super::*;

fn begin_usage() -> CompilerUsage {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    ledger
        .begin(
            fixture.role(AnalysisPurpose::Check),
            PhaseKey::Lex(fixture.source("main.wzi", "")),
        )
        .unwrap();
    control.usage()
}

fn admission_boundaries() -> (usize, usize) {
    let fixture = Fixture::new();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    ledger
        .admit_with(
            &budget,
            fixture.role(AnalysisPurpose::Check),
            Arc::clone(&graph(&fixture).analyze),
        )
        .unwrap();
    (budget.charges.get(), budget.polls.get())
}

fn begin_boundaries() -> (usize, usize) {
    let fixture = Fixture::new();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    begin_with_budget(
        &mut ledger,
        &budget,
        fixture.role(AnalysisPurpose::Check),
        PhaseKey::Lex(fixture.source("main.wzi", "")),
    )
    .unwrap();
    (budget.charges.get(), budget.polls.get())
}

#[test]
fn fixed_phase_topologies_accept_only_their_named_children() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    for node in graph.nodes() {
        validate_node(&generous_control(), node).unwrap();
    }

    let other_lex = fixture.phase(
        PhaseKey::Lex(fixture.source("other.wzi", "")),
        graph.lex.value.clone(),
        graph.lex.exclusive,
        PhaseDependencies::Lex,
    );
    let invalid = [
        with_dependencies(&fixture, &graph.parse, PhaseDependencies::Lex),
        with_dependencies(
            &fixture,
            &graph.parse,
            PhaseDependencies::Parse {
                lex: Arc::clone(&graph.parse),
            },
        ),
        with_dependencies(
            &fixture,
            &graph.parse,
            PhaseDependencies::Parse { lex: other_lex },
        ),
        fixture.phase(
            graph.lex.key(),
            graph.parse.value.clone(),
            graph.lex.exclusive,
            PhaseDependencies::Lex,
        ),
    ];
    for node in invalid {
        assert_eq!(
            validate_node(&generous_control(), &node),
            Err(CompilerError::Invalidated)
        );
    }
}

#[test]
fn admission_commits_the_complete_graph_child_first_with_nested_indexes() {
    let fixture = Fixture::new();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    let role = fixture.role(AnalysisPurpose::Check);
    let graph = graph(&fixture);
    let retained = ledger
        .admit_with(&budget, role, Arc::clone(&graph.analyze))
        .unwrap();
    assert!(Arc::ptr_eq(&retained, &graph.analyze));
    assert_eq!(ledger.entries.len(), MAX_PHASE_NODES);
    for (entry, expected) in ledger.entries.iter().zip(graph.nodes()) {
        assert!(!entry.begun);
        assert_eq!(entry.charged, expected.exclusive);
        assert!(Arc::ptr_eq(entry.completed.as_ref().unwrap(), expected));
    }
    assert_eq!(ledger.roles.len(), 1);
    let phases = &ledger.roles[&role];
    let mut indexed: Vec<_> = phases
        .phases
        .iter()
        .map(|(key, index)| (key.kind(), *index))
        .collect();
    indexed.sort_by_key(|entry| entry.1);
    assert_eq!(
        indexed,
        vec![
            (PhaseKind::Lex, 0),
            (PhaseKind::Parse, 1),
            (PhaseKind::Lower, 2),
            (PhaseKind::Analyze, 3),
        ]
    );
    let aggregate = graph.exclusive();
    assert_eq!(
        budget
            .charged
            .borrow()
            .iter()
            .filter(|charge| **charge == aggregate)
            .count(),
        1
    );
}

#[test]
fn cold_warm_and_mixed_billing_is_exact_and_repeatable() {
    let usages = SCHEDULES.map(schedule_usage);
    assert_eq!(usages, SCHEDULES.map(schedule_usage));
    assert_eq!(usages[0].storage, usages[1].storage);
    assert_eq!(usages[1].storage, usages[2].storage);
    assert!(usages.iter().all(|usage| usage.work > 17));
    assert!(usages.iter().all(|usage| usage.storage > 136));
}

#[test]
fn ledger_bills_are_independent_of_source_length() {
    let mut bills = Vec::new();
    for source_text in ["", &"w".repeat(4_096)] {
        let fixture = Fixture::new();
        let control = generous_control();
        let mut ledger = Ledger::new(control.clone());
        let role = fixture.role(AnalysisPurpose::Speculation {
            selection: text("one"),
        });
        let graph = graph_of(&fixture, "main.wzi", source_text);
        ledger.admit(role, Arc::clone(&graph.analyze)).unwrap();
        ledger.admit(role, Arc::clone(&graph.analyze)).unwrap();
        assert!(ledger.lookup(role, graph.lex.key()).unwrap().is_some());
        ledger
            .begin(fixture.role(AnalysisPurpose::Check), graph.lex.key())
            .unwrap();
        bills.push(control.usage());
    }
    assert_eq!(bills[0], bills[1]);
}

#[test]
fn admission_refuses_exact_one_under_without_partial_state() {
    let expected = schedule_usage(Schedule::Warm);
    for (work, storage) in [
        (expected.work, expected.storage),
        (expected.work - 1, expected.storage),
        (expected.work, expected.storage - 1),
    ] {
        let fixture = Fixture::new();
        let role = fixture.role(AnalysisPurpose::Check);
        let graph = graph(&fixture);
        let control = control(work, storage);
        let mut ledger = Ledger::new(control.clone());
        let before = snapshot(&ledger);
        let result = ledger.admit(role, Arc::clone(&graph.analyze));
        if (work, storage) == (expected.work, expected.storage) {
            result.unwrap();
            assert_ne!(snapshot(&ledger), before);
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(snapshot(&ledger), before);
            assert_eq!(control.stop_reason(), Some(error.clone()));
            assert_eq!(ledger.lookup(role, graph.lex.key()).err().unwrap(), error);
        }
    }
}

#[test]
fn begin_insertion_refuses_exact_one_under_without_partial_state() {
    let expected = begin_usage();
    for (work, storage) in [
        (expected.work, expected.storage),
        (expected.work - 1, expected.storage),
        (expected.work, expected.storage - 1),
    ] {
        let fixture = Fixture::new();
        let role = fixture.role(AnalysisPurpose::Check);
        let key = PhaseKey::Lex(fixture.source("main.wzi", ""));
        let control = control(work, storage);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        let result = ledger.begin(role, key);
        if (work, storage) == (expected.work, expected.storage) {
            result.unwrap();
            assert_ne!(snapshot(&ledger), before);
        } else {
            assert!(matches!(
                result.err().unwrap(),
                CompilerError::BudgetExceeded { .. }
            ));
            assert_eq!(snapshot(&ledger), before);
        }
    }
}

#[test]
fn invalid_topology_child_key_and_repeated_identity_leave_a_valid_prefix_whole() {
    for invalid in 0..4 {
        let fixture = Fixture::new();
        let control = generous_control();
        let mut ledger = Ledger::new(control);
        let role = fixture.role(AnalysisPurpose::Check);
        let graph = graph(&fixture);
        ledger.admit(role, Arc::clone(&graph.lex)).unwrap();
        let before = snapshot(&ledger);

        let parse = match invalid {
            0 => with_dependencies(&fixture, &graph.parse, PhaseDependencies::Lex),
            1 => with_dependencies(
                &fixture,
                &graph.parse,
                PhaseDependencies::Parse {
                    lex: fixture.phase(
                        graph.lex.key(),
                        graph.lex.value.clone(),
                        usage(3, 16),
                        PhaseDependencies::Lex,
                    ),
                },
            ),
            2 => with_dependencies(
                &fixture,
                &graph.parse,
                PhaseDependencies::Parse {
                    lex: Arc::clone(&graph.parse),
                },
            ),
            3 => with_dependencies(
                &fixture,
                &graph.parse,
                PhaseDependencies::Parse {
                    lex: rekeyed(
                        &fixture,
                        &graph.lex,
                        PhaseKey::Lex(fixture.source("other.wzi", "")),
                    ),
                },
            ),
            _ => unreachable!(),
        };
        let lower = with_dependencies(
            &fixture,
            &graph.lower,
            PhaseDependencies::Lower {
                lex: Arc::clone(&graph.lex),
                parse,
            },
        );
        assert_eq!(
            ledger.admit(role, lower).err().unwrap(),
            CompilerError::Invalidated
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

#[test]
fn cancellation_at_each_admission_prepare_boundary_leaves_no_partial_state() {
    let (charges, polls) = admission_boundaries();
    for fault in ProbeBudget::faults(charges, polls) {
        let fixture = Fixture::new();
        let control = generous_control();
        let budget = ProbeBudget::new(control.clone(), fault);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        assert_eq!(
            ledger
                .admit_with(
                    &budget,
                    fixture.role(AnalysisPurpose::Check),
                    Arc::clone(&graph(&fixture).analyze),
                )
                .err()
                .unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

#[test]
fn cancellation_at_each_begin_prepare_boundary_leaves_no_partial_state() {
    let (charges, polls) = begin_boundaries();
    for fault in ProbeBudget::faults(charges, polls) {
        let fixture = Fixture::new();
        let control = generous_control();
        let budget = ProbeBudget::new(control.clone(), fault);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        assert_eq!(
            begin_with_budget(
                &mut ledger,
                &budget,
                fixture.role(AnalysisPurpose::Check),
                PhaseKey::Lex(fixture.source("main.wzi", "")),
            )
            .err()
            .unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

#[test]
fn panic_after_the_aggregate_charge_unwinds_the_entire_prepare_plan() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let (charges, _) = admission_boundaries();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::PanicAfterCharge(charges));
    let mut ledger = Ledger::new(control);
    let before = snapshot(&ledger);
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = ledger.admit_with(
            &budget,
            fixture.role(AnalysisPurpose::Check),
            Arc::clone(&graph.analyze),
        );
    }));
    assert!(result.is_err());
    assert_eq!(snapshot(&ledger), before);
}

#[test]
fn warm_replay_retains_the_original_graph_and_has_deterministic_overhead() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let role = fixture.role(AnalysisPurpose::Check);
    let original = graph(&fixture);
    ledger.admit(role, Arc::clone(&original.analyze)).unwrap();
    let before = snapshot(&ledger);
    let before_usage = control.usage();
    let equivalent = graph(&fixture);
    let retained = ledger.admit(role, Arc::clone(&equivalent.analyze)).unwrap();
    let first_replay = control.usage().checked_sub(before_usage).unwrap();
    assert!(Arc::ptr_eq(&retained, &original.analyze));
    assert_eq!(snapshot(&ledger), before);

    let before_usage = control.usage();
    let retained = ledger.admit(role, Arc::clone(&equivalent.analyze)).unwrap();
    let second_replay = control.usage().checked_sub(before_usage).unwrap();
    assert!(Arc::ptr_eq(&retained, &original.analyze));
    assert_eq!(second_replay, first_replay);
    assert_eq!(snapshot(&ledger), before);
}

#[test]
fn exact_source_and_role_identities_remain_distinct() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control);
    let graph = graph(&fixture);
    let first = fixture.role(AnalysisPurpose::Speculation {
        selection: text("expected-type:main.wzi:0"),
    });
    ledger.admit(first, Arc::clone(&graph.lex)).unwrap();
    for key in [
        PhaseKey::Lex(fixture.source("other.wzi", "")),
        PhaseKey::Lex(fixture.source("main.wzi", " ")),
    ] {
        assert_ne!(key, graph.lex.key());
        assert!(ledger.lookup(first, key).unwrap().is_none());
    }
    for second in [
        fixture.role(AnalysisPurpose::Speculation {
            selection: text("expected-type:main.wzi:1"),
        }),
        fixture.role_named(
            "other.wzi",
            AnalysisPurpose::Speculation {
                selection: text("expected-type:main.wzi:0"),
            },
        ),
    ] {
        assert_ne!(second, first);
        assert!(ledger.lookup(second, graph.lex.key()).unwrap().is_none());
        ledger.admit(second, Arc::clone(&graph.lex)).unwrap();
    }
    assert_eq!(ledger.roles.len(), 3);
    assert_eq!(
        fixture.role(AnalysisPurpose::Speculation {
            selection: text("expected-type:main.wzi:0"),
        }),
        first
    );

    let source = fixture.source(&crate::project::file_key("main.wzi"), "");
    let alias = fixture.source(&crate::project::file_key("./main.wzi"), "");
    assert_eq!(PhaseKey::Lex(source), PhaseKey::Lex(alias));
    let module = fixture.module("main", "main.wzi", source, false);
    let renamed = fixture.module("main", "./main.wzi", alias, false);
    assert_ne!(
        PhaseKey::Analyze { module, source },
        PhaseKey::Analyze {
            module: renamed,
            source: alias
        }
    );
}
