use super::*;

use crate::queries::limits::ResidentUsage;

fn cancel_second_membership(
    request: &CompilerRequest,
    calls: &std::cell::Cell<usize>,
    boundary: &std::cell::Cell<u64>,
) -> Result<Vec<bool>, CompilerError> {
    collect_program_membership_with_request(request, 2, |_| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            boundary.set(request.usage().work);
            assert!(request.cancel_handle().cancel());
            return Err(CompilerError::Cancelled);
        }
        Ok(true)
    })
}

fn resident_usage(service: &Service) -> ResidentUsage {
    let request = CompilerRequest::new(CompilerProfile::default());
    let usage = ResidentUsage::measure(
        &request,
        service
            .sessions()
            .map(|session| session.retained_input_usage_with_request(&request)),
        resident_target_text_bytes(
            &request,
            service.programs.iter().map(|program| &program.target),
        )
        .unwrap(),
        &service.buffers,
    )
    .unwrap();
    request.try_publish().unwrap();
    usage
}

fn one_buffer_usage(file: &str, source: &str) -> ResidentUsage {
    let mut service = Service::new();
    service.open_buffer(file, source.to_string()).unwrap();
    resident_usage(&service)
}

#[test]
fn program_membership_prepays_partial_collection_retirement() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let calls = std::cell::Cell::new(0);
    let boundary = std::cell::Cell::new(0);
    assert_eq!(
        cancel_second_membership(&measured, &calls, &boundary),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(calls.get(), 2);
    let boundary = boundary.get();
    assert!(boundary > 2);
    assert_eq!(measured.usage().work, boundary);
    assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

    let exact = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: boundary,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let exact_boundary = std::cell::Cell::new(0);
    assert_eq!(
        cancel_second_membership(&exact, &calls, &exact_boundary),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(calls.get(), 2);
    assert_eq!(exact_boundary.get(), boundary);
    assert_eq!(exact.usage().work, boundary);
    assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

    let one_under = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: boundary - 1,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let refused_boundary = std::cell::Cell::new(0);
    let error = cancel_second_membership(&one_under, &calls, &refused_boundary).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(calls.get(), 1);
    assert_eq!(refused_boundary.get(), 0);
    assert_eq!(one_under.usage().work, boundary - 1);
    assert_eq!(one_under.try_publish(), Err(error));

    let no_shell = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: 0,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let no_boundary = std::cell::Cell::new(0);
    let error = cancel_second_membership(&no_shell, &calls, &no_boundary).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(calls.get(), 0);
    assert_eq!(
        no_shell.usage(),
        wizc::compiler_control::CompilerUsage::default()
    );
    assert_eq!(no_shell.try_publish(), Err(error));
}

#[test]
fn transferred_query_collections_have_exact_and_cancelled_boundaries() {
    let run = |request: &CompilerRequest| {
        let mut output = Vec::new();
        let mut capacity = 0;
        append_transferred_values(request, &mut output, &mut capacity, vec![1, 2])?;
        Ok::<_, CompilerError>(output)
    };

    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(run(&measured).unwrap(), [1, 2]);
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(run(&exact).unwrap(), [1, 2]);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limits in [
        wizc::compiler_control::CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        },
        wizc::compiler_control::CompilerLimits {
            work: usage.work,
            storage: usage.storage - 1,
            ..wizc::compiler_control::CompilerLimits::V1
        },
    ] {
        let request = CompilerRequest::new(limits.validate().unwrap());
        let error = run(&request).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(request.poll(), Err(error.clone()));
        assert_eq!(request.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(run(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(
        cancelled.usage(),
        wizc::compiler_control::CompilerUsage::default()
    );
}

#[test]
fn resident_service_limits_admit_exactly_each_dimension() {
    let file = "untitled:resident-exact";
    let source = "fn main() {}\n";
    let mut service = Service::new();
    service.open_buffer(file, source.to_string()).unwrap();
    let usage = one_buffer_usage(file, source);
    let exact = ServiceLimits {
        programs: usage.programs,
        program_modules: usage.program_modules,
        program_text_bytes: usage.program_text_bytes,
        buffers: usage.buffers,
        buffer_text_bytes: usage.buffer_text_bytes,
    };

    let request = CompilerRequest::new(CompilerProfile::default());
    exact
        .admit(
            &request,
            service
                .sessions()
                .map(|session| session.retained_input_usage_with_request(&request)),
            resident_target_text_bytes(
                &request,
                service.programs.iter().map(|program| &program.target),
            )
            .unwrap(),
            &service.buffers,
        )
        .unwrap();
    request.try_publish().unwrap();

    for (name, limits) in [
        (
            "program targets",
            ServiceLimits {
                programs: exact.programs - 1,
                ..exact
            },
        ),
        (
            "program modules",
            ServiceLimits {
                program_modules: exact.program_modules - 1,
                ..exact
            },
        ),
        (
            "program text bytes",
            ServiceLimits {
                program_text_bytes: exact.program_text_bytes - 1,
                ..exact
            },
        ),
        (
            "buffers",
            ServiceLimits {
                buffers: exact.buffers - 1,
                ..exact
            },
        ),
        (
            "buffer text bytes",
            ServiceLimits {
                buffer_text_bytes: exact.buffer_text_bytes - 1,
                ..exact
            },
        ),
    ] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = limits
            .admit(
                &request,
                service
                    .sessions()
                    .map(|session| session.retained_input_usage_with_request(&request)),
                resident_target_text_bytes(
                    &request,
                    service.programs.iter().map(|program| &program.target),
                )
                .unwrap(),
                &service.buffers,
            )
            .unwrap_err();
        assert!(error.to_string().contains(name));
    }
}

#[test]
fn resident_refusal_and_panic_preserve_state_and_close_releases_capacity() {
    let first = "untitled:resident-first";
    let second = "untitled:resident-other";
    let source = "fn main() {}\n";
    let usage = one_buffer_usage(first, source);
    let limits = ServiceLimits {
        programs: usage.programs,
        program_modules: usage.program_modules,
        program_text_bytes: usage.program_text_bytes,
        buffers: usage.buffers,
        buffer_text_bytes: usage.buffer_text_bytes,
    };
    let mut service = Service::with_limits(limits);
    service.open_buffer(first, source.to_string()).unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let refused = service.open_buffer_prepared_with_request(
        &request,
        second,
        source.to_string(),
        || -> Result<(), QueryError> { panic!("resident refusal reached the callback") },
    );
    let refused = publish_prepared_query(&request, refused).unwrap_err();
    assert!(refused.to_string().contains("resident service state"));
    assert!(service.session_of(first).is_some());
    assert!(service.session_of(second).is_none());

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        service.open_buffer_with_request(&cancelled, second, source.to_string()),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert!(service.session_of(first).is_some());
    assert!(service.session_of(second).is_none());

    service.close(first).unwrap();
    service.open_buffer(second, source.to_string()).unwrap();
    assert!(service.session_of(first).is_none());
    assert!(service.session_of(second).is_some());

    let roomy = ServiceLimits {
        programs: limits.programs * 2,
        program_modules: limits.program_modules * 2,
        program_text_bytes: limits.program_text_bytes * 2,
        buffers: limits.buffers * 2,
        buffer_text_bytes: limits.buffer_text_bytes * 2,
    };
    let mut panicking = Service::with_limits(roomy);
    panicking.open_buffer(first, source.to_string()).unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = panicking.open_buffer_prepared_with_request(
            &request,
            second,
            source.to_string(),
            || -> Result<(), QueryError> { panic!("renderer panic") },
        );
    }));
    assert!(panic.is_err());
    assert!(panicking.session_of(first).is_some());
    assert!(panicking.session_of(second).is_none());
}

