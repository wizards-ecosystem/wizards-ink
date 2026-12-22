use std::fmt;
use std::path::{Path, PathBuf};

use wizexec::runtime::observations::Collector;

use crate::transaction;

pub(crate) enum Error {
    Destination(&'static str),
    Io(std::io::Error),
    Publication(transaction::Failure),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Destination(message) => formatter.write_str(message),
            Self::Io(error) => wizexec::io::io_reason(error).fmt(formatter),
            Self::Publication(failure) => formatter.write_str(&failure.message),
        }
    }
}

pub(crate) struct Destination {
    directory: PathBuf,
    identity: same_file::Handle,
    json: PathBuf,
    summary: PathBuf,
}

impl Destination {
    pub(crate) fn prepare(path: &Path) -> Result<Self, Error> {
        let directory = path.to_path_buf();
        let json = path.join("observations.json");
        let summary = path.join("summary.txt");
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

    pub(crate) fn publish(&self, collector: &Collector) -> Result<(), Error> {
        let json = collector.json().map_err(Error::Io)?;
        let summary = collector.summary().map_err(Error::Io)?;
        for (path, contents) in [(&self.json, json), (&self.summary, summary)] {
            self.verify()?;
            if collector.drew_secrets() {
                wizexec::runtime::files::publish_private(path, &contents).map_err(Error::Io)?;
            } else {
                transaction::publish_new(path, &contents, None).map_err(Error::Publication)?;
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
