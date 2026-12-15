use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use crate::execution::{GuestMemory, MemoryCharge, MemoryLimit, TaskKey};
use crate::interp::heap::{record_byte_slice, record_bytes_copied};
use wizir::numeric::{FixedInt, IntKind};

use super::{Heap, HeapPayload, Value};

/// Contiguous binary data: shared storage plus this value's window. A slice shares in O(1); a
/// write to shared storage first copies only the window ([ADR-0134]).
///
#[derive(Clone)]
pub struct WzBytes {
    storage: Heap<Vec<u8>>,
    start: usize,
    len: usize,
}

impl WzBytes {
    pub(super) fn admit(&self, memory: &GuestMemory, task: TaskKey) -> Result<(), MemoryLimit> {
        self.storage.admit(memory, task, Vec::capacity)
    }

    pub fn try_from_slice<E>(
        bytes: &[u8],
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        Self::try_from_iter(bytes.iter().copied(), reserve)
    }

    pub fn try_from_iter<E>(
        bytes: impl ExactSizeIterator<Item = u8>,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        let len = bytes.len();
        let reservation = Heap::<Vec<u8>>::reserve_with(len, reserve)?;
        let mut storage = Vec::with_capacity(len);
        storage.extend(bytes);
        Ok(Self {
            storage: reservation.fill(storage),
            start: 0,
            len,
        })
    }

    pub fn try_from_vec<E>(
        bytes: Vec<u8>,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        let len = bytes.len();
        let reservation = Heap::<Vec<u8>>::reserve_with(bytes.capacity(), reserve)?;
        Ok(Self {
            storage: reservation.fill(bytes),
            start: 0,
            len,
        })
    }

    pub fn new(bytes: Vec<u8>) -> Self {
        let len = bytes.len();
        Self {
            storage: Heap::new(bytes),
            start: 0,
            len,
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.storage[self.start..self.start + self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn prepare_write<E>(
        &mut self,
        additional: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(), E> {
        let start = self.start;
        let len = self.len;
        let required = len.saturating_add(additional);
        let unique = self.storage.is_unique();
        let capacity = if !unique {
            required
        } else if required > self.storage.capacity() {
            required.max(self.storage.capacity().saturating_mul(2))
        } else {
            self.storage.capacity()
        };
        self.storage
            .prepare_storage(capacity, reserve, |previous| {
                let mut storage = Vec::with_capacity(capacity);
                storage.extend_from_slice(&previous[start..start + len]);
                record_bytes_copied(len);
                storage
            })?;
        if unique {
            self.trim_unique();
            self.storage.make_mut().reserve_exact(capacity - len);
        }
        self.start = 0;
        self.storage.storage_committed(self.storage.capacity());
        Ok(())
    }

    pub(super) fn storage_count(&self) -> usize {
        self.storage.strong_count()
    }

    #[must_use]
    pub fn slice(&self, start: usize, end: usize) -> Self {
        debug_assert!(start <= end && end <= self.len);
        record_byte_slice(self.storage.len() - (end - start));
        Self {
            storage: self.storage.clone(),
            start: self.start + start,
            len: end - start,
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.separate();
        let (start, end) = (self.start, self.start + self.len);
        &mut self.storage.make_mut()[start..end]
    }

    pub fn extend(&mut self, bytes: &[u8]) {
        self.own_exactly().extend_from_slice(bytes);
        self.len += bytes.len();
    }

    pub fn replace_range(&mut self, range: Range<usize>, bytes: &[u8]) {
        debug_assert!(range.start <= range.end && range.end <= self.len);
        let storage = self.own_exactly();
        storage.splice(range, bytes.iter().copied());
        self.len = storage.len();
    }

    /// The window as storage of its own when shared, so a write never reaches another value.
    fn separate(&mut self) {
        if self.storage.is_unique() {
            return;
        }
        self.prepare_write(0, |_| Ok::<_, std::convert::Infallible>(None))
            .unwrap();
    }

    /// Unique storage that holds exactly the window, ready to grow.
    fn own_exactly(&mut self) -> &mut Vec<u8> {
        self.separate();
        self.trim_unique();
        self.storage.make_mut()
    }

    fn trim_unique(&mut self) {
        if self.start != 0 || self.len != self.storage.len() {
            let (start, len) = (self.start, self.len);
            let storage = self.storage.make_mut();
            storage.truncate(start + len);
            storage.drain(..start);
            self.start = 0;
        }
    }
}

/// `Bytes[01 ff 7a]`: every byte in two hex digits.
impl fmt::Display for WzBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Bytes[")?;
        for (index, byte) in self.as_slice().iter().enumerate() {
            if index > 0 {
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
    pub fn byte(byte: u8) -> Self {
        Self::Fixed(FixedInt::wrap(IntKind::U8, u128::from(byte)))
    }

    pub fn as_byte(&self) -> u8 {
        let Self::Fixed(byte) = self else {
            unreachable!("a Byte survived checking")
        };
        byte.bits() as u8
    }
}

impl HeapPayload for Vec<u8> {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {}
}
