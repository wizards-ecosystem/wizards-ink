use std::collections::VecDeque;
use std::io::{ErrorKind, Read};

use super::read_bounded;

const SCRIPTED_FAILURE: &str = "scripted read failure";

enum Event {
    Data(&'static [u8]),
    Error(ErrorKind),
    Eof,
}

/// A reader that refuses any read past its script, so an unwanted retry fails instead of spinning.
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
