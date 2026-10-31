use super::*;
use crate::authority::prepare_capabilities;
use wizc::compiler_control::{CompilerLimits, CompilerUsage};

fn missing_path() -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "wizzy-cli-request-boundary-{}-{nonce}/missing.wzi",
        std::process::id()
    ))
}

fn missing_error(request: &CompilerRequest, path: &Path) -> CompilerError {
    match open_session_with_request(request, Some(path)) {
        Ok(_) => panic!("missing source unexpectedly opened"),
        Err(error) => error,
    }
}

fn render_missing(
    request: &CompilerRequest,
    path: &Path,
) -> Result<(String, String), CompilerError> {
    let error = missing_error(request, path);
    match publish_request_failure(request, Format::Human, error)? {
        PreparedFailure::Output(output) => Ok(output.into_parts()),
        PreparedFailure::Sarif(_) => unreachable!("human failure produced SARIF"),
    }
}

fn limits_for(usage: CompilerUsage) -> CompilerLimits {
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
}

#[test]
fn controlled_failure_messages_are_retired_before_publication() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let failure = failure_with_request(
        &request,
        "controlled-failure",
        format_args!("controlled failure"),
    )
    .unwrap();
    let prepared = publish_request_failure(&request, Format::Human, failure).unwrap();
    let PreparedFailure::Output(output) = prepared else {
        panic!("human failure produced SARIF")
    };
    assert_eq!(
        output.into_parts(),
        (String::new(), "error: controlled failure\n".to_string())
    );
    assert!(!request.cancel_handle().cancel());
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn missing_file_failure_has_exact_refusal_and_cancellation_boundaries() {
    let path = missing_path();
    assert!(!path.exists());

    let baseline = CompilerRequest::new(CompilerProfile::default());
    let (stdout, stderr) = render_missing(&baseline, &path).unwrap();
    let usage = baseline.usage();
    assert!(stdout.is_empty());
    assert!(stderr.starts_with("error: cannot read"), "{stderr}");
    assert!(stderr.contains("missing.wzi"), "{stderr}");
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert!(usage.answer_bytes > 0);
    assert!(!baseline.cancel_handle().cancel());

    let exact = CompilerRequest::new(limits_for(usage).validate().unwrap());
    assert_eq!(render_missing(&exact, &path).unwrap(), (stdout, stderr));
    assert_eq!(exact.usage(), usage);
    assert!(!exact.cancel_handle().cancel());

    for limits in [
        CompilerLimits {
            work: usage.work - 1,
            ..limits_for(usage)
        },
        CompilerLimits {
            storage: usage.storage - 1,
            ..limits_for(usage)
        },
        CompilerLimits {
            answer_bytes: usage.answer_bytes - 1,
            ..limits_for(usage)
        },
    ] {
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let error = match render_missing(&refused, &path) {
            Ok(_) => panic!("one-under request published"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let error = missing_error(&cancelled, &path);
    assert!(matches!(error, CompilerError::Load(_)));
    let before = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    let error = match publish_request_failure(&cancelled, Format::Human, error) {
        Ok(_) => panic!("cancelled request published"),
        Err(error) => error,
    };
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

fn manifest_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/fixtures/embedded/programs/authority")
        .join(name)
}

fn published_capabilities(
    request: &CompilerRequest,
    path: &Path,
    json: bool,
) -> Result<(String, String, bool), CompilerError> {
    let session = open_session_with_request(request, Some(path))?;
    let (output, incomplete) = prepare_capabilities(request, &session, json)?;
    request.try_publish()?;
    let (stdout, stderr) = output.into_parts();
    Ok((stdout, stderr, incomplete))
}

#[test]
fn capabilities_loading_aggregation_retirement_and_output_share_exact_limits() {
    let path = manifest_fixture("g053_manifest_rich_facts.wzi");
    for json in [false, true] {
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = published_capabilities(&baseline, &path, json).unwrap();
        assert!(expected.1.is_empty());
        assert!(!expected.2);
        if json {
            let value: serde_json::Value = serde_json::from_str(&expected.0).unwrap();
            assert_eq!(value["program"]["inferred"], serde_json::json!([]));
            assert_eq!(value["program"]["declarations"][0]["name"], "main");
        } else {
            for text in [
                "g053_manifest_rich_facts.answer at ",
                "Declared authority: io",
                "Reserved headroom: io",
                "Cleanup forwards: T",
                "<prelude>",
                "g053_manifest_rich_facts.output at ",
                crate::queries::SUSPENSION_NOTE,
            ] {
                assert!(
                    expected.0.contains(text),
                    "missing {text:?}: {}",
                    expected.0
                );
            }
        }
        let usage = baseline.usage();
        assert!(usage.operation_source_bytes > 0);
        assert!(usage.modules > 0);
        assert!(usage.work > 0 && usage.storage > 0 && usage.answer_bytes > 0);
        let exact = CompilerRequest::new(limits_for(usage).validate().unwrap());
        assert_eq!(
            published_capabilities(&exact, &path, json).unwrap(),
            expected
        );
        assert_eq!(exact.usage(), usage);
        for limits in [
            CompilerLimits {
                work: usage.work - 1,
                ..limits_for(usage)
            },
            CompilerLimits {
                storage: usage.storage - 1,
                ..limits_for(usage)
            },
            CompilerLimits {
                answer_bytes: usage.answer_bytes - 1,
                ..limits_for(usage)
            },
        ] {
            let refused = CompilerRequest::new(limits.validate().unwrap());
            let error = published_capabilities(&refused, &path, json)
                .expect_err("one-under request published");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            let stopped = refused.usage();
            assert_eq!(
                published_capabilities(&refused, &path, json).err(),
                Some(error.clone())
            );
            assert_eq!(refused.usage(), stopped);
            assert_eq!(refused.try_publish(), Err(error));
        }
        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            published_capabilities(&cancelled, &path, json),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        let interrupted = CompilerRequest::new(CompilerProfile::default());
        let session = open_session_with_request(&interrupted, Some(&path)).unwrap();
        let (output, incomplete) = prepare_capabilities(&interrupted, &session, json).unwrap();
        assert!(!incomplete);
        let before = interrupted.usage();
        assert!(interrupted.cancel_handle().cancel());
        assert_eq!(interrupted.try_publish(), Err(CompilerError::Cancelled));
        assert_eq!(interrupted.usage(), before);
        drop(output);
    }
}

#[test]
fn capabilities_preserve_incomplete_lower_bounds_and_ordinary_load_failure() {
    let path = manifest_fixture("an_unresolved_call_says_the_manifest_may_understate-01.wzi");
    for json in [false, true] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let (stdout, stderr, incomplete) = published_capabilities(&request, &path, json).unwrap();
        assert!(incomplete);
        assert!(stderr.is_empty());
        assert!(stdout.contains("could not resolve"), "{stdout}");
        if json {
            let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
            assert_eq!(
                value["program"]["declarations"][0]["callable"]["unknown"],
                true
            );
        } else {
            assert!(stdout.contains("lower bounds"));
        }
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let path = missing_path();
    assert!(matches!(
        published_capabilities(&request, &path, true),
        Err(CompilerError::Load(_))
    ));
    assert!(request.cancel_handle().cancel());
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}
