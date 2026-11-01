use super::{CommitChange, CommitPoint, commit_changes, commit_changes_with};

fn transaction_path(root: &std::path::Path, prefix: &str) -> std::path::PathBuf {
    std::fs::read_dir(root)
        .expect("transaction directory")
        .map(|entry| entry.expect("transaction entry").path())
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
        })
        .unwrap_or_else(|| panic!("missing transaction path with prefix {prefix}"))
}

fn scratch(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "wizzy-fix-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir(&root).expect("scratch");
    root
}

#[test]
fn a_failed_staged_fix_restores_every_original() {
    let unique = format!(
        "wizzy-fix-rollback-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let first = root.join("first.wzi");
    let second = root.join("second.wzi");
    let occupied = root.join("occupied.wzi");
    std::fs::write(&first, "first before").expect("first");
    std::fs::write(&second, "second before").expect("second");
    std::fs::write(&occupied, "occupied").expect("occupied");

    let changes = [
        CommitChange {
            old_path: first.clone(),
            new_path: first.clone(),
            original: "first before".to_string(),
            source: "first after".to_string(),
        },
        CommitChange {
            old_path: second.clone(),
            new_path: occupied.clone(),
            original: "second before".to_string(),
            source: "second after".to_string(),
        },
    ];
    assert!(commit_changes(&changes).is_err());
    assert_eq!(
        std::fs::read_to_string(&first).expect("first"),
        "first before"
    );
    assert_eq!(
        std::fs::read_to_string(&second).expect("second"),
        "second before"
    );
    assert_eq!(
        std::fs::read_to_string(&occupied).expect("occupied"),
        "occupied"
    );
    let mut names: Vec<_> = std::fs::read_dir(&root)
        .expect("directory")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["first.wzi", "occupied.wzi", "second.wzi"]);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_rename_cycle_installs_every_file_and_cleans_every_private_name() {
    let root = scratch("rename-cycle");
    let first = root.join("first.wzi");
    let second = root.join("second.wzi");
    std::fs::write(&first, "first before").expect("first");
    std::fs::write(&second, "second before").expect("second");

    commit_changes(&[
        CommitChange {
            old_path: first.clone(),
            new_path: second.clone(),
            original: "first before".to_string(),
            source: "first after".to_string(),
        },
        CommitChange {
            old_path: second.clone(),
            new_path: first.clone(),
            original: "second before".to_string(),
            source: "second after".to_string(),
        },
    ])
    .unwrap_or_else(|failure| panic!("{}", failure.message()));

    assert_eq!(
        std::fs::read_to_string(&first).expect("first"),
        "second after"
    );
    assert_eq!(
        std::fs::read_to_string(&second).expect("second"),
        "first after"
    );
    assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 2);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn an_occupied_destination_is_rejected_before_the_first_source_moves() {
    let root = scratch("destination-preflight");
    let source = root.join("source.wzi");
    let occupied = root.join("occupied.wzi");
    std::fs::write(&source, "source").expect("source");
    std::fs::write(&occupied, "occupied").expect("occupied");
    let mut reached_commit = false;

    commit_changes_with(
        &[CommitChange {
            old_path: source.clone(),
            new_path: occupied.clone(),
            original: "source".to_string(),
            source: "fixed".to_string(),
        }],
        |_| reached_commit = true,
    )
    .expect_err("occupied destination");

    assert!(!reached_commit);
    assert_eq!(std::fs::read_to_string(&source).expect("source"), "source");
    assert_eq!(
        std::fs::read_to_string(&occupied).expect("occupied"),
        "occupied"
    );
    assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 2);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_stale_source_is_restored_and_never_overwritten() {
    let unique = format!(
        "wizzy-fix-stale-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let path = root.join("main.wzi");
    std::fs::write(&path, "edited after analysis").expect("source");
    let error = commit_changes(&[CommitChange {
        old_path: path.clone(),
        new_path: path.clone(),
        original: "analyzed source".to_string(),
        source: "fixed source".to_string(),
    }])
    .expect_err("stale source must fail");
    assert_eq!(error.code(), "stale-source");
    assert_eq!(
        std::fs::read_to_string(&path).expect("source"),
        "edited after analysis"
    );
    let names: Vec<_> = std::fs::read_dir(&root)
        .expect("directory")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["main.wzi"]);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_locked_source_refuses_a_competing_transaction() {
    let unique = format!(
        "wizzy-fix-source-lock-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let path = root.join("main.wzi");
    std::fs::write(&path, "original").expect("original");
    let held = std::fs::File::open(&path).expect("held source");
    held.try_lock().expect("source lock");

    let error = commit_changes(&[CommitChange {
        old_path: path.clone(),
        new_path: path.clone(),
        original: "original".to_string(),
        source: "fixed".to_string(),
    }])
    .expect_err("a competing edit must fail");
    assert_eq!(error.code(), "source-busy");
    drop(held);
    assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_read_only_source_is_never_moved() {
    let unique = format!(
        "wizzy-fix-read-only-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let path = root.join("main.wzi");
    std::fs::write(&path, "original").expect("original");
    let original_permissions = std::fs::metadata(&path).expect("metadata").permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&path, read_only).expect("read-only source");

    let error = commit_changes(&[CommitChange {
        old_path: path.clone(),
        new_path: path.clone(),
        original: "original".to_string(),
        source: "fixed".to_string(),
    }])
    .expect_err("a read-only source must fail");
    assert_eq!(error.code(), "source-read-only");
    assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
    std::fs::set_permissions(&path, original_permissions).expect("restore permissions");
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn an_unresolved_source_symlink_is_never_replaced() {
    use std::os::unix::fs::symlink;

    let unique = format!(
        "wizzy-fix-source-symlink-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let target = root.join("target.wzi");
    let link = root.join("main.wzi");
    std::fs::write(&target, "original").expect("target");
    symlink(&target, &link).expect("source link");

    let error = commit_changes(&[CommitChange {
        old_path: link.clone(),
        new_path: link.clone(),
        original: "original".to_string(),
        source: "fixed".to_string(),
    }])
    .expect_err("an unresolved source link must fail");
    assert_eq!(error.code(), "source-symlink");
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("link metadata")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(&target).expect("target"),
        "original"
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn a_symlink_introduced_at_the_commit_boundary_is_restored() {
    use std::os::unix::fs::symlink;

    let unique = format!(
        "wizzy-fix-source-symlink-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let path = root.join("main.wzi");
    let alias = root.join("original.wzi");
    std::fs::write(&path, "original").expect("source");
    std::fs::hard_link(&path, &alias).expect("source alias");

    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeSourceMove(0) {
                std::fs::remove_file(&path).expect("withdraw source name");
                symlink(&alias, &path).expect("racing source link");
            }
        },
    )
    .expect_err("a racing source link must fail");
    assert_eq!(error.code(), "stale-source");
    assert!(
        std::fs::symlink_metadata(&path)
            .expect("link metadata")
            .file_type()
            .is_symlink(),
        "{}",
        error.message()
    );
    assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
    assert_eq!(std::fs::read_to_string(&alias).expect("alias"), "original");
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_source_replaced_at_the_commit_boundary_is_never_overwritten() {
    let unique = format!(
        "wizzy-fix-source-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let path = root.join("main.wzi");
    let replacement = root.join("replacement");
    std::fs::write(&path, "original").expect("original");
    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeSourceMove(0) {
                std::fs::write(&replacement, "newcomer").expect("replacement");
                std::fs::rename(&replacement, &path).expect("race source");
            }
        },
    )
    .expect_err("a stale source must fail");
    assert_eq!(error.code(), "stale-source");
    assert_eq!(std::fs::read_to_string(&path).expect("source"), "newcomer");
    let names: Vec<_> = std::fs::read_dir(&root)
        .expect("directory")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["main.wzi"]);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn rollback_preserves_a_destination_replaced_after_installation() {
    let unique = format!(
        "wizzy-fix-destination-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let first = root.join("first.wzi");
    let replacement = root.join("replacement");
    std::fs::write(&first, "first before").expect("first");
    let changes = [CommitChange {
        old_path: first.clone(),
        new_path: first.clone(),
        original: "first before".to_string(),
        source: "first after".to_string(),
    }];

    let error = commit_changes_with(&changes, |point| {
        if point == CommitPoint::DestinationInstalled(0) {
            std::fs::write(&replacement, "newcomer").expect("replacement");
            std::fs::rename(&replacement, &first).expect("race destination");
        }
    })
    .expect_err("the replaced destination must fail");
    assert_eq!(error.code(), "cannot-commit-edits");
    assert_eq!(
        std::fs::read_to_string(&first).expect("newcomer"),
        "newcomer",
        "{}",
        error.message()
    );
    let retained: Vec<_> = std::fs::read_dir(&root)
        .expect("directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".wzi-rollback-"))
        })
        .collect();
    assert_eq!(retained.len(), 1, "{retained:?}");
    assert_eq!(
        std::fs::read_to_string(&retained[0]).expect("retained original"),
        "first before"
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_replaced_stage_is_never_installed_or_deleted() {
    let root = scratch("replaced-stage");
    let path = root.join("main.wzi");
    let retained = root.join("retained-stage");
    std::fs::write(&path, "original").expect("source");

    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeSourceMove(0) {
                let stage = transaction_path(&root, ".wzi-stage-");
                std::fs::rename(&stage, &retained).expect("retain original stage");
                std::fs::write(&stage, "newcomer").expect("replacement stage");
            }
        },
    )
    .expect_err("a replaced stage must fail");

    assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
    assert_eq!(
        std::fs::read_to_string(transaction_path(&root, ".wzi-stage-")).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&retained).expect("retained stage"),
        "fixed"
    );
    assert!(
        error.message().contains("changed identity"),
        "{}",
        error.message()
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_stage_modified_in_place_is_never_installed() {
    let root = scratch("modified-stage");
    let path = root.join("main.wzi");
    std::fs::write(&path, "original").expect("source");

    commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeSourceMove(0) {
                std::fs::write(transaction_path(&root, ".wzi-stage-"), "substituted")
                    .expect("modify stage");
            }
        },
    )
    .expect_err("modified staged bytes must fail");

    assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
    assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 1);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_destination_replaced_at_the_cleanup_boundary_is_not_a_false_success() {
    let root = scratch("cleanup-destination");
    let path = root.join("main.wzi");
    let replacement = root.join("replacement");
    std::fs::write(&path, "original").expect("source");

    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeCleanup {
                std::fs::write(&replacement, "newcomer").expect("replacement");
                std::fs::rename(&replacement, &path).expect("replace destination");
            }
        },
    )
    .expect_err("a last-boundary replacement must fail");

    assert_eq!(error.code(), "cannot-commit-edits", "{}", error.message());
    assert_eq!(
        std::fs::read_to_string(&path).expect("newcomer"),
        "newcomer"
    );
    let rollback = transaction_path(&root, ".wzi-rollback-");
    assert_eq!(
        std::fs::read_to_string(rollback).expect("original"),
        "original"
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn cleanup_never_deletes_a_replacement_stage() {
    let root = scratch("cleanup-stage");
    let path = root.join("main.wzi");
    let retained = root.join("retained-stage");
    std::fs::write(&path, "original").expect("source");

    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeCleanup {
                let stage = transaction_path(&root, ".wzi-stage-");
                std::fs::rename(&stage, &retained).expect("retain stage");
                std::fs::write(&stage, "newcomer").expect("replacement stage");
            }
        },
    )
    .expect_err("replaced stage must abort the commit");

    assert_eq!(error.code(), "cannot-commit-edits", "{}", error.message());
    assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
    assert_eq!(
        std::fs::read_to_string(transaction_path(&root, ".wzi-stage-")).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&retained).expect("retained stage"),
        "fixed"
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn cleanup_never_deletes_a_replacement_rollback() {
    let root = scratch("cleanup-rollback");
    let path = root.join("main.wzi");
    let retained = root.join("retained-original");
    std::fs::write(&path, "original").expect("source");

    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::BeforeCleanup {
                let rollback = transaction_path(&root, ".wzi-rollback-");
                std::fs::rename(&rollback, &retained).expect("retain original");
                std::fs::write(&rollback, "newcomer").expect("replacement rollback");
            }
        },
    )
    .expect_err("replaced rollback must abort the commit");

    assert_eq!(error.code(), "stale-source", "{}", error.message());
    assert!(!path.exists(), "{}", error.message());
    assert_eq!(
        std::fs::read_to_string(transaction_path(&root, ".wzi-rollback-")).expect("newcomer"),
        "newcomer"
    );
    assert_eq!(
        std::fs::read_to_string(&retained).expect("retained original"),
        "original"
    );
    assert!(error.message().contains("current entry was retained"));
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn a_withdrawn_source_modified_in_place_is_restored_as_the_newest_source() {
    let root = scratch("modified-withdrawn");
    let path = root.join("main.wzi");
    std::fs::write(&path, "original").expect("source");

    let error = commit_changes_with(
        &[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }],
        |point| {
            if point == CommitPoint::SourceWithdrawn(0) {
                std::fs::write(transaction_path(&root, ".wzi-rollback-"), "concurrent")
                    .expect("modify withdrawn source");
            }
        },
    )
    .expect_err("a changed source must fail");

    assert_eq!(error.code(), "stale-source", "{}", error.message());
    assert_eq!(
        std::fs::read_to_string(&path).expect("source"),
        "concurrent"
    );
    assert_eq!(std::fs::read_dir(&root).expect("entries").count(), 1);
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn duplicate_source_aliases_are_rejected_before_any_move() {
    let unique = format!(
        "wizzy-fix-duplicate-source-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir(&root).expect("scratch");
    let old = root.join("main.wzi");
    let alias = root.join("alias.wzi");
    std::fs::write(&old, "original").expect("original");
    std::fs::hard_link(&old, &alias).expect("source alias");
    let changes = [
        CommitChange {
            old_path: old.clone(),
            new_path: old.clone(),
            original: "original".to_string(),
            source: "first".to_string(),
        },
        CommitChange {
            old_path: alias.clone(),
            new_path: alias.clone(),
            original: "original".to_string(),
            source: "second".to_string(),
        },
    ];

    let error = commit_changes(&changes).expect_err("aliases must be rejected");
    assert_eq!(error.code(), "duplicate-source");
    assert_eq!(std::fs::read_to_string(&old).expect("source"), "original");
    assert_eq!(std::fs::read_to_string(&alias).expect("alias"), "original");
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_refused_destination_does_not_claim_a_restore() {
    let root = scratch("destination-summary");
    let source = root.join("source.wzi");
    let occupied = root.join("occupied.wzi");
    std::fs::write(&source, "source").expect("source");
    std::fs::write(&occupied, "occupied").expect("occupied");
    let failure = commit_changes_with(
        &[CommitChange {
            old_path: source,
            new_path: occupied,
            original: "source".to_string(),
            source: "fixed".to_string(),
        }],
        |_| {},
    )
    .expect_err("occupied destination");
    let message = failure.message();
    assert!(message.contains("no files were changed"), "{message}");
    assert!(!message.contains("restored"), "{message}");
}
