use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use crate::interp::heap::{record_byte_slice, record_bytes_copied, record_cow_clone};
use crate::numeric::{FixedInt, IntKind};

use super::{Heap, HeapPayload, Value};

/// Contiguous binary data: shared storage plus the window this value sees.
/// A slice shares the storage in O(1); a write to shared storage first
/// copies only the visible window ([ADR-0134]).
///
/// [ADR-0134]: ../../../../docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md
#[derive(Clone)]
pub struct WzBytes {
    storage: Heap<Vec<u8>>,
    start: usize,
    len: usize,
}

impl WzBytes {
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        let len = bytes.len();
        Self {
            storage: Heap::new(bytes),
            start: 0,
            len,
        }
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        &self.storage[self.start..self.start + self.len]
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn storage_count(&self) -> usize {
        self.storage.strong_count()
    }

    #[must_use]
    pub(crate) fn slice(&self, start: usize, end: usize) -> Self {
        debug_assert!(start <= end && end <= self.len);
        record_byte_slice(self.storage.len() - (end - start));
        Self {
            storage: self.storage.clone(),
            start: self.start + start,
            len: end - start,
        }
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        self.separate();
        let (start, end) = (self.start, self.start + self.len);
        &mut self.storage.make_mut()[start..end]
    }

    pub(crate) fn extend(&mut self, bytes: &[u8]) {
        self.own_exactly().extend_from_slice(bytes);
        self.len += bytes.len();
    }

    pub(crate) fn replace_range(&mut self, range: Range<usize>, bytes: &[u8]) {
        debug_assert!(range.start <= range.end && range.end <= self.len);
        let storage = self.own_exactly();
        storage.splice(range, bytes.iter().copied());
        self.len = storage.len();
    }

    /// The window as storage of its own when the storage is shared, so a
    /// write never reaches another value.
    fn separate(&mut self) {
        if self.storage.is_unique() {
            return;
        }
        let window = self.as_slice().to_vec();
        record_cow_clone(window.len());
        record_bytes_copied(window.len());
        self.storage = Heap::new(window);
        self.start = 0;
    }

    /// Unique storage that holds exactly the window, ready to grow.
    fn own_exactly(&mut self) -> &mut Vec<u8> {
        self.separate();
        if self.start != 0 || self.len != self.storage.len() {
            let (start, len) = (self.start, self.len);
            let storage = self.storage.make_mut();
            storage.truncate(start + len);
            storage.drain(..start);
            self.start = 0;
        }
        self.storage.make_mut()
    }
}

/// `Bytes[01 ff 7a]`: every byte in two hex digits.
impl fmt::Display for WzBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Bytes[")?;
        for (at, byte) in self.as_slice().iter().enumerate() {
            if at > 0 {
                formatter.write_str(" ")?;
            }
            write!(formatter, "{byte:02x}")?;
        }
        formatter.write_str("]")
    }
}

impl PartialEq for WzBytes {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for WzBytes {}

impl PartialOrd for WzBytes {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for WzBytes {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

impl Hash for WzBytes {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl fmt::Debug for WzBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl Value {
    pub(crate) fn byte(byte: u8) -> Self {
        Self::Fixed(FixedInt::wrap(IntKind::U8, u128::from(byte)))
    }

    /// The byte a `Byte` value holds.
    pub(crate) fn as_byte(&self) -> u8 {
        let Self::Fixed(byte) = self else {
            unreachable!("a Byte survived checking")
        };
        byte.bits() as u8
    }
}

impl HeapPayload for Vec<u8> {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {}
}

#[cfg(test)]
mod tests;
