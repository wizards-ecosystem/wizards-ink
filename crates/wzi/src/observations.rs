use std::fmt;
use std::path::{Path, PathBuf};

use wizc::runtime::observations::Collector;

pub(super) enum Error {
    Destination(&'static str),
    Io(std::io::Error),
    Publication(super::Failure),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Destination(message) => formatter.write_str(message),
            Self::Io(error) => error.fmt(formatter),
            Self::Publication(failure) => super::FailureMessage(failure).fmt(formatter),
        }
    }
}

pub(super) struct Destination {
    directory: PathBuf,
    identity: same_file::Handle,
    json: PathBuf,
    summary: PathBuf,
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
                std::fs::create_dir(path).map_err(Error::Io)?;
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

    pub(super) fn publish(&self, collector: &Collector) -> Result<(), Error> {
        let json = collector.json().map_err(Error::Io)?;
        let summary = collector.summary().map_err(Error::Io)?;
        for (path, contents) in [(&self.json, json), (&self.summary, summary)] {
            self.verify()?;
            if collector.drew_secrets() {
                wizc::runtime::files::publish_private(path, &contents).map_err(Error::Io)?;
            } else {
                super::output::publish_new(path, &contents)
                    .map_err(Error::Publication)?
                    .report();
            }
        }
        Ok(())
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
}

fn path_with_name(path: &Path, name: &str) -> Result<PathBuf, Error> {
    let bytes = path.as_os_str().as_encoded_bytes().len();
    if bytes > 16_384 {
        return Err(Error::Destination(
            "observation destination exceeds path capacity",
        ));
    }
    let mut joined = PathBuf::new();
    joined
        .try_reserve_exact(bytes + name.len() + 1)
        .map_err(|_| Error::Destination("observation path allocation refused"))?;
    joined.push(path);
    if !name.is_empty() {
        joined.push(name);
    }
    Ok(joined)
}

#[cfg(test)]
mod tests;
