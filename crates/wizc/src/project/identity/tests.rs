use super::*;

use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
};

#[test]
fn ordinary_and_controlled_identity_keep_filesystem_and_uri_spelling_contracts() {
    for (file, windows, expected) in [
        ("", false, "p\0"),
        (".", true, "p\0"),
        ("A/./nested//file.wzi/", false, "p\0A/nested/file.wzi"),
        ("A/./nested//file.wzi/", true, "p\0a/nested/file.wzi"),
        (r".\A\b.wzi", true, "p\0a/b.wzi"),
        (r"A\b.wzi", false, "p\0A\\b.wzi"),
        ("a/../b", true, "p\0a/../b"),
        ("/a/../b", false, "p\0/a/../b"),
        ("///A//B/", false, "p\0//A/B"),
        (r"\\Server\Share\A", true, "p\0//server/share/a"),
        ("//", true, "p\0//"),
        ("/", false, "p\0/"),
        ("C:/", true, "p\0c:/"),
        ("C:/./", true, "p\0c:/"),
        ("C:/", false, "p\0C:"),
        ("C:/part:/", true, "p\0c:/part:/"),
        ("1:/", true, "p\u{0}1:/"),
        ("C:part", true, "p\0c:part"),
        ("\u{c4}/A", true, "p\0\u{c4}/a"),
        ("file:///A/./B", false, "p\0file:/A/B"),
        ("FILE:///A/./B", true, "p\0file:/a/b"),
        (
            "untitled:Buffer/../A\\B",
            true,
            "u\0untitled:Buffer/../A\\B",
        ),
        (
            "vscode-notebook-cell:/Book/Cell%201",
            false,
            "u\0vscode-notebook-cell:/Book/Cell%201",
        ),
    ] {
        let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        assert_eq!(
            file_key_for(file, windows),
            expected,
            "{file:?}, windows={windows}"
        );
        assert_eq!(
            file_key_for_with_budget(&meter, file, windows).unwrap(),
            expected
        );
    }
    for (text, expected) in [
        ("untitled:Buffer", true),
        ("a+b.c-d:Value", true),
        ("C:/main.wzi", false),
        ("x:Value", false),
        ("file:/main.wzi", false),
        ("FILE:/main.wzi", false),
        (":empty", false),
        ("1scheme:value", false),
        ("bad_scheme:value", false),
        ("\u{e9}scheme:value", false),
    ] {
        assert_eq!(is_virtual_uri(text), expected);
    }
}

