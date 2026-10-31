use std::fmt;

use crate::compiler_control::{
    CompilerError, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
};

use super::identity::file_key_for;
use super::{
    ModuleData, PRELUDE, analyze_source, is_virtual_uri, path_display_with_request, prepare_path,
    replace_file_name_with_request, with_prelude,
};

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
    super::check_modules_inner(request.control(), modules, 0, None)?
        .prepare_publish(request.control(), request.poll())
        .map(|ready| ready.publish())
}

#[test]
fn path_display_precharges_its_owned_text() {
    let path = std::path::Path::new("src/astral-😀.wzi");
    let measured = CompilerRequest::new(CompilerProfile::default());
    let shown = path_display_with_request(&measured, path).unwrap();
    assert_eq!(shown, path.to_string_lossy());
    let usage = measured.usage();
    measured.try_publish().unwrap();
    drop(shown);

    let exact = request(usage.work, usage.storage, CompilerLimits::V1.diagnostics);
    let shown = path_display_with_request(&exact, path).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(shown);

    let one_under = request(
        usage.work - 1,
        usage.storage,
        CompilerLimits::V1.diagnostics,
    );
    let error = path_display_with_request(&one_under, path).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = request(usage.work, usage.storage, CompilerLimits::V1.diagnostics);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        path_display_with_request(&cancelled, path),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[cfg(unix)]
#[test]
fn path_display_preserves_platform_lossy_spelling() {
    use std::os::unix::ffi::OsStrExt;

    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"src/bad\xff.wzi"));
    let request = CompilerRequest::new(CompilerProfile::default());
    let shown = path_display_with_request(&request, path).unwrap();
    assert_eq!(shown, path.to_string_lossy());
    request.try_publish().unwrap();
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
    let load = super::LoadError::unreadable_with_control(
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
        super::LoadError::outside_root_with_control(request.control(), path, root)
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
    let error = super::loading::LoadFailureMode::Recover.resolve(&recoverable, build(&recoverable));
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
    let expected = build(&measured).unwrap();
    assert_eq!(expected.code, "missing-buffer");
    assert_eq!(expected.path, file);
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

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(build(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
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
    let expected = super::local_imports(&measured, module.ast()).unwrap();
    assert_eq!(expected, ["alpha", "beta"]);
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    assert_eq!(super::local_imports(&exact, module.ast()), Ok(expected));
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
fn replacing_a_file_name_has_exact_request_boundaries() {
    let path = std::path::Path::new("root/old.wzi");
    let file_name = std::ffi::OsStr::new("new.wzi");
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = replace_file_name_with_request(&measured, path, file_name).unwrap();
    assert_eq!(expected, std::path::Path::new("root/new.wzi"));
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 21,
            storage: 84,
            ..CompilerUsage::default()
        }
    );

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    assert_eq!(
        replace_file_name_with_request(&exact, path, file_name),
        Ok(expected)
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage, usage.diagnostics),
        request(usage.work, usage.storage - 1, usage.diagnostics),
    ] {
        let error = replace_file_name_with_request(&limited, path, file_name).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.usage(), CompilerUsage::default());
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = request(usage.work, usage.storage, usage.diagnostics);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        replace_file_name_with_request(&cancelled, path, file_name),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn a_failed_path_allocation_stops_the_request() {
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        prepare_path(&request, usize::MAX).unwrap_err(),
        CompilerError::AllocationFailed
    );
    assert_eq!(request.usage(), CompilerUsage::default());
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(
        prepare_path(&request, 4).unwrap_err(),
        CompilerError::AllocationFailed
    );
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));
}

#[cfg(windows)]
#[test]
fn confined_sources_reject_windows_namespaces_before_filesystem_access() {
    for path in [
        r"\\server\share\source.wzi",
        r"\\?\UNC\server\share\source.wzi",
        r"\\.\COM1",
        r"\\?\C:\repo\source.wzi",
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\source.wzi",
        r"C:source.wzi",
    ] {
        assert!(
            super::forbidden_windows_path(std::path::Path::new(path)),
            "{path}"
        );
    }
    assert!(!super::forbidden_windows_path(std::path::Path::new(
        r"C:\repo\source.wzi"
    )));
    assert!(!super::forbidden_windows_path(std::path::Path::new(
        r"src\source.wzi"
    )));
    assert_eq!(
        super::confined_relative(
            std::path::Path::new(r"C:\REPO\src\source.wzi"),
            std::path::Path::new(r"c:\repo"),
        ),
        Ok(std::path::PathBuf::from(r"src\source.wzi"))
    );
    assert!(
        super::confined_relative(
            std::path::Path::new(r"C:\repository\source.wzi"),
            std::path::Path::new(r"c:\repo"),
        )
        .is_err()
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn confined_request_admission_owns_its_outside_root_error() {
    let directory = std::env::current_dir().expect("workspace directory");
    let outside = directory
        .parent()
        .expect("workspace has a parent")
        .join("outside.wzi");
    let root = super::ConfinedSourceRoot::open(&directory).expect("confined workspace");
    let request = crate::compiler_control::CompilerRequest::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let error = root
        .admit_with_request(&request, &outside)
        .expect_err("outside path");
    let crate::compiler_control::CompilerError::Load(load) = &error else {
        panic!("outside path is a load error: {error:?}")
    };
    assert_eq!(load.code, "outside-root");
    assert_eq!(load.path, outside.display().to_string());
    assert!(request.usage().work > 0);
    assert!(request.usage().storage > 0);
    assert_eq!(request.try_publish(), Err(error.clone()));

    let ordinary = root.admit(&outside).expect_err("ordinary outside path");
    assert_eq!(ordinary, load.clone());
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn confined_relative_paths_have_exact_request_boundaries() {
    let directory = std::env::current_dir().expect("workspace directory");
    let path = std::path::Path::new("inside.wzi");
    let root = super::ConfinedSourceRoot::open(&directory).expect("confined workspace");
    root.admit(path).unwrap();
    let measured = CompilerRequest::new(CompilerProfile::default());
    root.admit_with_request(&measured, path).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    root.admit_with_request(&exact, path).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage, usage.diagnostics),
        request(usage.work, usage.storage - 1, usage.diagnostics),
    ] {
        let error = root.admit_with_request(&limited, path).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = request(usage.work, usage.storage, usage.diagnostics);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        root.admit_with_request(&cancelled, path),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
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
    assert!(super::is_virtual_uri_with_budget(measured.control(), uri).unwrap());
    assert_eq!(
        measured.usage(),
        CompilerUsage {
            work: 20,
            ..CompilerUsage::default()
        }
    );

    let exact = request(20, 0, 0);
    assert!(super::is_virtual_uri_with_budget(exact.control(), uri).unwrap());
    assert_eq!(exact.usage(), measured.usage());
    exact.try_publish().unwrap();

    let one_under = request(19, 0, 0);
    let error = super::is_virtual_uri_with_budget(one_under.control(), uri).unwrap_err();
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

/// The loader's contract, checked without a filesystem: a filename whose
/// stem is not valid Unicode is `invalid-module-path`, never a lossy name.
#[cfg(unix)]
#[test]
fn a_non_unicode_stem_is_an_invalid_module_path() {
    use std::os::unix::ffi::OsStrExt;

    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"src/bad\xff.wzi"));
    let error = super::module_name(path).expect_err("no module identity");
    assert_eq!(error.code, "invalid-module-path");
    assert_eq!(
        super::module_name(std::path::Path::new("src/good.wzi")).expect("a stem"),
        "good"
    );
}
