use super::*;

use std::sync::{Arc, Barrier};

fn control(limits: CompilerLimits) -> CompilerControl {
    CompilerControl::new(limits.validate().unwrap())
}

fn budget(limits: CompilerLimits, field: LimitField) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: 1,
        limits,
        field,
    }
}

fn reserve_nodes(operation: &CompilerControl, count: u64) -> Result<(), CompilerError> {
    operation.charge(CompilerUsage {
        storage: count * LOGICAL_NODE_BYTES,
        ..CompilerUsage::default()
    })
}

fn reserve_slots(
    operation: &CompilerControl,
    logical_capacity: &mut u64,
    required: u64,
) -> Result<(), CompilerError> {
    let next = logical_capacity_growth(*logical_capacity, required).unwrap();
    operation.charge(CompilerUsage {
        storage: (next - *logical_capacity) * LOGICAL_SLOT_BYTES,
        ..CompilerUsage::default()
    })?;
    *logical_capacity = next;
    Ok(())
}

#[test]
fn serialized_stops_preserve_the_full_profile_and_error_kind() {
    use serde_json::json;

    assert_eq!(
        serde_json::to_value(budget(CompilerLimits::default(), LimitField::Work)).unwrap(),
        json!({
            "code": "compiler-budget-exceeded",
            "message": "compiler operation exceeded its declared resource limits: the `work` limit is 4294967296",
            "accounting_version": 1,
            "limits": {
                "source_bytes": 134_217_728,
                "operation_source_bytes": 268_435_456,
                "modules": 4_096,
                "import_edges": 65_536,
                "program_targets": 128,
                "work": 4_294_967_296u64,
                "storage": 34_359_738_368u64,
                "diagnostics": 1_024,
                "answer_bytes": 16_777_216
            }
        })
    );
    for (error, code, message) in [
        (
            CompilerError::Cancelled,
            "compiler-cancelled",
            "compiler operation cancelled",
        ),
        (
            CompilerError::AllocationFailed,
            "compiler-allocation-failed",
            "compiler allocation failed",
        ),
        (
            CompilerError::Invalidated,
            "compiler-invalidated",
            "compiler operation invalidated",
        ),
    ] {
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            json!({"code": code, "message": message})
        );
    }
    assert_eq!(
        serde_json::to_value(CompilerError::UnsupportedLimits {
            field: LimitField::Modules,
            requested: 4097,
            supported_max: 4096,
        })
        .unwrap(),
        json!({
            "code": "compiler-unsupported-limits",
            "message": "unsupported compiler limit modules 4097: supported range is 0 through 4096",
            "field": "modules",
            "requested": 4097,
            "supported_max": 4096
        })
    );
}

#[test]
fn default_profile_is_the_explicit_v1_profile() {
    let explicit = CompilerLimits {
        source_bytes: 134_217_728,
        operation_source_bytes: 268_435_456,
        modules: 4_096,
        import_edges: 65_536,
        program_targets: 128,
        work: 4_294_967_296,
        storage: 34_359_738_368,
        diagnostics: 1_024,
        answer_bytes: 16_777_216,
    };
    assert_eq!(CompilerLimits::default(), explicit);
    assert_eq!(explicit.validate(), Ok(CompilerProfile::default()));
    assert_eq!(CompilerProfile::default().accounting_version(), 1);
}

