use std::sync::Arc;

use salsa::Setter;

use super::*;
use crate::compiler_control::{CompilerLimits, CompilerUsage};
use crate::db::SalsaDatabase;
use crate::project;

fn request() -> CompilerRequest {
    CompilerRequest::new(Default::default())
}

fn request_for(usage: CompilerUsage) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            operation_source_bytes: usage.operation_source_bytes,
            modules: usage.modules,
            import_edges: usage.import_edges,
            program_targets: usage.program_targets,
            work: usage.work,
            storage: usage.storage,
            diagnostics: usage.diagnostics,
            answer_bytes: usage.answer_bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn assert_prelude(module: &project::ModuleData) {
    assert!(module.is_prelude());
    assert_eq!(module.name, PRELUDE);
    assert_eq!(module.path, PRELUDE);
    assert_eq!(module.source, PRELUDE_SOURCE);
}

fn ordinary_input(db: &SalsaDatabase) -> ModuleFile {
    let request = request();
    let source = SourceFile::new(&request, db, "ordinary.wzi".into(), "".into()).unwrap();
    let module = ModuleFile::new(&request, db, source, "ordinary".into()).unwrap();
    request.try_publish().unwrap();
    module
}

fn wait_for_waiters(prelude: &ImplicitPrelude, count: usize) {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(10);
    while prelude.waiter_count() != count {
        assert!(Instant::now() < deadline, "prelude waiter did not arrive");
        std::thread::yield_now();
    }
}

#[test]
fn a_stop_becomes_visible_before_waiting_for_the_publication_lock() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let prelude = ImplicitPrelude::default();
    let stopped = Arc::new(AtomicBool::new(false));
    let state = prelude.shared.state.lock().unwrap();
    let shared = Arc::clone(&prelude.shared);
    let callback_stopped = Arc::clone(&stopped);
    let callback = std::thread::spawn(move || shared.stop_waiter(&callback_stopped));

    let deadline = Instant::now() + Duration::from_secs(10);
    while !stopped.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "the stop callback did not publish its flag"
        );
        std::thread::yield_now();
    }
    assert!(!callback.is_finished());

    drop(state);
    callback.join().unwrap();
}

