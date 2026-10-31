use super::{Point, publish, publish_new, publish_new_with, publish_with};

struct Scratch {
    root: std::path::PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "wizzy-output-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir(&root).expect("scratch");
        Self { root }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.root.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).expect("cleanup");
    }
}

#[test]
fn a_new_output_never_clobbers_a_concurrent_file() {
    let scratch = Scratch::new("newcomer");
    let path = scratch.path("page.html");
    let error = publish_with(&path, b"generated", None, |point| {
        if point == Point::Staged {
            std::fs::write(&path, "keep me").expect("newcomer");
        }
    })
    .expect_err("the newcomer wins the name");

    assert_eq!(error.code(), "cannot-write");
    assert_eq!(std::fs::read_to_string(&path).expect("newcomer"), "keep me");
    assert_eq!(
        std::fs::read_dir(&scratch.root).expect("entries").count(),
        1
    );
}

#[test]
fn a_new_only_output_refuses_every_occupied_path() {
    let scratch = Scratch::new("new-only-occupied");
    let file = scratch.path("file.wzb");
    let directory = scratch.path("directory.wzb");
    std::fs::write(&file, "keep me").expect("file");
    std::fs::create_dir(&directory).expect("directory");

    for path in [&file, &directory] {
        let error = publish_new(path, b"artifact").expect_err("occupied output");
        assert!(
            error.message().contains("already exists"),
            "{}",
            error.message()
        );
    }
    assert_eq!(std::fs::read_to_string(&file).expect("file"), "keep me");
    assert!(directory.is_dir());
}

#[test]
fn new_only_cleanup_never_deletes_a_replacement_stage() {
    let scratch = Scratch::new("stage-cleanup-race");
    let path = scratch.path("artifact.wzb");
    let withdrawn = scratch.path("withdrawn-stage");
    let publication = publish_new_with(&path, b"artifact", |point| {
        if point == Point::Installed {
            let stage = std::fs::read_dir(&scratch.root)
                .expect("entries")
                .map(|entry| entry.expect("entry").path())
                .find(|entry| {
                    entry
                        .file_name()
                        .expect("filename")
                        .to_string_lossy()
                        .starts_with(".wzi-output-")
                })
                .expect("stage");
            std::fs::rename(&stage, &withdrawn).expect("withdraw stage");
            std::fs::write(&stage, "newcomer").expect("replacement stage");
        }
    })
    .unwrap_or_else(|failure| panic!("{}", failure.message()));

    assert_eq!(std::fs::read(&path).expect("artifact"), b"artifact");
    assert_eq!(
        std::fs::read_to_string(
            std::fs::read_dir(&scratch.root)
                .expect("entries")
                .map(|entry| entry.expect("entry").path())
                .find(|entry| {
                    entry
                        .file_name()
                        .expect("filename")
                        .to_string_lossy()
                        .starts_with(".wzi-output-")
                })
                .expect("replacement stage")
        )
        .expect("newcomer"),
        "newcomer"
    );
    assert_eq!(std::fs::read(&withdrawn).expect("withdrawn"), b"artifact");
    assert!(
        publication
            .warnings
            .iter()
            .any(|warning| warning.contains("changed identity"))
    );
}

#[test]
fn an_existing_output_is_replaced_as_one_complete_file() {
    let scratch = Scratch::new("replace");
    let path = scratch.path("page.html");
    std::fs::write(&path, "before").expect("original");

    match publish(&path, b"after", Some(b"before")) {
        Ok(publication) => publication.report(),
        Err(failure) => panic!("{}", failure.message()),
    }

    assert_eq!(std::fs::read_to_string(&path).expect("output"), "after");
    assert_eq!(
        std::fs::read_dir(&scratch.root).expect("entries").count(),
        1
    );
}