#[test]
fn each_limit_accepts_zero_and_refuses_one_above_its_range() {
    type Set = fn(&mut CompilerLimits, u64);
    let fields: [(LimitField, u64, Set); 9] = [
        (LimitField::SourceBytes, 134_217_728, |limits, value| {
            limits.source_bytes = value;
        }),
        (
            LimitField::OperationSourceBytes,
            268_435_456,
            |limits, value| limits.operation_source_bytes = value,
        ),
        (LimitField::Modules, 4_096, |limits, value| {
            limits.modules = value;
        }),
        (LimitField::ImportEdges, 65_536, |limits, value| {
            limits.import_edges = value;
        }),
        (LimitField::ProgramTargets, 128, |limits, value| {
            limits.program_targets = value;
        }),
        (LimitField::Work, 4_294_967_296, |limits, value| {
            limits.work = value;
        }),
        (LimitField::Storage, 34_359_738_368, |limits, value| {
            limits.storage = value;
        }),
        (LimitField::Diagnostics, 1_024, |limits, value| {
            limits.diagnostics = value;
        }),
        (LimitField::AnswerBytes, 16_777_216, |limits, value| {
            limits.answer_bytes = value;
        }),
    ];
    for (field, supported_max, set) in fields {
        let mut limits = CompilerLimits::default();
        set(&mut limits, 0);
        assert!(limits.validate().is_ok());
        set(&mut limits, supported_max + 1);
        assert_eq!(
            limits.validate(),
            Err(CompilerError::UnsupportedLimits {
                field,
                requested: supported_max + 1,
                supported_max,
            })
        );
    }
}

#[test]
fn per_source_admission_is_separate_from_unique_source_totals() {
    let limits = CompilerLimits {
        source_bytes: 2,
        operation_source_bytes: 3,
        ..CompilerLimits::default()
    };
    let operation = control(limits);
    operation.check_source_bytes(2).unwrap();
    operation.check_source_bytes(2).unwrap();
    assert_eq!(operation.usage(), CompilerUsage::default());
    operation
        .charge(CompilerUsage {
            operation_source_bytes: 3,
            ..CompilerUsage::default()
        })
        .unwrap();
    assert_eq!(
        operation.charge(CompilerUsage {
            operation_source_bytes: 1,
            ..CompilerUsage::default()
        }),
        Err(budget(limits, LimitField::OperationSourceBytes))
    );
    assert_eq!(operation.usage().operation_source_bytes, 3);
    let zero = control(CompilerLimits {
        source_bytes: 0,
        ..limits
    });
    zero.check_source_bytes(0).unwrap();
    assert_eq!(
        zero.check_source_bytes(1),
        Err(budget(zero.limits(), LimitField::SourceBytes))
    );
}

#[test]
fn precharge_is_atomic_and_each_stop_names_the_limit_it_passed() {
    let limits = CompilerLimits {
        work: 2,
        storage: 8,
        ..CompilerLimits::default()
    };
    let operation = control(limits);
    let admitted = CompilerUsage {
        work: 2,
        storage: 4,
        ..CompilerUsage::default()
    };
    operation.charge(admitted).unwrap();
    assert_eq!(
        operation.charge(CompilerUsage {
            work: 1,
            storage: 4,
            ..CompilerUsage::default()
        }),
        Err(budget(limits, LimitField::Work))
    );
    assert_eq!(operation.usage(), admitted);
    assert_eq!(
        operation.charge_work(0),
        Err(budget(limits, LimitField::Work))
    );
    assert_eq!(
        operation.try_publish(),
        Err(budget(limits, LimitField::Work))
    );
    assert!(!operation.cancel_handle().cancel());
    let other = control(limits);
    assert_eq!(
        other.charge_storage(9),
        Err(budget(limits, LimitField::Storage))
    );
}

#[test]
fn all_cumulative_dimensions_admit_the_exact_limit_only() {
    let limits = CompilerLimits {
        operation_source_bytes: 1,
        modules: 1,
        import_edges: 1,
        program_targets: 1,
        work: 1,
        storage: 1,
        diagnostics: 1,
        answer_bytes: 1,
        ..CompilerLimits::default()
    };
    let units = [
        CompilerUsage {
            operation_source_bytes: 1,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            modules: 1,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            program_targets: 1,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            storage: 1,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            diagnostics: 1,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            answer_bytes: 1,
            ..CompilerUsage::default()
        },
    ];
    let fields = [
        LimitField::OperationSourceBytes,
        LimitField::Modules,
        LimitField::ProgramTargets,
        LimitField::Work,
        LimitField::Storage,
        LimitField::Diagnostics,
        LimitField::AnswerBytes,
    ];
    for (unit, field) in units.into_iter().zip(fields) {
        let operation = control(limits);
        operation.charge(unit).unwrap();
        assert_eq!(operation.charge(unit), Err(budget(limits, field)));
        assert_eq!(operation.usage(), unit);
        assert_eq!(
            unit.checked_add(unit).unwrap().checked_sub(unit),
            Some(unit)
        );
        assert_eq!(CompilerUsage::default().checked_sub(unit), None);
    }
}

