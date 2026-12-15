use std::fmt;
use std::sync::atomic::{Ordering, compiler_fence};

use super::{HeapPayload, Value};

/// The bytes behind a `Secret`, zeroed when the last reference drops ([ADR-0139]).
pub struct ZeroedBytes(Vec<u8>);

impl ZeroedBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    pub(super) fn storage_bytes(&self) -> usize {
        self.0.capacity()
    }

    fn wipe(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: `byte` is a valid, aligned, exclusive reference.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        compiler_fence(Ordering::SeqCst);
        self.0.clear();
    }
}

impl Drop for ZeroedBytes {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl fmt::Debug for ZeroedBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

impl HeapPayload for ZeroedBytes {
    fn drain_into(&mut self, _work: &mut Vec<Value>) {
        self.wipe();
    }
}

/// Whether the operands are equal, reading every position of the longer whatever the first difference.
pub fn compare(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        difference |= usize::from(std::hint::black_box(a ^ b));
    }
    std::hint::black_box(difference) == 0
}
