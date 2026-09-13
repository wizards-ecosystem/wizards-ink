use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

struct Host {
    stdout: std::io::Stdout,
    stderr: std::io::Stderr,
}

impl wizrt::Platform for Host {
    type Error = std::io::Error;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        self.stdout.write_all(text.as_bytes())
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        self.stderr.write_all(text.as_bytes())
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args_os();
    let _program = arguments.next();
    let Some(path) = arguments.next().map(PathBuf::from) else {
        eprintln!("usage: wizrun <artifact>");
        return ExitCode::from(2);
    };
    if arguments.next().is_some() {
        eprintln!("usage: wizrun <artifact>");
        return ExitCode::from(2);
    }
    let bytes = match read_artifact(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("error: cannot read {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let mut host = Host {
        stdout: std::io::stdout(),
        stderr: std::io::stderr(),
    };
    match wizrt::run(&bytes, &mut host) {
        Ok(_) => ExitCode::SUCCESS,
        Err(wizrt::ExecutionError::Decode(wizrt::DecodeError::UnknownVersion)) => {
            eprintln!("error: artifact version is unsupported");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn read_artifact(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let declared_length = file.metadata()?.len();
    if declared_length > wizrt::MAX_ARTIFACT_BYTES as u64 {
        return Err(artifact_too_large());
    }

    read_bounded(
        &mut file,
        declared_length as usize,
        wizrt::MAX_ARTIFACT_BYTES,
    )
}

fn read_bounded(
    reader: &mut impl Read,
    declared_length: usize,
    max_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    if declared_length > max_bytes {
        return Err(artifact_too_large());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(declared_length)
        .map_err(|_| allocation_failed())?;
    let mut chunk = [0_u8; 8192];
    loop {
        if bytes.len() == max_bytes {
            return match read_retry(reader, &mut chunk[..1])? {
                0 => Ok(bytes),
                _ => Err(artifact_too_large()),
            };
        }
        let read_length = chunk.len().min(max_bytes - bytes.len());
        let read = read_retry(reader, &mut chunk[..read_length])?;
        if read == 0 {
            return Ok(bytes);
        }
        reserve_growth(&mut bytes, read, max_bytes)?;
        bytes.extend_from_slice(&chunk[..read]);
    }
}

fn read_retry(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match reader.read(buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

fn reserve_growth(bytes: &mut Vec<u8>, additional: usize, max_bytes: usize) -> std::io::Result<()> {
    let Some(target) = planned_capacity(bytes.len(), bytes.capacity(), additional, max_bytes)?
    else {
        return Ok(());
    };
    bytes
        .try_reserve_exact(target - bytes.len())
        .map_err(|_| allocation_failed())
}

fn planned_capacity(
    length: usize,
    capacity: usize,
    additional: usize,
    max_bytes: usize,
) -> std::io::Result<Option<usize>> {
    let required = length
        .checked_add(additional)
        .filter(|required| *required <= max_bytes)
        .ok_or_else(artifact_too_large)?;
    if required <= capacity {
        return Ok(None);
    }
    Ok(Some(
        capacity
            .checked_mul(2)
            .unwrap_or(max_bytes)
            .max(required)
            .min(max_bytes),
    ))
}

fn artifact_too_large() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!(
            "artifact exceeds the {}-byte limit",
            wizrt::MAX_ARTIFACT_BYTES
        ),
    )
}

fn allocation_failed() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::OutOfMemory,
        "cannot allocate the artifact buffer",
    )
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::{Cursor, ErrorKind, Read};

    use super::{planned_capacity, read_bounded, read_retry};

    const SCRIPTED_FAILURE: &str = "scripted read failure";

    enum Event {
        Data(&'static [u8]),
        Error(ErrorKind),
        Eof,
    }

    /// A reader that follows a finite script and refuses any read past its
    /// end, so a retry that should not happen fails now instead of spinning.
    struct Scripted {
        events: VecDeque<Event>,
        reads: usize,
    }

    impl Scripted {
        fn new(events: impl IntoIterator<Item = Event>) -> Self {
            Self {
                events: events.into_iter().collect(),
                reads: 0,
            }
        }
    }

    impl Read for Scripted {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            match self.events.pop_front() {
                Some(Event::Data(bytes)) => {
                    let taken = bytes.len().min(buffer.len());
                    buffer[..taken].copy_from_slice(&bytes[..taken]);
                    if taken < bytes.len() {
                        self.events.push_front(Event::Data(&bytes[taken..]));
                    }
                    Ok(taken)
                }
                Some(Event::Error(kind)) => Err(std::io::Error::new(kind, SCRIPTED_FAILURE)),
                Some(Event::Eof) => Ok(0),
                None => panic!("read {} runs past the end of the script", self.reads),
            }
        }
    }

    #[test]
    fn bounded_reader_handles_underreported_growth() {
        let source = vec![0x5a; 24_577];
        let bytes = read_bounded(&mut Cursor::new(&source), 0, 32_768).unwrap();

        assert_eq!(bytes, source);
    }

    #[test]
    fn reader_growth_is_geometric_and_capped() {
        assert_eq!(planned_capacity(0, 0, 8192, 32_768).unwrap(), Some(8192));
        assert_eq!(
            planned_capacity(8192, 8192, 8192, 32_768).unwrap(),
            Some(16_384)
        );
        assert_eq!(
            planned_capacity(16_384, 16_384, 8192, 32_768).unwrap(),
            Some(32_768)
        );
        assert_eq!(planned_capacity(24_577, 32_768, 1, 32_768).unwrap(), None);
        assert_eq!(planned_capacity(40, 40, 1, 64).unwrap(), Some(64));
    }

    #[test]
    fn bounded_reader_probes_beyond_the_exact_limit() {
        let exact = vec![0x5a; 16];
        assert_eq!(
            read_bounded(&mut Cursor::new(&exact), 0, 16).unwrap(),
            exact
        );

        let oversized = vec![0x5a; 17];
        assert_eq!(
            read_bounded(&mut Cursor::new(oversized), 0, 16)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn an_interrupted_read_is_retried_and_the_data_after_it_is_kept() {
        let mut reader = Scripted::new([
            Event::Error(ErrorKind::Interrupted),
            Event::Data(b"wizzy"),
            Event::Eof,
        ]);

        assert_eq!(read_bounded(&mut reader, 0, 64).unwrap(), b"wizzy");
        assert_eq!(reader.reads, 3);
    }

    #[test]
    fn other_read_errors_propagate_at_once_with_their_kind_and_message() {
        for kind in [
            ErrorKind::TimedOut,
            ErrorKind::WouldBlock,
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidData,
            ErrorKind::Other,
        ] {
            let mut reader = Scripted::new([Event::Error(kind), Event::Data(b"never read")]);

            let error = read_bounded(&mut reader, 0, 64).unwrap_err();

            assert_eq!(error.kind(), kind, "{kind:?}");
            assert_eq!(error.to_string(), SCRIPTED_FAILURE, "{kind:?}");
            assert_eq!(reader.reads, 1, "{kind:?}");
            assert_eq!(reader.events.len(), 1, "{kind:?}");
        }
    }

    #[test]
    fn an_error_after_data_discards_the_partial_artifact() {
        let mut reader = Scripted::new([Event::Data(b"abc"), Event::Error(ErrorKind::TimedOut)]);

        let error = read_bounded(&mut reader, 0, 64).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(reader.reads, 2);
    }

    #[test]
    fn an_error_during_the_limit_probe_propagates() {
        let mut reader = Scripted::new([
            Event::Data(b"abcd"),
            Event::Error(ErrorKind::PermissionDenied),
        ]);

        let error = read_bounded(&mut reader, 0, 4).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), SCRIPTED_FAILURE);
        assert_eq!(reader.reads, 2);
    }

    #[test]
    fn an_interrupted_limit_probe_is_retried_and_eof_keeps_the_exact_payload() {
        let mut reader = Scripted::new([
            Event::Data(b"abcd"),
            Event::Error(ErrorKind::Interrupted),
            Event::Eof,
        ]);

        assert_eq!(read_bounded(&mut reader, 0, 4).unwrap(), b"abcd");
        assert_eq!(reader.reads, 3);
    }

    #[test]
    fn read_retry_repeats_only_interrupted_reads() {
        let mut buffer = [0_u8; 8];
        let mut reader = Scripted::new([
            Event::Error(ErrorKind::Interrupted),
            Event::Error(ErrorKind::Interrupted),
            Event::Data(b"x"),
        ]);
        assert_eq!(read_retry(&mut reader, &mut buffer).unwrap(), 1);
        assert_eq!(reader.reads, 3);

        let mut reader = Scripted::new([Event::Error(ErrorKind::WouldBlock), Event::Data(b"x")]);
        assert_eq!(
            read_retry(&mut reader, &mut buffer).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert_eq!(reader.reads, 1);
    }
}