#[test]
fn sort_and_capacity_costs_follow_the_portable_policy() {
    assert_eq!(canonical_sort_work(0, u64::MAX), Some(0));
    assert_eq!(canonical_sort_work(1, u64::MAX), Some(0));
    assert_eq!(canonical_sort_work(3, 4), Some(28));
    assert_eq!(canonical_sort_work(4, 10), Some(56));
    let operation = control(CompilerLimits {
        work: 56,
        storage: 338,
        ..CompilerLimits::default()
    });
    operation.charge_sort(4, 10).unwrap();
    let mut capacity = 0;
    for (required, expected) in [(1, 4), (4, 4), (5, 8), (25, 25)] {
        reserve_slots(&operation, &mut capacity, required).unwrap();
        assert_eq!(capacity, expected);
    }
    assert_eq!(operation.usage().storage, 200);
    for _ in 0..2 {
        reserve_nodes(&operation, 1).unwrap();
        operation.charge_storage(5).unwrap();
    }
    assert_eq!(operation.usage().storage, 338);
    assert_eq!(
        operation.charge_storage(1),
        Err(budget(operation.limits(), LimitField::Storage))
    );
    let refused = control(CompilerLimits {
        storage: 31,
        ..CompilerLimits::default()
    });
    let mut untouched = 0;
    assert_eq!(
        reserve_slots(&refused, &mut untouched, 1),
        Err(budget(refused.limits(), LimitField::Storage))
    );
    assert_eq!(untouched, 0);
    assert_eq!(refused.usage(), CompilerUsage::default());
}

#[test]
fn arithmetic_overflow_is_a_refusal_without_a_wrapped_bill() {
    assert_eq!(
        CompilerUsage {
            work: u64::MAX,
            ..CompilerUsage::default()
        }
        .checked_add(CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }),
        None
    );
    assert_eq!(canonical_sort_work(u64::MAX, 1), None);
    assert_eq!(logical_capacity_growth(u64::MAX / 2 + 1, u64::MAX), None);
    let operation = control(CompilerLimits::default());
    assert_eq!(
        operation.charge_sort(u64::MAX, 1),
        Err(CompilerError::MeterOverflow {
            accounting_version: 1,
            limits: operation.limits(),
        })
    );
    assert_eq!(operation.usage(), CompilerUsage::default());
}

#[test]
fn stop_and_publication_have_one_winner() {
    let stopped = control(CompilerLimits::default());
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(stopped.try_publish(), Err(CompilerError::Cancelled));
    let published = control(CompilerLimits::default());
    published.try_publish().unwrap();
    assert!(!published.cancel_handle().cancel());
    assert!(!published.stop(CompilerError::AllocationFailed));
    assert_eq!(published.poll(), Ok(()));
    assert_eq!(published.try_publish(), Err(CompilerError::Invalidated));
    assert_eq!(published.charge_work(1), Err(CompilerError::Invalidated));

    let operation = control(CompilerLimits::default());
    let barrier = Arc::new(Barrier::new(3));
    let publishing = operation.clone();
    let start = Arc::clone(&barrier);
    let publisher = std::thread::spawn(move || {
        start.wait();
        publishing.try_publish()
    });
    let cancel = operation.cancel_handle();
    let start = Arc::clone(&barrier);
    let canceller = std::thread::spawn(move || {
        start.wait();
        cancel.cancel()
    });
    barrier.wait();
    match (publisher.join().unwrap(), canceller.join().unwrap()) {
        (Ok(()), false) => assert_eq!(operation.poll(), Ok(())),
        (Err(CompilerError::Cancelled), true) => {
            assert_eq!(operation.poll(), Err(CompilerError::Cancelled));
        }
        result => panic!("stop and publication must have exactly one winner: {result:?}"),
    }
}

