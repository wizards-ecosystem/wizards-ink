use super::*;

use std::os::unix::ffi::OsStringExt;

use cap_std::ambient_authority;

use crate::compiler_control::{CompilerLimits, CompilerProfile};

fn request(work: u64, storage: u64) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn fixture(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "wizzy-native-directory-{name}-{}",
        std::process::id()
    ))
}

fn open(path: &Path) -> Dir {
    Dir::open_ambient_dir(path, ambient_authority()).unwrap()
}

fn enumerate(
    request: &CompilerRequest,
    directory: &Path,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let opened = open(directory);
    for_each_path(
        request,
        &opened,
        directory,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        visit,
    )
}

#[test]
fn raw_names_are_preserved() {
    let directory = fixture("raw-name");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let raw = std::ffi::OsString::from_vec(b"bad\xff.wzi".to_vec());
    std::fs::write(directory.join(&raw), "let x = 1\n").unwrap();
    std::fs::write(directory.join("later.wzi"), "let x = 2\n").unwrap();
    std::fs::write(directory.join(".wzi"), "let x = 3\n").unwrap();
    std::fs::write(directory.join("upper.WZI"), "let x = 4\n").unwrap();
    std::fs::write(directory.join("trailing.wzi."), "let x = 5\n").unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let mut visited = Vec::new();
    enumerate(&request, &directory, &mut |path| {
        visited.push(path);
        Ok(())
    })
    .unwrap();
    assert_eq!(visited.len(), 2);
    assert!(
        visited
            .iter()
            .any(|path| path.file_name() == Some(raw.as_os_str()))
    );
    request.try_publish().unwrap();

    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn entry_creation_order_does_not_change_the_directory_bill() {
    let forward = fixture("order-forward");
    let reverse = fixture("order-reverse");
    let _ = std::fs::remove_dir_all(&forward);
    let _ = std::fs::remove_dir_all(&reverse);
    std::fs::create_dir_all(&forward).unwrap();
    std::fs::create_dir_all(&reverse).unwrap();

    let short = "short";
    let long = "l".repeat(240);
    std::fs::write(forward.join(short), "short\n").unwrap();
    std::fs::write(forward.join(&long), "long\n").unwrap();
    std::fs::write(reverse.join(&long), "long\n").unwrap();
    std::fs::write(reverse.join(short), "short\n").unwrap();

    let forward_request = CompilerRequest::new(CompilerProfile::default());
    enumerate(&forward_request, &forward, &mut |_| {
        panic!("a non-source entry reached the visitor")
    })
    .unwrap();
    let forward_usage = forward_request.usage();
    forward_request.try_publish().unwrap();

    let reverse_request = CompilerRequest::new(CompilerProfile::default());
    enumerate(&reverse_request, &reverse, &mut |_| {
        panic!("a non-source entry reached the visitor")
    })
    .unwrap();
    assert_eq!(reverse_request.usage(), forward_usage);
    reverse_request.try_publish().unwrap();

    std::fs::remove_dir_all(forward).unwrap();
    std::fs::remove_dir_all(reverse).unwrap();
}

#[test]
fn truncated_native_record_is_precharged_and_rejected() {
    let scratch = Scratch {
        words: vec![0],
        admitted_native_bytes: 0,
    };
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut visited = false;
    let error = parse_linux_batch(&measured, &scratch, 1, &mut |_| {
        visited = true;
        Ok(())
    })
    .unwrap_err();
    let EntryError::Io(error) = error else {
        panic!("malformed native data became a compiler error")
    };
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(!visited);
    assert_eq!(
        measured.usage().work,
        u64::try_from(LINUX_DIRENT_NAME_OFFSET).unwrap()
    );
    measured.try_publish().unwrap();

    let limited = request(measured.usage().work - 1, CompilerLimits::V1.storage);
    let error = parse_linux_batch(&limited, &scratch, 1, &mut |_| Ok(())).unwrap_err();
    let EntryError::Compiler(error) = error else {
        panic!("record precharge refusal became an I/O error")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited.poll(), Err(error));
}

#[test]
fn scratch_and_selected_paths_have_exact_storage_refusal() {
    let directory = fixture("limits");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("main.wzi"), "let x = 1\n").unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut measured_paths = Vec::new();
    enumerate(&measured, &directory, &mut |path| {
        measured_paths.push(path);
        Ok(())
    })
    .unwrap();
    assert_eq!(measured_paths.len(), 1);
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage);
    let mut exact_paths = Vec::new();
    enumerate(&exact, &directory, &mut |path| {
        exact_paths.push(path);
        Ok(())
    })
    .unwrap();
    assert_eq!(exact_paths, measured_paths);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let work_limited = request(usage.work - 1, usage.storage);
    let error = enumerate(&work_limited, &directory, &mut |_| Ok(())).unwrap_err();
    let EntryError::Compiler(error) = error else {
        panic!("work refusal became an I/O error")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(work_limited.poll(), Err(error));

    let storage_limited = request(usage.work, usage.storage - 1);
    let mut limited_paths = Vec::new();
    let error = enumerate(&storage_limited, &directory, &mut |path| {
        limited_paths.push(path);
        Ok(())
    })
    .unwrap_err();
    let EntryError::Compiler(error) = error else {
        panic!("storage refusal became an I/O error")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(limited_paths.is_empty());
    assert_eq!(storage_limited.poll(), Err(error));

    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn callback_cancellation_after_materialization_is_sticky() {
    let directory = fixture("callback-cancel");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("main.wzi"), "let x = 1\n").unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let cancellation = request.cancel_handle();
    let mut visited = false;
    let error = enumerate(&request, &directory, &mut |_| {
        visited = true;
        assert!(cancellation.cancel());
        request.poll()
    })
    .unwrap_err();
    assert!(visited);
    assert!(matches!(
        error,
        EntryError::Compiler(CompilerError::Cancelled)
    ));
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

    let failed = CompilerRequest::new(CompilerProfile::default());
    let mut failed_visit = false;
    let error = enumerate(&failed, &directory, &mut |_| {
        failed_visit = true;
        Err(failed.fail(CompilerError::AllocationFailed))
    })
    .unwrap_err();
    assert!(failed_visit);
    assert!(matches!(
        error,
        EntryError::Compiler(CompilerError::AllocationFailed)
    ));
    assert_eq!(failed.try_publish(), Err(CompilerError::AllocationFailed));

    std::fs::remove_dir_all(directory).unwrap();
}

#[cfg(any(target_os = "android", target_os = "linux"))]
#[test]
fn a_descriptor_number_does_not_change_the_proc_path_bill() {
    let bills = [3, 1_000_000].map(|fd| {
        let measured = CompilerRequest::new(CompilerProfile::default());
        proc_fd_path(&measured, fd).unwrap();
        measured.usage()
    });
    assert_eq!(bills[0], bills[1]);
}
