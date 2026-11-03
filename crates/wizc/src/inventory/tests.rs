use super::*;

use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project::LoadError;

fn limits_for(usage: CompilerUsage) -> CompilerLimits {
    CompilerLimits {
        operation_source_bytes: usage.operation_source_bytes,
        modules: CompilerLimits::V1.modules,
        import_edges: CompilerLimits::V1.import_edges,
        program_targets: usage.program_targets,
        work: usage.work,
        storage: usage.storage,
        diagnostics: usage.diagnostics,
        answer_bytes: usage.answer_bytes,
        ..CompilerLimits::V1
    }
}

fn request(limits: CompilerLimits) -> CompilerRequest {
    CompilerRequest::new(limits.validate().unwrap())
}

fn recoverable_error() -> CompilerError {
    CompilerError::Load(LoadError {
        code: "inventory-test",
        path: String::new(),
        message: String::new(),
    })
}

#[test]
fn inventory_has_measured_exact_and_one_under_boundaries() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = standard_inventory_with_request(&measured).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(limits_for(usage));
    assert_eq!(standard_inventory_with_request(&exact).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let work_limited = request(CompilerLimits {
        work: usage.work - 1,
        ..limits_for(usage)
    });
    let work_error = standard_inventory_with_request(&work_limited).unwrap_err();
    assert!(matches!(work_error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(work_limited.poll(), Err(work_error.clone()));
    assert_eq!(work_limited.try_publish(), Err(work_error));

    let storage_limited = request(CompilerLimits {
        storage: usage.storage - 1,
        ..limits_for(usage)
    });
    let storage_error = standard_inventory_with_request(&storage_limited).unwrap_err();
    assert!(matches!(
        storage_error,
        CompilerError::BudgetExceeded { .. }
    ));
    assert_eq!(storage_limited.poll(), Err(storage_error.clone()));
    assert_eq!(storage_limited.try_publish(), Err(storage_error));
}

#[test]
fn markdown_has_measured_exact_and_one_under_boundaries() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = standard_inventory_markdown_with_request(&measured).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(limits_for(usage));
    assert_eq!(
        standard_inventory_markdown_with_request(&exact).unwrap(),
        expected
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let work_limited = request(CompilerLimits {
        work: usage.work - 1,
        ..limits_for(usage)
    });
    let work_error = standard_inventory_markdown_with_request(&work_limited).unwrap_err();
    assert!(matches!(work_error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(work_limited.try_publish(), Err(work_error));

    let storage_limited = request(CompilerLimits {
        storage: usage.storage - 1,
        ..limits_for(usage)
    });
    let storage_error = standard_inventory_markdown_with_request(&storage_limited).unwrap_err();
    assert!(matches!(
        storage_error,
        CompilerError::BudgetExceeded { .. }
    ));
    assert_eq!(storage_limited.try_publish(), Err(storage_error));
}

#[test]
fn partial_markdown_failure_retires_live_collections_while_running() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let expected = recoverable_error();
    let mut rows = 0;
    let result = standard_inventory_markdown_with_hook(&request, &mut |_| {
        rows += 1;
        Err(expected.clone())
    });
    assert_eq!(result, Err(expected));
    assert_eq!(rows, 1);
    request.poll().unwrap();
    request.try_publish().unwrap();
}

#[test]
fn partial_markdown_cancellation_keeps_the_first_stop_sticky() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let cancellation = request.cancel_handle();
    let result = standard_inventory_markdown_with_hook(&request, &mut |_| {
        assert!(cancellation.cancel());
        request.poll()
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(request.poll(), Err(CompilerError::Cancelled));
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn partial_markdown_panic_unwinds_prepaid_owners() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = standard_inventory_markdown_with_hook(&request, &mut |_| {
            panic!("inventory row callback panic")
        });
    }));

    assert!(result.is_err());
    request.poll().unwrap();
    request.try_publish().unwrap();
}

#[test]
fn inventory_uses_each_phase_once_and_releases_the_database_on_every_exit() {
    for exit in 0..4 {
        let db = crate::RootDatabase::default();
        let request = CompilerRequest::new(CompilerProfile::default());
        let cancellation = request.cancel_handle();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            db.with_database(|_| {
                standard_inventory_in_use(&request, &db, &mut |_| match exit {
                    1 => Err(recoverable_error()),
                    2 => {
                        cancellation.cancel();
                        request.poll()
                    }
                    3 => panic!("inventory callback"),
                    _ => Ok(()),
                })
            })
        }));
        match exit {
            0 => assert!(result.unwrap().is_ok()),
            1 => assert_eq!(result.unwrap(), Err(recoverable_error())),
            2 => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
            _ => assert!(result.is_err()),
        }
        let counts = db.query_counts();
        assert_eq!(
            (counts.lex, counts.parse, counts.lower, counts.analyze),
            (2, 2, 2, 2)
        );
        let held = db.arena_counts();
        assert_eq!(
            (held.roots, held.sources, held.modules, held.cache_cells),
            (0, 0, 0, 0)
        );
    }
}
