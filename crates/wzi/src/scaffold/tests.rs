use std::sync::Arc;

use super::{Point, parent_directory, project, project_with};

#[test]
fn a_relative_project_is_synchronized_through_the_working_directory() {
    assert_eq!(
        parent_directory(std::path::Path::new("relative_project")),
        std::path::Path::new(".")
    );
}

#[test]
fn racing_scaffolds_publish_one_complete_project() {
    let unique = format!(
        "wizzy-new-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("race_project");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let run = |root: std::path::PathBuf, barrier: std::sync::Arc<std::sync::Barrier>| {
        std::thread::spawn(move || {
            barrier.wait();
            project(&root, "race_project")
        })
    };
    let first = run(root.clone(), Arc::clone(&barrier));
    let second = run(root.clone(), Arc::clone(&barrier));
    barrier.wait();
    let outcomes = [
        first.join().expect("first creator"),
        second.join().expect("second creator"),
    ];

    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    let failure = outcomes
        .iter()
        .find_map(|result| result.as_ref().err())
        .expect("one creator loses the exclusive claim");
    assert_eq!(failure.code(), "already-exists");
    assert!(root.join("src/main.wzi").is_file());
    assert!(root.join("tests/main_test.wzi").is_file());
    assert!(root.join("AGENTS.md").is_file());
    assert_eq!(
        std::fs::read_to_string(root.join("CLAUDE.md")).expect("Claude import"),
        "@AGENTS.md\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("wzi.toml")).expect("package file"),
        "[package]
name = \"race_project\"
version = \"0.1.0\"
"
    );
    std::fs::remove_dir_all(&parent).expect("cleanup");
}

#[test]
fn failed_cleanup_preserves_a_concurrent_newcomer() {
    let unique = format!(
        "wizzy-new-cleanup-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("kept_project");
    let newcomer = root.join("tests/sentinel");
    let error = project_with(&root, "kept_project", |point| {
        if point == Point::RootClaimed {
            std::fs::create_dir(root.join("tests")).expect("racing directory");
            std::fs::write(&newcomer, "keep me").expect("racing file");
        }
    })
    .expect_err("the occupied project member must fail");

    assert_eq!(error.code(), "cannot-write");
    assert!(
        error.message().contains("cleanup retained"),
        "{}",
        error.message()
    );
    assert_eq!(
        std::fs::read_to_string(&newcomer).expect("newcomer"),
        "keep me"
    );
    assert!(!root.join("src").exists());
    assert!(!root.join("wzi.toml").exists());
    std::fs::remove_dir_all(&parent).expect("cleanup");
}

#[test]
fn a_replaced_project_root_is_never_populated_or_removed() {
    let unique = format!(
        "wizzy-new-root-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("raced_project");
    let withdrawn = parent.join("withdrawn");
    let newcomer = root.join("sentinel");
    let error = project_with(&root, "raced_project", |point| {
        if point == Point::RootClaimed {
            std::fs::rename(&root, &withdrawn).expect("withdraw claimed root");
            std::fs::create_dir(&root).expect("replacement root");
            std::fs::write(&newcomer, "keep me").expect("replacement contents");
        }
    })
    .expect_err("a replaced root must fail");

    assert_eq!(error.code(), "cannot-write");
    assert!(
        error.message().contains("changed identity"),
        "{}",
        error.message()
    );
    assert_eq!(
        std::fs::read_to_string(&newcomer).expect("newcomer"),
        "keep me"
    );
    assert!(withdrawn.is_dir());
    assert!(!root.join("src").exists());
    assert!(!root.join("wzi.toml").exists());
    std::fs::remove_dir_all(&parent).expect("cleanup");
}

#[test]
fn a_replaced_source_directory_is_never_populated_or_removed() {
    let unique = format!(
        "wizzy-new-directory-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("raced_project");
    let source = root.join("src");
    let withdrawn = root.join("withdrawn-src");
    let newcomer = source.join("sentinel");
    let error = project_with(&root, "raced_project", |point| {
        if point == Point::DirectoriesClaimed {
            std::fs::rename(&source, &withdrawn).expect("withdraw source directory");
            std::fs::create_dir(&source).expect("replacement source directory");
            std::fs::write(&newcomer, "keep me").expect("replacement contents");
        }
    })
    .expect_err("a replaced source directory must fail");

    assert_eq!(error.code(), "cannot-write");
    assert!(
        error.message().contains("changed identity"),
        "{}",
        error.message()
    );
    assert_eq!(
        std::fs::read_to_string(&newcomer).expect("newcomer"),
        "keep me"
    );
    assert!(withdrawn.is_dir());
    assert!(!root.join("wzi.toml").exists());
    assert!(!source.join("main.wzi").exists());
    std::fs::remove_dir_all(&parent).expect("cleanup");
}

#[test]
fn a_replaced_project_file_is_never_accepted_or_removed() {
    let unique = format!(
        "wizzy-new-file-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("raced_project");
    let source = root.join("src/main.wzi");
    let withdrawn = root.join("src/withdrawn-main.wzi");
    let error = project_with(&root, "raced_project", |point| {
        if point == Point::SourceWritten {
            std::fs::rename(&source, &withdrawn).expect("withdraw source");
            std::fs::write(&source, "keep me").expect("replacement source");
        }
    })
    .expect_err("a replaced project file must fail");

    assert_eq!(error.code(), "cannot-write");
    assert!(
        error.message().contains("changed identity"),
        "{}",
        error.message()
    );
    assert_eq!(
        std::fs::read_to_string(&source).expect("newcomer"),
        "keep me"
    );
    assert_eq!(
        std::fs::read_to_string(&withdrawn).expect("original source"),
        "fn main() uses io {\n    print(\"Hello, Wizzy!\")\n}\n"
    );
    assert!(!root.join("tests/main_test.wzi").exists());
    std::fs::remove_dir_all(&parent).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn an_existing_dangling_root_link_is_never_followed_or_removed() {
    use std::os::unix::fs::symlink;

    let unique = format!(
        "wizzy-new-root-link-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("linked_project");
    symlink(parent.join("missing-target"), &root).expect("dangling root link");

    let error = project(&root, "linked_project").expect_err("the root name is occupied");
    assert_eq!(error.code(), "already-exists");
    assert!(
        std::fs::symlink_metadata(&root)
            .expect("root link")
            .file_type()
            .is_symlink()
    );
    assert!(!parent.join("missing-target").exists());
    std::fs::remove_dir_all(&parent).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn a_directory_replaced_by_a_link_to_itself_is_refused_and_retained() {
    use std::os::unix::fs::symlink;

    let unique = format!(
        "wizzy-new-directory-link-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let parent = std::env::temp_dir().join(unique);
    std::fs::create_dir(&parent).expect("scratch");
    let root = parent.join("linked_project");
    let source = root.join("src");
    let withdrawn = root.join("withdrawn-src");
    let error = project_with(&root, "linked_project", |point| {
        if point == Point::DirectoriesClaimed {
            std::fs::rename(&source, &withdrawn).expect("withdraw source directory");
            symlink(&withdrawn, &source).expect("replacement directory link");
        }
    })
    .expect_err("a linked source directory must fail");

    assert_eq!(error.code(), "cannot-write");
    assert!(
        error.message().contains("changed kind"),
        "{}",
        error.message()
    );
    assert!(
        std::fs::symlink_metadata(&source)
            .expect("source link")
            .file_type()
            .is_symlink()
    );
    assert!(withdrawn.is_dir());
    assert!(!withdrawn.join("main.wzi").exists());
    std::fs::remove_dir_all(&parent).expect("cleanup");
}
