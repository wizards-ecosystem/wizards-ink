use super::*;

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::api::RetireWithRequest;
use crate::compiler_control::{CompilerLimits, CompilerProfile};
use crate::project::discover_format_sources_with_request;

static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    path: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let id = FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "format-discovery-{label}-{}-{id}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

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

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(unix)]
fn symlink_directory(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_directory(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[test]
fn recursive_sources_are_sorted_and_overlapping_roots_are_deduplicated() {
    let fixture = Fixture::new("recursive");
    let nested = fixture.path.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(fixture.path.join("z.wzi"), "z").unwrap();
    fs::write(nested.join("a.wzi"), "a").unwrap();
    fs::write(nested.join("ignored.txt"), "ignored").unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, &[fixture.path.clone(), nested]).unwrap();
    assert_eq!(sources.len(), 2);
    assert!(sources[0].display.ends_with("a.wzi"));
    assert!(sources[1].display.ends_with("z.wzi"));
    assert_eq!(sources[0].file.as_ref().unwrap().text, "a");
    assert_eq!(sources[1].file.as_ref().unwrap().text, "z");
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn hard_links_keep_both_source_spellings() {
    let fixture = Fixture::new("hard-links");
    let first = fixture.path.join("a.wzi");
    let second = fixture.path.join("b.wzi");
    fs::write(&first, "same").unwrap();
    fs::hard_link(&first, &second).unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
            .unwrap();
    assert_eq!(sources.len(), 2);
    assert!(sources[0].display.ends_with("a.wzi"));
    assert!(sources[1].display.ends_with("b.wzi"));
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn unreadable_source_is_local_to_its_result() {
    let fixture = Fixture::new("unreadable");
    fs::write(fixture.path.join("a.wzi"), [0xff]).unwrap();
    fs::write(fixture.path.join("b.wzi"), "good").unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
            .unwrap();
    assert_eq!(sources.len(), 2);
    let error = sources[0].file.as_ref().unwrap_err();
    assert_eq!(error.code, "cannot-read");
    assert_eq!(sources[1].file.as_ref().unwrap().text, "good");
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn empty_discovery_is_a_sticky_operation_failure() {
    let fixture = Fixture::new("empty");
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
        .unwrap_err();
    let CompilerError::Load(load) = &error else {
        panic!("empty discovery did not use the load boundary")
    };
    assert_eq!(load.code, "no-sources");
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn discovery_has_exact_limits_and_prepays_cancelled_candidates() {
    let fixture = Fixture::new("accounting");
    let path = fixture.path.join("main.wzi");
    fs::write(&path, "main").unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    let measured_sources =
        discover_format_sources_with_request(&measured, std::slice::from_ref(&fixture.path))
            .unwrap();
    assert_eq!(measured_sources.len(), 1);
    measured_sources.retire_with_request(&measured).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage);
    let exact_sources =
        discover_format_sources_with_request(&exact, std::slice::from_ref(&fixture.path)).unwrap();
    assert_eq!(exact_sources.len(), 1);
    exact_sources.retire_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let error =
            discover_format_sources_with_request(&limited, std::slice::from_ref(&fixture.path))
                .and_then(|sources| sources.retire_with_request(&limited))
                .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let mut candidates = Candidates::default();
    candidates
        .push(
            &cancelled,
            copy_path_with_request(&cancelled, &path).unwrap(),
            true,
        )
        .unwrap();
    assert!(cancelled.cancel_handle().cancel());
    let error = materialize_candidates(&cancelled, candidates.values).unwrap_err();
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(cancelled.poll(), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn recoverable_load_error_graph_retires_at_the_exact_limit() {
    let fixture = Fixture::new("load-error-accounting");
    let path = fixture.path.join("main.wzi");
    fs::write(&path, [0xff]).unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&measured, std::slice::from_ref(&path)).unwrap();
    assert_eq!(sources[0].file.as_ref().unwrap_err().code, "cannot-read");
    sources.retire_with_request(&measured).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage);
    discover_format_sources_with_request(&exact, std::slice::from_ref(&path))
        .unwrap()
        .retire_with_request(&exact)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = request(usage.work - 1, usage.storage);
    let error = discover_format_sources_with_request(&one_under, std::slice::from_ref(&path))
        .and_then(|sources| sources.retire_with_request(&one_under))
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn explicitly_named_source_link_keeps_its_spelling() {
    let fixture = Fixture::new("source-link");
    let target = fixture.path.join("target.wzi");
    let link = fixture.path.join("alias.wzi");
    fs::write(&target, "linked").unwrap();
    if symlink_file(&target, &link).is_err() {
        return;
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, std::slice::from_ref(&link)).unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].display, link.display().to_string());
    assert_eq!(sources[0].file.as_ref().unwrap().text, "linked");
    assert_ne!(sources[0].file.as_ref().unwrap().target, link);
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn explicit_spelling_wins_over_a_lexically_earlier_recursive_alias() {
    let fixture = Fixture::new("explicit-priority");
    let target = fixture.path.join("a_target.wzi");
    let link = fixture.path.join("z_alias.wzi");
    fs::write(&target, "linked").unwrap();
    if symlink_file(&target, &link).is_err() {
        return;
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, &[fixture.path.clone(), link.clone()])
            .unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].display, link.display().to_string());
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn explicitly_named_directory_link_is_traversed_once() {
    let fixture = Fixture::new("explicit-directory-link");
    let real = fixture.path.join("real");
    let link = fixture.path.join("linked_sources");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("main.wzi"), "main").unwrap();
    if symlink_directory(&real, &link).is_err() {
        return;
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, std::slice::from_ref(&link)).unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].display.contains("linked_sources"));
    assert!(sources[0].display.ends_with("main.wzi"));
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn recursive_directory_links_are_not_followed() {
    let fixture = Fixture::new("directory-link");
    let real = fixture.path.join("real");
    let link = fixture.path.join("alias");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("main.wzi"), "main").unwrap();
    if symlink_directory(&real, &link).is_err() {
        return;
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
            .unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].display.contains("real"));
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[cfg(unix)]
#[test]
fn a_fifo_behind_a_source_name_is_refused_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new("fifo");
    let fifo = fixture.path.join("pipe");
    let link = fixture.path.join("link.wzi");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is retained and NUL terminated for the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    symlink_file(&fifo, &link).unwrap();

    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let named = CompilerRequest::new(CompilerProfile::default());
        let error =
            discover_format_sources_with_request(&named, std::slice::from_ref(&link)).unwrap_err();
        let opened = CompilerRequest::new(CompilerProfile::default());
        let file = access::open_file_nofollow(&opened, &fifo).unwrap();
        let regular = access::file_is_regular(&opened, &file).unwrap();
        done.send((error, regular)).unwrap();
    });
    let (error, regular) = finished
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("opening a FIFO waited for a writer");
    let CompilerError::Load(load) = error else {
        panic!("a named FIFO is a load error: {error:?}")
    };
    assert_eq!(load.code, "not-regular-file");
    assert!(!regular);
}