#[test]
fn resident_limits_count_and_rollback_spare_versions_across_edits() {
    let file = "untitled:resident-spare";
    let tiny = "fn main() {}\n";
    let small = "// small\nfn main() {}\n";
    let large = format!("// {}\nfn main() {{}}\n", "x".repeat(256));
    let tiny_usage = one_buffer_usage(file, tiny);
    let small_usage = one_buffer_usage(file, small);
    let large_usage = one_buffer_usage(file, &large);

    let mut service = Service::with_limits(ServiceLimits {
        programs: tiny_usage.programs,
        program_modules: tiny_usage.program_modules,
        program_text_bytes: tiny_usage.program_text_bytes,
        buffers: tiny_usage.buffers,
        buffer_text_bytes: u64::MAX,
    });
    service.open_buffer(file, tiny.to_string()).unwrap();
    let roots = service.programs[0].session.retained().arenas.roots;
    let refused = service.open_buffer(file, large.clone()).unwrap_err();
    assert!(refused.to_string().contains("program modules"));
    assert_eq!(resident_usage(&service), tiny_usage);
    assert_eq!(service.programs[0].session.retained().arenas.roots, roots);

    service.limits = ServiceLimits {
        programs: 1,
        program_modules: large_usage.program_modules * 2,
        program_text_bytes: large_usage.program_text_bytes * 2,
        buffers: 1,
        buffer_text_bytes: u64::MAX,
    };

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let cancel = cancelled.cancel_handle();
    assert_eq!(
        service.open_buffer_prepared_with_request(
            &cancelled,
            file,
            large.clone(),
            || -> Result<(), QueryError> {
                assert!(cancel.cancel());
                Ok(())
            },
        ),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    drop(cancelled);
    assert_eq!(resident_usage(&service), tiny_usage);
    assert_eq!(service.programs[0].session.retained().arenas.roots, roots);

    let panicking = CompilerRequest::new(CompilerProfile::default());
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = service.open_buffer_prepared_with_request(
            &panicking,
            file,
            large.clone(),
            || -> Result<(), QueryError> { panic!("renderer panic") },
        );
    }));
    assert!(panic.is_err());
    drop(panicking);
    assert_eq!(resident_usage(&service), tiny_usage);
    assert_eq!(service.programs[0].session.retained().arenas.roots, roots);

    service.open_buffer(file, large.clone()).unwrap();
    service.open_buffer(file, small.to_string()).unwrap();
    let first_shrink = resident_usage(&service);
    let target_bytes = u64::try_from(file.len()).unwrap();
    assert_eq!(
        first_shrink.program_modules,
        large_usage.program_modules + small_usage.program_modules
    );
    assert_eq!(
        first_shrink.program_text_bytes,
        large_usage.program_text_bytes + small_usage.program_text_bytes - target_bytes
    );

    service.limits.program_modules = small_usage.program_modules + tiny_usage.program_modules;
    service.limits.program_text_bytes =
        small_usage.program_text_bytes + tiny_usage.program_text_bytes - target_bytes;
    service.open_buffer(file, tiny.to_string()).unwrap();
    let second_shrink = resident_usage(&service);
    assert_eq!(
        second_shrink.program_modules,
        service.limits.program_modules
    );
    assert_eq!(
        second_shrink.program_text_bytes,
        service.limits.program_text_bytes
    );
    assert!(second_shrink.program_text_bytes < first_shrink.program_text_bytes);
}
