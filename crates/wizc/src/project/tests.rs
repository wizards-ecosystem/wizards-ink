use std::fmt;

use crate::compiler_control::{
    CompilerError, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
};

use super::identity::file_key_for;
use super::{ModuleData, PRELUDE, analyze_source, is_virtual_uri, with_prelude};

fn request(work: u64, storage: u64, diagnostics: u64) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work,
            storage,
            diagnostics,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn check_filename(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<crate::check::Checked, CompilerError> {
    super::analysis::check_loaded(request.control(), modules, 0, None)?
        .prepare_publish(request.control(), request.poll())
        .map(|ready| ready.publish())
}

#[test]
fn controlled_io_errors_do_not_format_host_payloads() {
    #[derive(Debug)]
    struct HostPayload;

    impl fmt::Display for HostPayload {
        fn fmt(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("host error payload was formatted")
        }
    }

    impl std::error::Error for HostPayload {}

    let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, HostPayload);
    let request = CompilerRequest::new(CompilerProfile::default());
    let load = super::LoadError::unreadable_in(
        request.control(),
        std::path::Path::new("main.wzi"),
        &error,
    )
    .unwrap();
    assert_eq!(load.path, "main.wzi");
    assert_eq!(load.message, "cannot read main.wzi: permission denied");
    request.try_publish().unwrap();
}

#[test]
fn controlled_load_error_text_has_exact_failure_and_stop_boundaries() {
    let path = std::path::Path::new("workspace/main.wzi");
    let root = std::path::Path::new("workspace/root");
    let build = |request: &CompilerRequest| {
        super::LoadError::outside_root_in(request.control(), path, root)
    };

    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = build(&measured).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    assert_eq!(build(&exact), Ok(expected));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage, usage.diagnostics),
        request(usage.work, usage.storage - 1, usage.diagnostics),
    ] {
        let error = build(&limited).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let recoverable = CompilerRequest::new(CompilerProfile::default());
    let error = super::loading::LoadFailureMode::Recover
        .resolve(recoverable.control(), build(&recoverable));
    assert!(matches!(error, CompilerError::Load(_)));
    assert_eq!(recoverable.poll(), Ok(()));
    recoverable.try_publish().unwrap();

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(build(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn missing_buffer_error_has_exact_and_sticky_request_boundaries() {
    let file = "untitled:missing.wzi";
    let build =
        |request: &CompilerRequest| super::LoadError::missing_buffer_with_request(request, file);

    let measured = CompilerRequest::new(CompilerProfile::default());
    let baseline = build(&measured).unwrap();
    assert_eq!(baseline.code, "missing-buffer");
    assert_eq!(baseline.path, file);
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    assert_eq!(build(&exact), Ok(baseline));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage, usage.diagnostics),
        request(usage.work, usage.storage - 1, usage.diagnostics),
    ] {
        let error = build(&limited).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(build(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn a_type_import_under_std_loads_no_project_module() {
    let module = analyze_source(
        "main",
        "main.wzi",
        "import std.Foo
import alpha.Beta
"
        .to_string(),
    )
    .unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        super::local_imports(&request, module.ast()).unwrap(),
        ["alpha"]
    );
}

#[test]
fn local_import_owners_have_exact_partial_and_cancelled_boundaries() {
    let module = analyze_source(
        "main",
        "main.wzi",
        "import alpha\nimport beta\n".to_string(),
    )
    .unwrap();
    let measured = CompilerRequest::new(CompilerProfile::default());
    let baseline = super::local_imports(&measured, module.ast()).unwrap();
    assert_eq!(baseline, ["alpha", "beta"]);
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    assert_eq!(super::local_imports(&exact, module.ast()), Ok(baseline));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage, usage.diagnostics),
        request(usage.work, usage.storage - 1, usage.diagnostics),
    ] {
        let error = super::local_imports(&limited, module.ast()).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        super::local_imports(&cancelled, module.ast()),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn filename_diagnostics_publish_end_to_end() {
    let modules = with_prelude(vec![
        analyze_source("main", "BadName.wzi", "fn main() {}".to_string()).unwrap(),
    ])
    .unwrap();
    let measured = CompilerRequest::new(CompilerProfile::default());
    let checked = check_filename(&measured, &modules).unwrap();
    let diagnostic = checked.module_tables()[0]
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "noncanonical-name")
        .unwrap();
    assert!(diagnostic.message.contains("bad_name.wzi"));
    checked.retire_with_request(&measured).unwrap();
    measured.try_publish().unwrap();

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        check_filename(&cancelled, &modules),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn filename_diagnostic_appends_after_checker_diagnostics() {
    let modules = with_prelude(vec![
        analyze_source("main", "BadName.wzi", "fn main() { missing }".to_string()).unwrap(),
    ])
    .unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    let checked = check_filename(&request, &modules).unwrap();
    let diagnostics = &checked.module_tables()[0].diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "noncanonical-name")
    );
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic.code != "noncanonical-name"
            && diagnostic.severity == crate::diagnostics::Severity::Error
    }));
    checked.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn virtual_filename_classification_charges_its_exact_work() {
    let uri = "untitled:Buffer";
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert!(super::identity::is_virtual_uri_in(measured.control(), uri).unwrap());
    assert_eq!(
        measured.usage(),
        CompilerUsage {
            work: 20,
            ..CompilerUsage::default()
        }
    );

    let exact = request(20, 0, 0);
    assert!(super::identity::is_virtual_uri_in(exact.control(), uri).unwrap());
    assert_eq!(exact.usage(), measured.usage());
    exact.try_publish().unwrap();

    let one_under = request(19, 0, 0);
    let error = super::identity::is_virtual_uri_in(one_under.control(), uri).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, 19);
    assert_eq!(one_under.poll(), Err(error.clone()));
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn file_identity_follows_the_target_filesystem() {
    assert_eq!(
        file_key_for(r".\A\b.wzi", true),
        file_key_for("a/b.wzi", true)
    );
    assert_ne!(
        file_key_for(r"A\b.wzi", false),
        file_key_for("a/b.wzi", false)
    );
    assert_ne!(
        file_key_for("A/b.wzi", false),
        file_key_for("a/b.wzi", false)
    );
    assert_eq!(
        file_key_for("A/./nested//file.wzi/", true),
        file_key_for("a/nested/file.wzi", true)
    );
    assert_eq!(
        file_key_for("A/./nested//file.wzi/", false),
        file_key_for("A/nested/file.wzi", false)
    );
}

#[test]
fn a_virtual_uri_is_not_rewritten_as_a_path() {
    assert!(is_virtual_uri("untitled:Untitled-1"));
    assert!(is_virtual_uri("vscode-notebook-cell:/Book/Cell%201"));
    assert!(!is_virtual_uri("file:///tmp/main.wzi"));
    assert!(!is_virtual_uri("C:/src/main.wzi"));
    assert_ne!(
        file_key_for("untitled:Buffer", true),
        file_key_for("untitled:buffer", true)
    );
}

#[test]
fn the_prelude_display_name_and_path_cannot_forge_prelude_status() {
    let user = analyze_source(
        PRELUDE,
        PRELUDE,
        "fn main() { let numbers: List<Int> = filled(1, 7) }\n".to_string(),
    )
    .unwrap();
    assert!(!user.is_prelude());

    let modules = with_prelude(vec![user]).unwrap();
    assert_eq!(modules.len(), 2);
    assert!(!modules[0].is_prelude());
    assert!(modules[1].is_prelude());

    let checked =
        crate::check::check_program(&[(PRELUDE.to_string(), modules[0].ast())], 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
}