#[cfg(windows)]
fn set_reparse_tag(path: &Path, tag: u32) {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap();
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&tag.to_le_bytes());
    buffer.extend_from_slice(&8_u16.to_le_bytes());
    buffer.extend_from_slice(&[0; 2]);
    buffer.extend_from_slice(&[0x5a; 16]);
    buffer.extend_from_slice(&[0; 8]);
    let mut returned = 0;
    // SAFETY: the handle remains borrowed and `buffer` is readable for its full length.
    let succeeded = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &raw mut returned,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(succeeded, 0, "{}", std::io::Error::last_os_error());
}

#[cfg(windows)]
#[test]
fn a_reparse_point_that_names_nothing_else_is_a_source() {
    let fixture = Fixture::new("reparse-tag");
    let placeholder = fixture.path.join("placeholder.wzi");
    fs::write(&placeholder, "kept").unwrap();
    set_reparse_tag(&placeholder, 0x0000_0099);

    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        access::inspect_path(&request, &placeholder).unwrap(),
        access::PathKind::Regular
    );
    let sources =
        discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
            .unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].file.as_ref().unwrap().text, "kept");
    sources.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();
}

#[cfg(windows)]
fn ill_formed_directory_name() -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(&[0xd800, u16::from(b'd')])
}

#[cfg(target_os = "linux")]
fn ill_formed_directory_name() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(vec![0xff, b'd'])
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn an_ill_formed_directory_name_fails_only_at_its_first_source() {
    let fixture = Fixture::new("ill-formed-directory");
    let name = ill_formed_directory_name();
    let directory = fixture.path.join(&name);
    fs::create_dir(&directory).unwrap();
    if !fs::read_dir(&fixture.path)
        .unwrap()
        .any(|entry| entry.unwrap().file_name() == name)
    {
        eprintln!("skipped: this filesystem respells an ill-formed directory name");
        return;
    }
    fs::write(fixture.path.join("kept.wzi"), "kept").unwrap();

    let empty = CompilerRequest::new(CompilerProfile::default());
    let sources =
        discover_format_sources_with_request(&empty, std::slice::from_ref(&fixture.path)).unwrap();
    assert_eq!(sources.len(), 1);
    sources.retire_with_request(&empty).unwrap();
    empty.try_publish().unwrap();

    fs::write(directory.join("inside.wzi"), "inside").unwrap();
    let holding = CompilerRequest::new(CompilerProfile::default());
    let error = discover_format_sources_with_request(&holding, std::slice::from_ref(&fixture.path))
        .unwrap_err();
    let CompilerError::Load(load) = &error else {
        panic!("an ill-formed source path is a load error: {error:?}")
    };
    assert_eq!(load.code, "invalid-module-path");
    assert_eq!(holding.try_publish(), Err(error.clone()));
}

#[test]
fn a_path_that_cannot_be_inspected_stops_the_request() {
    let fixture = Fixture::new("uninspectable");
    let request = CompilerRequest::new(CompilerProfile::default());
    let error =
        crate::project::path_is_directory_with_request(&request, &fixture.path.join("missing"))
            .unwrap_err();
    let CompilerError::Load(load) = &error else {
        panic!("a missing path is a load error: {error:?}")
    };
    assert_eq!(load.code, "cannot-read");
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));

    let directory = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        crate::project::path_is_directory_with_request(&directory, &fixture.path),
        Ok(true)
    );
    directory.try_publish().unwrap();
}
