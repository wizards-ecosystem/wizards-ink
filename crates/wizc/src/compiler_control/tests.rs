use std::sync::{Arc, Barrier, Mutex};

use super::*;

type LockProbe = Arc<dyn Fn() -> bool + Send + Sync>;

struct CallbackDropProbe {
    control: CompilerControl,
    signal: Arc<Mutex<Option<LockProbe>>>,
    observed: Arc<Mutex<Vec<(bool, bool)>>>,
}

impl Drop for CallbackDropProbe {
    fn drop(&mut self) {
        let operation_available = self.control.operation_lock_is_available();
        let signal_available = match self.signal.lock().unwrap().as_ref() {
            Some(probe) => probe(),
            None => true,
        };
        self.observed
            .lock()
            .unwrap()
            .push((operation_available, signal_available));
    }
}

fn control(limits: CompilerLimits) -> CompilerControl {
    CompilerControl::new(limits.validate().unwrap())
}

fn budget(limits: CompilerLimits) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: 1,
        limits,
    }
}

#[test]
fn serialized_stops_preserve_the_full_profile_and_error_kind() {
    use serde_json::json;

    assert_eq!(
        serde_json::to_value(budget(CompilerLimits::default())).unwrap(),
        json!({
            "code": "compiler-budget-exceeded",
            "message": "compiler operation exceeded its declared resource limits",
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
        (LimitField::SourceBytes, 134_217_728, |l, n| {
            l.source_bytes = n
        }),
        (LimitField::OperationSourceBytes, 268_435_456, |l, n| {
            l.operation_source_bytes = n
        }),
        (LimitField::Modules, 4_096, |l, n| l.modules = n),
        (LimitField::ImportEdges, 65_536, |l, n| l.import_edges = n),
        (LimitField::ProgramTargets, 128, |l, n| {
            l.program_targets = n
        }),
        (LimitField::Work, 4_294_967_296, |l, n| l.work = n),
        (LimitField::Storage, 34_359_738_368, |l, n| l.storage = n),
        (LimitField::Diagnostics, 1_024, |l, n| l.diagnostics = n),
        (LimitField::AnswerBytes, 16_777_216, |l, n| {
            l.answer_bytes = n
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
        Err(budget(limits))
    );
    assert_eq!(operation.usage().operation_source_bytes, 3);
    let zero = control(CompilerLimits {
        source_bytes: 0,
        ..limits
    });
    zero.check_source_bytes(0).unwrap();
    assert_eq!(zero.check_source_bytes(1), Err(budget(zero.limits())));
}

#[test]
fn precharge_is_atomic_and_the_budget_identity_has_no_first_dimension() {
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
        Err(budget(limits))
    );
    assert_eq!(operation.usage(), admitted);
    assert_eq!(operation.charge_work(0), Err(budget(limits)));
    assert_eq!(operation.try_publish(), Err(budget(limits)));
    assert!(!operation.cancel_handle().cancel());
    let other = control(limits);
    assert_eq!(other.charge_storage(9), Err(budget(limits)));
    assert_eq!(other.stop_reason(), operation.stop_reason());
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
            import_edges: 1,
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
    for unit in units {
        let operation = control(limits);
        operation.charge(unit).unwrap();
        assert_eq!(operation.charge(unit), Err(budget(limits)));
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
        operation.reserve_slots(&mut capacity, required).unwrap();
        assert_eq!(capacity, expected);
    }
    assert_eq!(operation.usage().storage, 200);
    for _ in 0..2 {
        operation.reserve_nodes(1).unwrap();
        operation.charge_storage(5).unwrap();
    }
    assert_eq!(operation.usage().storage, 338);
    assert_eq!(operation.charge_storage(1), Err(budget(operation.limits())));
    let refused = control(CompilerLimits {
        storage: 31,
        ..CompilerLimits::default()
    });
    let mut untouched = 0;
    assert_eq!(
        refused.reserve_slots(&mut untouched, 1),
        Err(budget(refused.limits()))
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
        Err(budget(operation.limits()))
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
            assert_eq!(operation.poll(), Err(CompilerError::Cancelled))
        }
        result => panic!("stop and publication must have exactly one winner: {result:?}"),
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
    assert_eq!(control.try_publish(), Err(expected.clone()));
    match control.register_signal(|| {}) {
        Err(error) => assert_eq!(error, expected),
        Ok(_) => panic!("a stopped operation accepted a signal"),
    }
}

#[test]
fn signal_observes_sticky_reason_and_a_dropped_lease_cannot_wake_a_new_operation() {
    let observed = Arc::new(Mutex::new(Vec::new()));
    let first = control(CompilerLimits::default());
    let first_handle = first.cancel_handle();
    let values = Arc::clone(&observed);
    let reason = first.clone();
    let registration = first
        .register_signal(move || values.lock().unwrap().push(reason.stop_reason()))
        .unwrap();
    drop(registration);
    let second = control(CompilerLimits::default());
    let values = Arc::clone(&observed);
    let reason = second.clone();
    let _registration = second
        .register_signal(move || values.lock().unwrap().push(reason.stop_reason()))
        .unwrap();
    assert!(first_handle.cancel());
    assert!(observed.lock().unwrap().is_empty());
    assert!(second.cancel_handle().cancel());
    assert_eq!(*observed.lock().unwrap(), [Some(CompilerError::Cancelled)]);
    assert!(!second.stop(CompilerError::Invalidated));
    assert_eq!(observed.lock().unwrap().len(), 1);
    drop(first);
    assert!(!first_handle.cancel());
}

#[test]
fn typed_control_errors_render_distinctly_without_source_diagnostics() {
    let exceeded = budget(CompilerLimits::default());
    assert_eq!(exceeded.code(), "compiler-budget-exceeded");
    assert_eq!(
        exceeded.to_string(),
        "compiler operation exceeded its declared resource limits"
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
fn dropping_a_registration_waits_for_an_inflight_signal() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let control = control(CompilerLimits::default());
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let registration = {
        let order = Arc::clone(&order);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        control
            .register_signal(move || {
                entered.wait();
                release.wait();
                order.lock().unwrap().push("callback returned");
            })
            .unwrap()
    };
    let handle = control.cancel_handle();
    let firing = std::thread::spawn(move || assert!(handle.cancel()));
    entered.wait();
    let retiring = {
        let order = Arc::clone(&order);
        std::thread::spawn(move || {
            drop(registration);
            order.lock().unwrap().push("registration retired");
        })
    };
    release.wait();
    retiring.join().unwrap();
    firing.join().unwrap();

    assert_eq!(
        *order.lock().unwrap(),
        ["callback returned", "registration retired"]
    );
}

#[test]
fn a_retired_signal_cannot_reach_the_next_operation() {
    for _ in 0..64 {
        let observed = Arc::new(Mutex::new(Vec::new()));
        let first = control(CompilerLimits::default());
        let handle = first.cancel_handle();
        let registration = {
            let observed = Arc::clone(&observed);
            first
                .register_signal(move || observed.lock().unwrap().push("first"))
                .unwrap()
        };
        let start = Arc::new(Barrier::new(2));
        let racing = {
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                handle.cancel()
            })
        };
        start.wait();
        drop(registration);
        racing.join().unwrap();

        let second = control(CompilerLimits::default());
        let observed_second = Arc::clone(&observed);
        let _registration = second
            .register_signal(move || observed_second.lock().unwrap().push("second"))
            .unwrap();
        assert!(second.cancel_handle().cancel());

        let observed = observed.lock().unwrap();
        assert_eq!(observed.last(), Some(&"second"));
        assert_eq!(observed.iter().filter(|name| **name == "second").count(), 1);
    }
}

#[test]
fn cancellation_callback_may_observe_stop_reason_without_deadlock() {
    let control = control(CompilerLimits::default());
    let observed = Arc::new(Mutex::new(Vec::new()));
    let registration = {
        let observed = Arc::clone(&observed);
        let control = control.clone();
        control
            .clone()
            .register_signal(move || {
                observed.lock().unwrap().push(control.stop_reason());
                assert!(control.poll().is_err());
                assert!(!control.cancel_handle().cancel());
            })
            .unwrap()
    };
    assert!(control.cancel_handle().cancel());
    drop(registration);

    assert_eq!(*observed.lock().unwrap(), [Some(CompilerError::Cancelled)]);
}

#[test]
fn rejected_and_registered_callbacks_are_destroyed_without_control_locks() {
    let rejected = control(CompilerLimits::default());
    assert!(rejected.cancel_handle().cancel());
    let rejected_observed = Arc::new(Mutex::new(Vec::new()));
    let rejected_probe = CallbackDropProbe {
        control: rejected.clone(),
        signal: Arc::new(Mutex::new(None)),
        observed: Arc::clone(&rejected_observed),
    };
    assert!(matches!(
        rejected.register_signal(move || {
            let _ = &rejected_probe;
        }),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(*rejected_observed.lock().unwrap(), [(true, true)]);

    let running = control(CompilerLimits::default());
    let signal_probe = Arc::new(Mutex::new(None));
    let registered_observed = Arc::new(Mutex::new(Vec::new()));
    let registered_probe = CallbackDropProbe {
        control: running.clone(),
        signal: Arc::clone(&signal_probe),
        observed: Arc::clone(&registered_observed),
    };
    let registration = running
        .register_signal(move || {
            let _ = &registered_probe;
        })
        .unwrap();
    *signal_probe.lock().unwrap() = Some(registration.signal_lock_probe());
    drop(registration);

    assert_eq!(*registered_observed.lock().unwrap(), [(true, true)]);
    let _next = running.register_signal(|| {}).unwrap();
}

/// The interleaving `a_retired_signal_cannot_reach_the_next_operation` races
/// for, held still: the cancel is in flight, retirement starts, and retirement
/// must complete after the callback returns and before anything else registers.
#[test]
fn retirement_during_an_inflight_signal_waits_for_the_callback_then_frees_the_slot() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let first = control(CompilerLimits::default());
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let registration = {
        let order = Arc::clone(&order);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        first
            .register_signal(move || {
                entered.wait();
                release.wait();
                order.lock().unwrap().push("first callback returned");
            })
            .unwrap()
    };
    let handle = first.cancel_handle();
    let firing = std::thread::spawn(move || handle.cancel());
    entered.wait();

    let retired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let retiring = {
        let order = Arc::clone(&order);
        let retired = Arc::clone(&retired);
        std::thread::spawn(move || {
            drop(registration);
            retired.store(true, std::sync::atomic::Ordering::SeqCst);
            order.lock().unwrap().push("registration retired");
        })
    };
    // Exactly what is blocked: the retirement, while the callback is in flight.
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!retired.load(std::sync::atomic::Ordering::SeqCst));
    assert!(matches!(
        first.register_signal(|| {}),
        Err(CompilerError::Cancelled)
    ));

    release.wait();
    retiring.join().unwrap();
    assert!(firing.join().unwrap());
    assert_eq!(
        *order.lock().unwrap(),
        ["first callback returned", "registration retired"]
    );

    let second = control(CompilerLimits::default());
    let second_handle = second.cancel_handle();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let _registration = {
        let observed = Arc::clone(&observed);
        second
            .register_signal(move || observed.lock().unwrap().push("second"))
            .unwrap()
    };
    assert!(
        !first.cancel_handle().cancel(),
        "the first operation is already stopped"
    );
    assert_eq!(second.poll(), Ok(()));
    assert!(second_handle.cancel());
    assert_eq!(*observed.lock().unwrap(), ["second"]);
    assert_eq!(order.lock().unwrap().len(), 2);
}

/// The panic message this prints is the expected output of the test; a
/// process-global panic hook is not installed to hide it, because a hook
/// swapped around one thread reaches every other test in the process.
#[test]
fn a_panicking_callback_still_retires_its_registration() {
    let control = control(CompilerLimits::default());
    let registration = control.register_signal(|| panic!("callback")).unwrap();
    let handle = control.cancel_handle();
    let firing = std::thread::spawn(move || handle.cancel());
    assert!(firing.join().is_err());

    drop(registration);
    assert_eq!(control.stop_reason(), Some(CompilerError::Cancelled));
    assert!(control.register_signal(|| {}).is_err());
}