/// The arena store and the prelude publication lock are never held together:
/// a waiter parked on the prelude leaves the store free for another operation.
#[test]
fn the_arena_store_stays_free_while_a_prelude_waiter_waits() {
    use std::sync::mpsc;
    use std::time::Duration;

    let db = SalsaDatabase::default();
    let input = ordinary_input(&db);
    let prelude = Arc::new(ImplicitPrelude::default());
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();

    let builder_prelude = Arc::clone(&prelude);
    let builder = std::thread::spawn(move || {
        let request = request();
        builder_prelude.get_or_build(&request, Ok, || {
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(input)
        })
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();

    let waiter_prelude = Arc::clone(&prelude);
    let waiter = std::thread::spawn(move || {
        let request = request();
        waiter_prelude.get_or_build(&request, Ok, || {
            panic!("a waiter must not become the builder")
        })
    });
    wait_for_waiters(&prelude, 1);

    let store = db.arena_store();
    assert!(store.mutex_is_available());
    let request = request();
    let bound = request.bind(&db).unwrap();
    bound
        .store()
        .retain_source(
            request.control(),
            bound.root(),
            &Arc::from("free.wzi"),
            &Arc::from(""),
        )
        .unwrap();
    assert_eq!(store.counts().sources, 1);

    release.send(()).unwrap();
    assert!(builder.join().unwrap().is_ok_and(|actual| actual == input));
    assert!(waiter.join().unwrap().is_ok_and(|actual| actual == input));
}

#[test]
fn ordinary_construction_and_builder_defaults_do_not_confer_prelude_origin() {
    let db = SalsaDatabase::default();
    let setup = request();
    let source = SourceFile::new(&setup, &db, PRELUDE.into(), PRELUDE_SOURCE.into()).unwrap();
    let ordinary = ModuleFile::new(&setup, &db, source, PRELUDE.into()).unwrap();
    let built =
        ModuleFile::new_with_origin(&setup, &db, source, PRELUDE.into(), ModuleOrigin::default())
            .unwrap();
    setup.try_publish().unwrap();
    let request = request();
    let first = request.analyze(&db, ordinary).unwrap();
    let second = request.analyze(&db, built).unwrap();
    assert!(!first.is_prelude());
    assert!(Arc::ptr_eq(&first, &second));

    let authentic = project::prelude_input(&request, &db).unwrap();
    let prelude = request.analyze(&db, authentic).unwrap();
    assert_prelude(&prelude);
    assert!(!Arc::ptr_eq(&first, &prelude));
    assert!(Arc::ptr_eq(&first.lowered, &prelude.lowered));
    let counts = db.query_counts();
    assert!(project::prelude_input(&request, &db).unwrap() == authentic);
    assert!(Arc::ptr_eq(
        &request.analyze(&db, authentic).unwrap(),
        &prelude
    ));
    assert_eq!(db.query_counts(), counts);
    request.try_publish().unwrap();
}

#[test]
fn implicit_prelude_strings_are_metered_at_an_exact_request_boundary() {
    let measured_db = SalsaDatabase::default();
    let measured = request();
    project::prelude_input(&measured, &measured_db).unwrap();
    let usage = measured.usage();
    let text_bytes = u64::try_from(2 * PRELUDE.len() + PRELUDE_SOURCE.len()).unwrap();
    assert!(usage.work >= text_bytes);
    assert!(usage.storage >= text_bytes);
    measured.try_publish().unwrap();

    let exact_db = SalsaDatabase::default();
    let exact = request_for(usage);
    project::prelude_input(&exact, &exact_db).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let mut refused_usage = usage;
    refused_usage.storage -= 1;
    let refused_db = SalsaDatabase::default();
    let refused = request_for(refused_usage);
    let error = project::prelude_input(&refused, &refused_db)
        .err()
        .expect("one unit below prelude admission");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.try_publish(), Err(error));

    let recovered = request();
    project::prelude_input(&recovered, &refused_db).unwrap();
    recovered.try_publish().unwrap();
}

#[test]
fn changing_the_private_origin_revalidates_an_unchanged_canonical_source() {
    let mut db = SalsaDatabase::default();
    let first = request();
    let authentic = project::prelude_input(&first, &db).unwrap();
    let ordinary = ModuleFile::new(&first, &db, authentic.source(&db), PRELUDE.into()).unwrap();
    let expected = first.analyze(&db, ordinary).unwrap();
    let previous = first.analyze(&db, authentic).unwrap();
    assert_prelude(&previous);
    let counts = db.query_counts();
    first.try_publish().unwrap();

    authentic.set_origin(&mut db).to(ModuleOrigin::default());
    let fresh = request();
    let actual = fresh.analyze(&db, authentic).unwrap();
    assert!(!actual.is_prelude());
    assert!(!Arc::ptr_eq(&actual, &previous));
    assert!(Arc::ptr_eq(&actual.lowered, &expected.lowered));
    let next = db.query_counts();
    assert_eq!(
        (next.lex, next.parse, next.lower),
        (counts.lex, counts.parse, counts.lower)
    );
    assert_eq!(next.analyze, counts.analyze + 1);
    fresh.try_publish().unwrap();
}

#[test]
fn stopped_cached_prelude_lookup_refuses_without_poisoning_a_fresh_request() {
    let db = SalsaDatabase::default();
    let first = request();
    let input = project::prelude_input(&first, &db).unwrap();
    let expected = first.analyze(&db, input).unwrap();
    first.try_publish().unwrap();
    let counts = db.query_counts();

    let stopped = request();
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        project::prelude_input(&stopped, &db).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(stopped.try_publish(), Err(CompilerError::Cancelled));
    let fresh = request();
    assert!(project::prelude_input(&fresh, &db).unwrap() == input);
    assert!(Arc::ptr_eq(&fresh.analyze(&db, input).unwrap(), &expected));
    assert_eq!(db.query_counts(), counts);
    fresh.try_publish().unwrap();
}

#[test]
fn reconstructing_flagged_module_data_uses_the_compiler_owned_input() {
    let mut prelude = project::with_prelude(Vec::new()).unwrap().pop().unwrap();
    prelude.name = "display".into();
    prelude.path = "display.wzi".into();
    prelude.source = "\n".into();
    let session = crate::api::Session::from_modules(vec![prelude], 0).unwrap();
    assert_eq!(session.modules.len(), 1);
    assert_prelude(&session.modules[0]);
}

#[test]
fn a_failed_or_cancelled_builder_leaves_the_prelude_ready_to_retry() {
    let db = SalsaDatabase::default();
    let input = ordinary_input(&db);

    let failed_prelude = ImplicitPrelude::default();
    let failed = request();
    let error = CompilerError::AllocationFailed;
    assert_eq!(
        failed_prelude
            .get_or_build(&failed, Ok, || Err(failed.fail(error.clone())))
            .err(),
        Some(error.clone())
    );
    assert_eq!(failed.try_publish(), Err(error));
    let recovered = request();
    assert!(
        failed_prelude
            .get_or_build(&recovered, Ok, || Ok(input))
            .is_ok_and(|actual| actual == input)
    );
    recovered.try_publish().unwrap();

    let cancelled_prelude = ImplicitPrelude::default();
    let cancelled = request();
    assert_eq!(
        cancelled_prelude
            .get_or_build(&cancelled, Ok, || {
                assert!(cancelled.cancel_handle().cancel());
                cancelled.poll()?;
                Ok(input)
            })
            .err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    let recovered = request();
    assert!(
        cancelled_prelude
            .get_or_build(&recovered, Ok, || Ok(input))
            .is_ok_and(|actual| actual == input)
    );
    recovered.try_publish().unwrap();
}

#[test]
fn a_panicking_builder_resets_the_prelude_and_wakes_the_next_builder() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let db = SalsaDatabase::default();
    let input = ordinary_input(&db);
    let prelude = ImplicitPrelude::default();
    let panicking = request();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = prelude.get_or_build(&panicking, Ok, || -> Result<ModuleFile, CompilerError> {
            panic!("prelude construction panic");
        });
    }));
    assert!(result.is_err());

    let recovered = request();
    assert!(
        prelude
            .get_or_build(&recovered, Ok, || Ok(input))
            .is_ok_and(|actual| actual == input)
    );
    recovered.try_publish().unwrap();
}