#[test]
fn empty_identity_has_exact_scan_and_copy_limits_with_sticky_refusal() {
    for windows in [false, true] {
        for (work, storage, succeeds) in [(7, 4, true), (6, 4, false), (7, 3, false)] {
            let meter = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = file_key_for_with_budget(&meter, "", windows);
            if succeeds {
                assert_eq!(result.unwrap(), "p\0");
                assert_eq!(
                    meter.usage(),
                    CompilerUsage {
                        work: 7,
                        storage: 4,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                let error = result.expect_err("whole identity required");
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(
                    file_key_for_with_budget(&meter, "", windows),
                    Err(error.clone())
                );
                assert_eq!(meter.try_publish(), Err(error));
            }
        }
    }
    let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(meter.cancel_handle().cancel());
    assert_eq!(
        file_key_with_budget(&meter, "untitled:Buffer"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(meter.usage(), CompilerUsage::default());
}

#[test]
fn same_file_retires_both_temporary_keys_at_exact_limits() {
    let left = "src/./main.wzi";
    let right = "src/main.wzi";
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(same_file_with_request(&measured, left, right), Ok(true));
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(same_file_with_request(&exact, left, right), Ok(true));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = same_file_with_request(&one_under, left, right).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, usage.work - 1);
    assert_eq!(one_under.poll(), Err(error.clone()));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        same_file_with_request(&cancelled, left, right),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn shared_file_key_retires_its_temporary_string_at_exact_limits() {
    let file = "src/main.wzi";
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = file_key_arc_with_request(&measured, file).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(file_key_arc_with_request(&exact, file), Ok(expected));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = file_key_arc_with_request(&one_under, file).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, usage.work - 1);
    assert_eq!(one_under.poll(), Err(error.clone()));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        file_key_arc_with_request(&cancelled, file),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn virtual_uri_classification_has_exact_cumulative_limits_and_sticky_stops() {
    let uri = "untitled:Buffer";
    let limits = |work| {
        CompilerLimits {
            work,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };

    let exact = CompilerControl::new(limits(40));
    assert_eq!(is_virtual_uri_with_budget(&exact, uri), Ok(true));
    assert_eq!(is_virtual_uri_with_budget(&exact, uri), Ok(true));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 40,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let one_under = CompilerControl::new(limits(39));
    assert_eq!(is_virtual_uri_with_budget(&one_under, uri), Ok(true));
    let error = is_virtual_uri_with_budget(&one_under, uri).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, 39);
    assert_eq!(
        is_virtual_uri_with_budget(&one_under, uri),
        Err(error.clone())
    );
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerControl::new(limits(20));
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        is_virtual_uri_with_budget(&cancelled, uri),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn nonempty_path_text_prepays_string_retirement_before_allocation() {
    use std::path::Path;

    use crate::compiler_control::{CompilerProfile, CompilerRequest};

    let path = Path::new("x");
    let exact_limits = CompilerLimits {
        work: 4,
        storage: 4,
        ..CompilerLimits::V1
    };
    let exact = CompilerRequest::new(exact_limits.validate().unwrap());
    assert_eq!(path_text_with_request(&exact, path), Ok("x".into()));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 4,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    for limits in [
        CompilerLimits {
            work: 3,
            ..exact_limits
        },
        CompilerLimits {
            storage: 3,
            ..exact_limits
        },
    ] {
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let error = path_text_with_request(&refused, path).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(
            refused.usage(),
            CompilerUsage {
                work: 2,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        path_text_with_request(&cancelled, path),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[cfg(unix)]
#[test]
fn path_text_streams_unix_bytes_with_lossy_replacement() {
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    use crate::compiler_control::{CompilerProfile, CompilerRequest};

    for (raw, expected) in [
        (b"x\xff.wzi".as_slice(), "x\u{fffd}.wzi"),
        (b"\xf1\x80a".as_slice(), "\u{fffd}a"),
        (b"\xff\xff".as_slice(), "\u{fffd}\u{fffd}"),
    ] {
        let path = PathBuf::from(std::ffi::OsString::from_vec(raw.to_vec()));
        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(path_text_with_request(&request, &path), Ok(expected.into()));
        request.try_publish().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn invalid_unix_path_text_has_exact_limits_and_honors_cancellation() {
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    use crate::compiler_control::{CompilerProfile, CompilerRequest};

    let raw = b"x\xff.wzi";
    let path = PathBuf::from(std::ffi::OsString::from_vec(raw.to_vec()));
    let expected = "x\u{fffd}.wzi";
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        path_text_with_request(&measured, &path),
        Ok(expected.into())
    );
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 20,
            storage: 8,
            ..CompilerUsage::default()
        }
    );
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(path_text_with_request(&exact, &path), Ok(expected.into()));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under_storage = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = path_text_with_request(&one_under_storage, &path).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        one_under_storage.usage(),
        CompilerUsage {
            work: 12,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(one_under_storage.poll(), Err(error.clone()));
    assert_eq!(one_under_storage.try_publish(), Err(error));

    let one_under_work = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = path_text_with_request(&one_under_work, &path).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        one_under_work.usage(),
        CompilerUsage {
            work: 12,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(one_under_work.poll(), Err(error.clone()));
    assert_eq!(one_under_work.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        path_text_with_request(&cancelled, &path),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[cfg(windows)]
#[test]
fn path_text_decodes_native_utf16_with_lossy_surrogate_replacement() {
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use crate::compiler_control::{CompilerProfile, CompilerRequest};

    let path = PathBuf::from(std::ffi::OsString::from_wide(&[
        u16::from(b'x'),
        0xd83d,
        0xde00,
        0xd800,
        u16::from(b'z'),
    ]));
    let expected = "x\u{1f600}\u{fffd}z";
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        path_text_with_request(&measured, &path),
        Ok(expected.into())
    );
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 29,
            storage: 16,
            ..CompilerUsage::default()
        }
    );
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(path_text_with_request(&exact, &path), Ok(expected.into()));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = path_text_with_request(&one_under, &path).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        one_under.usage(),
        CompilerUsage {
            work: 20,
            storage: 8,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(one_under.try_publish(), Err(error));

    let one_under_work = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = path_text_with_request(&one_under_work, &path).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        one_under_work.usage(),
        CompilerUsage {
            work: 20,
            storage: 8,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(one_under_work.poll(), Err(error.clone()));
    assert_eq!(one_under_work.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        path_text_with_request(&cancelled, &path),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}
