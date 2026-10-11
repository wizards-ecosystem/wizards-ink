use std::fmt;
use std::path::{Path, PathBuf};

use wizc::runtime::observations::Collector;

pub(super) enum Error {
    Destination(&'static str),
    Io(std::io::Error),
    Publication(super::Failure),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Destination(message) => f.write_str(message),
            Self::Io(error) => error.fmt(f),
            Self::Publication(failure) => super::FailureMessage(failure).fmt(f),
        }
    }
}

pub(super) struct Destination {
    directory: PathBuf,
    identity: same_file::Handle,
    json: PathBuf,
    summary: PathBuf,
}

fn path_with_name(path: &Path, name: &str) -> Result<PathBuf, Error> {
    let bytes = path.as_os_str().as_encoded_bytes().len();
    if bytes > 16_384 {
        return Err(Error::Destination(
            "observation destination exceeds path capacity",
        ));
    }
    let mut result = PathBuf::new();
    result
        .try_reserve_exact(bytes + name.len() + 1)
        .map_err(|_| Error::Destination("observation path allocation refused"))?;
    result.push(path);
    if !name.is_empty() {
        result.push(name);
    }
    Ok(result)
}

impl Destination {
    pub(super) fn prepare(path: &Path) -> Result<Self, Error> {
        let directory = path_with_name(path, "")?;
        let json = path_with_name(path, "observations.json")?;
        let summary = path_with_name(path, "summary.txt")?;
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(Error::Destination(
                    "observation destination must be an ordinary directory",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(path).map_err(Error::Io)?
            }
            Err(error) => return Err(Error::Io(error)),
        }
        let identity = same_file::Handle::from_path(path).map_err(Error::Io)?;
        for file in [&json, &summary] {
            match std::fs::symlink_metadata(file) {
                Ok(_) => {
                    return Err(Error::Destination(
                        "observation report already exists; choose a fresh destination",
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::Io(error)),
            }
        }
        Ok(Self {
            directory,
            identity,
            json,
            summary,
        })
    }

    fn verify(&self) -> Result<(), Error> {
        let metadata = std::fs::symlink_metadata(&self.directory).map_err(Error::Io)?;
        let current = same_file::Handle::from_path(&self.directory).map_err(Error::Io)?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() && current == self.identity {
            Ok(())
        } else {
            Err(Error::Destination("observation directory changed identity"))
        }
    }

    pub(super) fn publish(&self, collector: &Collector) -> Result<(), Error> {
        let json = collector.json().map_err(Error::Io)?;
        let summary = collector.summary().map_err(Error::Io)?;
        self.verify()?;
        super::output::publish_new(&self.json, &json)
            .map_err(Error::Publication)?
            .report();
        self.verify()?;
        super::output::publish_new(&self.summary, &summary)
            .map_err(Error::Publication)?
            .report();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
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
            Default::default(),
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
            serde_json::from_slice(&std::fs::read(partial.join("observations.json")).unwrap())
                .unwrap();
        assert_eq!(json["schemaVersion"], 1);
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
}