#[test]
fn racing_stops_keep_one_error_and_the_publication_gate() {
    for _ in 0..64 {
        let limits = CompilerLimits {
            work: 0,
            ..CompilerLimits::default()
        };
        let operation = control(limits);
        let barrier = Arc::new(Barrier::new(5));
        let publishing = operation.clone();
        let start = Arc::clone(&barrier);
        let publisher = std::thread::spawn(move || {
            start.wait();
            publishing.try_publish()
        });
        let cancel = operation.cancel_handle();
        let start = Arc::clone(&barrier);
        let canceller = std::thread::spawn(move || {
            start.wait();
            cancel.cancel()
        });
        let failing = operation.clone();
        let start = Arc::clone(&barrier);
        let failure = std::thread::spawn(move || {
            start.wait();
            failing.stop(CompilerError::AllocationFailed)
        });
        let charging = operation.clone();
        let start = Arc::clone(&barrier);
        let charge = std::thread::spawn(move || {
            start.wait();
            charging.charge_work(1)
        });
        barrier.wait();
        let publication = publisher.join().unwrap();
        let cancelled = canceller.join().unwrap();
        let failed = failure.join().unwrap();
        let charged = charge.join().unwrap();
        match publication {
            Ok(()) => {
                assert!(!cancelled && !failed);
                assert_eq!(charged, Err(CompilerError::Invalidated));
                assert_eq!(operation.stop_reason(), None);
                assert_eq!(operation.poll(), Ok(()));
            }
            Err(error) => {
                assert_eq!(operation.stop_reason(), Some(error.clone()));
                assert_eq!(operation.poll(), Err(error.clone()));
                assert_eq!(charged, Err(error.clone()));
                assert_eq!(
                    usize::from(cancelled)
                        + usize::from(failed)
                        + usize::from(error == budget(limits, LimitField::Work)),
                    1
                );
                assert_eq!(operation.try_publish(), Err(error));
            }
        }
        assert_eq!(operation.usage(), CompilerUsage::default());
    }
}

#[test]
fn a_load_stop_keeps_owned_public_errors_independent() {
    let control = control(CompilerLimits::default());
    let expected = CompilerError::Load(crate::project::LoadError {
        code: "cannot-read",
        path: "spellbook/main.wzi".repeat(32),
        message: "the spellbook could not be read".repeat(32),
    });

    assert!(control.stop(expected.clone()));
    let mut changed = control.stop_reason().unwrap();
    let CompilerError::Load(changed) = &mut changed else {
        panic!("the load error kind changed");
    };
    changed.path.push_str("/changed");

    assert_eq!(control.stop_reason(), Some(expected.clone()));
    assert_eq!(control.poll(), Err(expected.clone()));
    assert_eq!(control.try_publish(), Err(expected));
}