#[test]
fn concurrent_callers_publish_one_prelude_input() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    let db = SalsaDatabase::default();
    let input = ordinary_input(&db);
    let prelude = Arc::new(ImplicitPrelude::default());
    let builds = Arc::new(AtomicUsize::new(0));
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();

    let first_prelude = Arc::clone(&prelude);
    let first_builds = Arc::clone(&builds);
    let first = std::thread::spawn(move || {
        let request = request();
        let result = first_prelude.get_or_build(&request, Ok, || {
            first_builds.fetch_add(1, Ordering::SeqCst);
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(input)
        });
        let published = request.try_publish();
        (result, published)
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();

    let second_prelude = Arc::clone(&prelude);
    let second_builds = Arc::clone(&builds);
    let second = std::thread::spawn(move || {
        let request = request();
        let result = second_prelude.get_or_build(&request, Ok, || {
            second_builds.fetch_add(1, Ordering::SeqCst);
            Ok(input)
        });
        let published = request.try_publish();
        (result, published)
    });
    wait_for_waiters(&prelude, 1);
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    release.send(()).unwrap();

    let (first_value, first_publication) = first.join().unwrap();
    assert!(first_value.is_ok_and(|actual| actual == input));
    assert_eq!(first_publication, Ok(()));
    let (second_value, second_publication) = second.join().unwrap();
    assert!(second_value.is_ok_and(|actual| actual == input));
    assert_eq!(second_publication, Ok(()));
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

#[test]
fn cancelling_a_waiter_wakes_it_without_disturbing_the_builder() {
    use std::sync::mpsc;
    use std::time::Duration;

    let db = SalsaDatabase::default();
    let input = ordinary_input(&db);
    let prelude = Arc::new(ImplicitPrelude::default());
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();

    let builder_prelude = Arc::clone(&prelude);
    let builder = std::thread::spawn(move || {
        let request = request();
        let result = builder_prelude.get_or_build(&request, Ok, || {
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(input)
        });
        let published = request.try_publish();
        (result, published)
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();

    let waiter_prelude = Arc::clone(&prelude);
    let waiter_request = request();
    let cancel = waiter_request.cancel_handle();
    let (finished, result) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let value = waiter_prelude.get_or_build(&waiter_request, Ok, || {
            panic!("a cancelled waiter must not become the builder")
        });
        let published = waiter_request.try_publish();
        finished.send((value, published)).unwrap();
    });
    wait_for_waiters(&prelude, 1);
    assert!(cancel.cancel());
    let (waiter_value, waiter_publication) = result.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(waiter_value.err(), Some(CompilerError::Cancelled));
    assert_eq!(waiter_publication, Err(CompilerError::Cancelled));
    waiter.join().unwrap();

    release.send(()).unwrap();
    let (builder_value, builder_publication) = builder.join().unwrap();
    assert!(builder_value.is_ok_and(|actual| actual == input));
    assert_eq!(builder_publication, Ok(()));
    let fresh = request();
    assert!(
        prelude
            .get_or_build(&fresh, Ok, || {
                panic!("the completed builder must remain published")
            })
            .is_ok_and(|actual| actual == input)
    );
    fresh.try_publish().unwrap();
}
