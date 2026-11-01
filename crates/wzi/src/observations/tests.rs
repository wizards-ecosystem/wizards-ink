use super::*;

use std::sync::atomic::{AtomicU32, Ordering};

use wizc::execution::ExecutionProfile;
use wizc::runtime::observations::{Backend, Limits, Timing};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "wizzy-observation-publication-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn collector(limits: Limits) -> Collector {
    Collector::new(
        &[],
        Backend::Vm,
        47,
        ExecutionProfile::default(),
        Timing::Logical,
        limits,
    )
}

#[test]
fn publication_preserves_existing_files_and_keeps_partial_success_explicit() {
    let fixture = Fixture::new();
    let path = fixture.0.join("report");
    let destination = Destination::prepare(&path).unwrap_or_else(|error| panic!("{error}"));
    destination
        .publish(&collector(Limits::default()))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(path.join("observations.json").is_file());
    assert!(path.join("summary.txt").is_file());
    let original = std::fs::read(path.join("observations.json")).unwrap();
    assert!(Destination::prepare(&path).is_err());
    assert_eq!(
        std::fs::read(path.join("observations.json")).unwrap(),
        original
    );

    let partial = fixture.0.join("partial");
    let destination = Destination::prepare(&partial).unwrap_or_else(|error| panic!("{error}"));
    std::fs::write(partial.join("summary.txt"), b"other writer").unwrap();
    assert!(matches!(
        destination.publish(&collector(Limits::default())),
        Err(Error::Publication(_))
    ));
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(partial.join("observations.json")).unwrap()).unwrap();
    assert_eq!(json["schemaVersion"], 2);
    assert_eq!(
        std::fs::read(partial.join("summary.txt")).unwrap(),
        b"other writer"
    );
    assert_eq!(std::fs::read_dir(&partial).unwrap().count(), 2);
}

#[test]
fn admission_and_directory_replacement_refuse_before_publication() {
    let fixture = Fixture::new();
    let path = fixture.0.join("report");
    let destination = Destination::prepare(&path).unwrap_or_else(|error| panic!("{error}"));
    assert!(matches!(
        destination.publish(&collector(Limits {
            output_bytes: 1,
            ..Limits::default()
        })),
        Err(Error::Io(_))
    ));
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    std::fs::rename(&path, fixture.0.join("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(destination.publish(&collector(Limits::default())).is_err());
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    let file = fixture.0.join("ordinary-file");
    std::fs::write(&file, b"preserve").unwrap();
    assert!(Destination::prepare(&file).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"preserve");
}