#[test]
fn typed_control_errors_render_distinctly_without_source_diagnostics() {
    let limits = CompilerLimits {
        modules: 3,
        work: 5,
        diagnostics: 7,
        ..CompilerLimits::default()
    };
    for (field, code, message) in [
        (
            LimitField::Modules,
            "compiler-program-limit",
            "the program exceeds the declared `modules` limit of 3: change the program",
        ),
        (
            LimitField::Diagnostics,
            "compiler-answer-limit",
            "the answer exceeds the declared `diagnostics` limit of 7: ask for less or declare a higher limit",
        ),
        (
            LimitField::Work,
            "compiler-budget-exceeded",
            "compiler operation exceeded its declared resource limits: the `work` limit is 5",
        ),
    ] {
        let stop = budget(limits, field);
        assert_eq!(stop.code(), code);
        assert_eq!(stop.to_string(), message);
    }
    let edges = control(CompilerLimits {
        import_edges: 2,
        ..limits
    });
    for _ in 0..3 {
        edges.check_import_edges(2).unwrap();
    }
    assert_eq!(
        edges.check_import_edges(3).unwrap_err().code(),
        "compiler-program-limit"
    );
    let both = control(limits);
    assert_eq!(
        both.charge(CompilerUsage {
            modules: 4,
            work: 6,
            ..CompilerUsage::default()
        }),
        Err(budget(limits, LimitField::Modules))
    );
    assert_eq!(CompilerError::Cancelled.code(), "compiler-cancelled");
    assert_eq!(
        CompilerError::Cancelled.to_string(),
        "compiler operation cancelled"
    );
    assert_eq!(
        CompilerError::AllocationFailed.code(),
        "compiler-allocation-failed"
    );
    assert_eq!(CompilerError::Invalidated.code(), "compiler-invalidated");
    assert_ne!(CompilerError::AllocationFailed, CompilerError::Invalidated);
}

#[test]
fn scalar_admissions_match_full_usage_for_limits_stops_and_publication() {
    for work_limit in [0, 1, 5, CompilerLimits::V1.work] {
        for storage_limit in [0, 1, 5, CompilerLimits::V1.storage] {
            for state in 0..4 {
                let limits = CompilerLimits {
                    work: work_limit,
                    storage: storage_limit,
                    ..CompilerLimits::V1
                };
                let scalar = control(limits);
                let full = control(limits);
                let initial = CompilerUsage {
                    operation_source_bytes: 1,
                    modules: 1,
                    program_targets: 1,
                    diagnostics: 1,
                    answer_bytes: 1,
                    ..CompilerUsage::default()
                };
                assert_eq!(scalar.charge(initial), full.charge(initial));
                for value in [&scalar, &full] {
                    match state {
                        0 => {}
                        1 => {
                            value.cancel_handle().cancel();
                        }
                        2 => {
                            value.stop(CompilerError::AllocationFailed);
                        }
                        3 => {
                            value.try_publish().unwrap();
                        }
                        _ => unreachable!(),
                    }
                }
                for (work, storage) in
                    [(0, 0), (1, 0), (0, 1), (3, 4), (u64::MAX, u64::MAX), (0, 0)]
                {
                    assert_eq!(
                        scalar.charge_work(work),
                        full.charge(CompilerUsage {
                            work,
                            ..CompilerUsage::default()
                        })
                    );
                    assert_eq!(scalar.usage(), full.usage());
                    assert_eq!(
                        scalar.charge_storage(storage),
                        full.charge(CompilerUsage {
                            storage,
                            ..CompilerUsage::default()
                        })
                    );
                    assert_eq!(scalar.usage(), full.usage());
                    assert_eq!(scalar.poll(), full.poll());
                }
            }
        }
    }
}

#[test]
fn scalar_work_and_storage_overflow_independently_match_full_admission() {
    for storage in [false, true] {
        let scalar = control(CompilerLimits::V1);
        let full = control(CompilerLimits::V1);
        for amount in [1, u64::MAX, 0] {
            let left = if storage {
                scalar.charge_storage(amount)
            } else {
                scalar.charge_work(amount)
            };
            let right = full.charge(if storage {
                CompilerUsage {
                    storage: amount,
                    ..CompilerUsage::default()
                }
            } else {
                CompilerUsage {
                    work: amount,
                    ..CompilerUsage::default()
                }
            });
            assert_eq!(left, right);
            assert_eq!(left.is_ok(), amount == 1);
            assert_eq!(scalar.usage(), full.usage());
            assert_eq!(scalar.poll(), full.poll());
        }
    }
}