#[test]
fn an_identical_output_keeps_its_physical_file() {
    let scratch = Scratch::new("identical");
    let path = scratch.path("page.html");
    std::fs::write(&path, "same").expect("original");
    let before = same_file::Handle::from_path(&path).expect("original identity");

    match publish(&path, b"same", Some(b"same")) {
        Ok(publication) => publication.report(),
        Err(failure) => panic!("{}", failure.message()),
    }

    let after = same_file::Handle::from_path(&path).expect("result identity");
    assert_eq!(before, after);
    assert_eq!(
        std::fs::read_dir(&scratch.root).expect("entries").count(),
        1
    );
}

#[test]
fn an_identical_original_replaced_after_claim_is_not_a_false_success() {
    let scratch = Scratch::new("identical-race");
    let path = scratch.path("page.html");
    let withdrawn = scratch.path("withdrawn");
    std::fs::write(&path, "same").expect("original");

    let error = publish_with(&path, b"same", Some(b"same"), |point| {
        if point == Point::OriginalClaimed {
            std::fs::rename(&path, &withdrawn).expect("withdraw original");
            std::fs::write(&path, "newcomer").expect("newcomer");
        }
    })
    .expect_err("the claimed path changed");

    assert_eq!(
        std::fs::read_to_string(&path).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&withdrawn).expect("original"),
        "same"
    );
    assert!(error.message().contains("changed identity"));
}

#[cfg(unix)]
#[test]
fn replacement_preserves_the_existing_mode() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch::new("mode");
    let path = scratch.path("page.html");
    std::fs::write(&path, "before").expect("original");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).expect("mode");

    match publish(&path, b"after", Some(b"before")) {
        Ok(publication) => publication.report(),
        Err(failure) => panic!("{}", failure.message()),
    }

    assert_eq!(
        std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777,
        0o640
    );
}

#[test]
fn a_stale_output_is_refused_before_any_path_moves() {
    let scratch = Scratch::new("stale");
    let path = scratch.path("page.html");
    std::fs::write(&path, "newer").expect("newer output");

    let error =
        publish(&path, b"generated", Some(b"older")).expect_err("stale input must not be replaced");

    assert_eq!(error.code(), "stale-output");
    assert_eq!(std::fs::read_to_string(&path).expect("output"), "newer");
    assert_eq!(
        std::fs::read_dir(&scratch.root).expect("entries").count(),
        1
    );
}

#[test]
fn a_read_only_output_is_refused_without_changing_it() {
    let scratch = Scratch::new("read-only");
    let path = scratch.path("page.html");
    std::fs::write(&path, "keep me").expect("original");
    let permissions = std::fs::metadata(&path).expect("metadata").permissions();
    let mut read_only = permissions.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&path, read_only).expect("read-only");

    let error = publish(&path, b"generated", None).expect_err("read-only output");

    assert_eq!(error.code(), "cannot-write");
    assert!(error.message().contains("read-only"), "{}", error.message());
    assert_eq!(std::fs::read_to_string(&path).expect("output"), "keep me");
    std::fs::set_permissions(&path, permissions).expect("writable cleanup");
}

#[test]
fn a_locked_output_is_refused_without_changing_it() {
    let scratch = Scratch::new("locked");
    let path = scratch.path("page.html");
    std::fs::write(&path, "keep me").expect("original");
    let held = std::fs::File::open(&path).expect("output handle");
    held.try_lock().expect("output lock");

    let error = publish(&path, b"generated", None).expect_err("locked output");

    assert_eq!(error.code(), "cannot-write");
    assert!(error.message().contains("busy"), "{}", error.message());
    drop(held);
    assert_eq!(std::fs::read_to_string(&path).expect("output"), "keep me");
}

#[test]
fn a_replacement_at_the_withdraw_boundary_is_preserved() {
    let scratch = Scratch::new("boundary");
    let path = scratch.path("page.html");
    let withdrawn = scratch.path("withdrawn");
    std::fs::write(&path, "before").expect("original");
    let error = publish_with(&path, b"generated", Some(b"before"), |point| {
        if point == Point::BeforeWithdraw {
            std::fs::rename(&path, &withdrawn).expect("withdraw original");
            std::fs::write(&path, "newcomer").expect("newcomer");
        }
    })
    .expect_err("the replacement invalidates the publication");

    assert_eq!(error.code(), "cannot-write");
    assert_eq!(
        std::fs::read_to_string(&path).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&withdrawn).expect("original"),
        "before"
    );
}

