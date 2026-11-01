use super::*;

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

#[test]
fn confined_file_open_and_retirement_have_exact_limits() {
    let root = std::env::temp_dir().join(format!(
        "wizzy-confined-source-open-accounting-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("main.wzi");
    std::fs::write(&path, []).unwrap();
    let confined = crate::project::ConfinedSourceRoot::open(&root).unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        confined
            .read_source(&measured, &path, LoadFailureMode::Stop)
            .unwrap(),
        ""
    );
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage);
    assert_eq!(
        confined
            .read_source(&exact, &path, LoadFailureMode::Stop)
            .unwrap(),
        ""
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let limited = request(usage.work - 1, usage.storage);
    let error = confined
        .read_source(&limited, &path, LoadFailureMode::Stop)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited.poll(), Err(error));

    drop(confined);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_confined_read_opens_the_normalized_path_through_the_capability() {
    let root = std::env::temp_dir().join(format!(
        "wizzy-confined-parent-component-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("main.wzi"), "kept").unwrap();
    let confined = crate::project::ConfinedSourceRoot::open(&root).unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let path = root.join("sub").join("..").join("main.wzi");
    assert_eq!(
        confined
            .read_source(&request, &path, LoadFailureMode::Stop)
            .unwrap(),
        "kept"
    );

    drop(confined);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_fifo_in_a_confined_root_is_refused_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;

    let root = std::env::temp_dir().join(format!("wizzy-confined-fifo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("a.wzi");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is retained and NUL terminated for the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let confined = crate::project::ConfinedSourceRoot::open(&root).unwrap();

    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = confined
            .read_source(&request, &path, LoadFailureMode::Stop)
            .unwrap_err();
        let polled = request.poll();
        done.send((error, polled)).unwrap();
    });
    let (error, polled) = finished
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("opening a FIFO waited for a writer");
    let CompilerError::Load(load) = &error else {
        panic!("a FIFO is a load error: {error:?}")
    };
    assert_eq!(load.code, "not-regular-file");
    assert_eq!(polled, Err(error));
    std::fs::remove_dir_all(root).unwrap();
}
