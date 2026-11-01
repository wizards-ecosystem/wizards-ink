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
fn replacing_a_file_name_has_exact_request_boundaries() {
    let path = std::path::Path::new("root/old.wzi");
    let file_name = std::ffi::OsStr::new("new.wzi");
    let measured = CompilerRequest::new(CompilerProfile::default());
    let baseline = replace_file_name_with_request(&measured, path, file_name).unwrap();
    assert_eq!(baseline, std::path::Path::new("root/new.wzi"));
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
        Ok(baseline)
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
