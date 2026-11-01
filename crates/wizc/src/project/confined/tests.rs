use super::*;

use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};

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
fn parent_components_resolve_lexically_in_the_root_and_the_path() {
    let directory = std::env::current_dir().expect("workspace directory");
    let name = directory.file_name().expect("a named workspace");
    for spelling in [
        std::path::PathBuf::from("..").join(name),
        directory.join("..").join(name),
        directory.clone(),
    ] {
        let root = super::ConfinedSourceRoot::open(&spelling).expect("confined workspace");
        for path in [
            std::path::PathBuf::from("inside.wzi"),
            std::path::PathBuf::from("src")
                .join("..")
                .join("inside.wzi"),
            directory.join("src").join("..").join("inside.wzi"),
            std::path::PathBuf::from("..").join(name).join("inside.wzi"),
        ] {
            assert_eq!(
                root.relative(&path).unwrap(),
                std::path::Path::new("inside.wzi"),
                "{spelling:?} {path:?}"
            );
            let request = CompilerRequest::new(CompilerProfile::default());
            assert_eq!(
                root.relative_with_request(&request, &path).unwrap(),
                std::path::Path::new("inside.wzi"),
                "{spelling:?} {path:?}"
            );
            request.try_publish().unwrap();
        }
        for path in [
            directory.join("..").join("outside.wzi"),
            std::path::PathBuf::from("..").join("outside.wzi"),
            std::path::PathBuf::from("src")
                .join("..")
                .join("..")
                .join("outside.wzi"),
        ] {
            assert_eq!(
                root.admit(&path).unwrap_err().code,
                "outside-root",
                "{path:?}"
            );
            let request = CompilerRequest::new(CompilerProfile::default());
            let error = root.admit_with_request(&request, &path).unwrap_err();
            let CompilerError::Load(load) = &error else {
                panic!("outside path is a load error: {error:?}")
            };
            assert_eq!(load.code, "outside-root", "{path:?}");
            assert_eq!(request.try_publish(), Err(error.clone()));
        }
    }
}

#[test]
fn an_inner_parent_component_has_exact_request_boundaries() {
    let directory = std::env::current_dir().expect("workspace directory");
    let path = std::path::PathBuf::from("src")
        .join("..")
        .join("inside.wzi");
    let root = super::ConfinedSourceRoot::open(&directory).expect("confined workspace");
    let measured = CompilerRequest::new(CompilerProfile::default());
    root.admit_with_request(&measured, &path).unwrap();
    let usage = measured.usage();

    let plain = CompilerRequest::new(CompilerProfile::default());
    root.admit_with_request(&plain, std::path::Path::new("inside.wzi"))
        .unwrap();
    assert!(usage.work > plain.usage().work);

    let exact = request(usage.work, usage.storage, usage.diagnostics);
    root.admit_with_request(&exact, &path).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage, usage.diagnostics),
        request(usage.work, usage.storage - 1, usage.diagnostics),
    ] {
        let error = root.admit_with_request(&limited, &path).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.try_publish(), Err(error));
    }
}