#[test]
fn a_replacement_in_the_unlocked_move_window_is_restored() {
    let scratch = Scratch::new("move-boundary");
    let path = scratch.path("page.html");
    let withdrawn = scratch.path("withdrawn");
    std::fs::write(&path, "before").expect("original");
    let error = publish_with(&path, b"generated", Some(b"before"), |point| {
        if point == Point::BeforeMove {
            std::fs::rename(&path, &withdrawn).expect("withdraw original");
            std::fs::write(&path, "newcomer").expect("newcomer");
        }
    })
    .expect_err("the replacement invalidates the publication");

    assert_eq!(error.code(), "cannot-write");
    assert_eq!(
        std::fs::read_to_string(&path).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&withdrawn).expect("original"),
        "before"
    );
    assert_eq!(
        std::fs::read_dir(&scratch.root).expect("entries").count(),
        2
    );
}

#[test]
fn a_newcomer_after_withdrawal_keeps_the_name_and_the_original_stays_reachable() {
    let scratch = Scratch::new("withdrawn-newcomer");
    let path = scratch.path("page.html");
    std::fs::write(&path, "before").expect("original");
    let error = publish_with(&path, b"generated", Some(b"before"), |point| {
        if point == Point::Withdrawn {
            std::fs::write(&path, "newcomer").expect("newcomer");
        }
    })
    .expect_err("the newcomer blocks installation");

    assert_eq!(
        std::fs::read_to_string(&path).expect("newcomer"),
        "newcomer"
    );
    let retained = std::fs::read_dir(&scratch.root)
        .expect("entries")
        .map(|entry| entry.expect("entry").path())
        .find(|entry| entry != &path)
        .expect("retained original");
    assert_eq!(
        std::fs::read_to_string(&retained).expect("original"),
        "before"
    );
    assert!(error.message().contains(&retained.display().to_string()));
}

#[test]
fn a_replacement_after_installation_preserves_every_version() {
    let scratch = Scratch::new("installed-race");
    let path = scratch.path("page.html");
    let published = scratch.path("published");
    std::fs::write(&path, "before").expect("original");
    let error = publish_with(&path, b"generated", Some(b"before"), |point| {
        if point == Point::Installed {
            std::fs::rename(&path, &published).expect("withdraw publication");
            std::fs::write(&path, "newcomer").expect("newcomer");
        }
    })
    .expect_err("the installed identity changed");

    assert_eq!(
        std::fs::read_to_string(&path).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&published).expect("publication"),
        "generated"
    );
    let retained = std::fs::read_dir(&scratch.root)
        .expect("entries")
        .map(|entry| entry.expect("entry").path())
        .find(|entry| entry != &path && entry != &published)
        .expect("retained original");
    assert_eq!(
        std::fs::read_to_string(&retained).expect("original"),
        "before"
    );
    assert!(error.message().contains(&retained.display().to_string()));
}

#[cfg(unix)]
#[test]
fn an_output_link_is_refused_without_touching_its_target() {
    use std::os::unix::fs::symlink;

    let scratch = Scratch::new("symlink");
    let target = scratch.path("target.html");
    let path = scratch.path("page.html");
    std::fs::write(&target, "keep me").expect("target");
    symlink(&target, &path).expect("link");

    let error = publish(&path, b"generated", None).expect_err("links are not outputs");

    assert_eq!(error.code(), "cannot-write");
    assert!(error.message().contains("symbolic link"));
    assert_eq!(std::fs::read_to_string(&target).expect("target"), "keep me");
    assert!(
        std::fs::symlink_metadata(&path)
            .expect("link")
            .file_type()
            .is_symlink()
    );
}
