use std::sync::atomic::{AtomicU32, Ordering};

use super::{CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, canonical_sort_work};

/// How many speculations are open. While one is, a diagnostic is not charged: the outermost
/// commit charges what it keeps.
#[derive(Default)]
pub(crate) struct SpeculationDepth(AtomicU32);

pub(crate) trait Budget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError>;
    fn poll(&self) -> Result<(), CompilerError>;
    fn stop_error(&self, error: CompilerError) -> CompilerError;
    fn overflow_error(&self) -> CompilerError;
    /// The depth this budget's request keeps, or `None` for a budget that never speculates.
    fn speculation(&self) -> Option<&SpeculationDepth>;

    fn enter_speculation(&self) {
        self.speculation()
            .expect("a budget that speculates")
            .0
            .fetch_add(1, Ordering::Relaxed);
    }

    fn leave_speculation(&self) {
        self.speculation()
            .expect("a budget that speculates")
            .0
            .fetch_sub(1, Ordering::Relaxed);
    }

    fn speculating(&self) -> bool {
        self.speculation()
            .is_some_and(|depth| depth.0.load(Ordering::Relaxed) != 0)
    }

    /// Whether a speculation encloses the innermost open one, so what that one keeps is not yet the answer's.
    fn encloses_speculation(&self) -> bool {
        self.speculation()
            .is_some_and(|depth| depth.0.load(Ordering::Relaxed) > 1)
    }

    fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            work,
            ..CompilerUsage::default()
        })
    }

    /// Prepays bounded retirement before its owner exists.
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.work(work)
    }

    fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            storage,
            ..CompilerUsage::default()
        })
    }

    fn nodes(&self, count: u64) -> Result<(), CompilerError> {
        self.storage(
            count
                .checked_mul(LOGICAL_NODE_BYTES)
                .ok_or_else(|| self.overflow_error())?,
        )
    }

    fn lookup(&self, key_bytes: u64) -> Result<(), CompilerError> {
        self.work(
            key_bytes
                .checked_add(1)
                .ok_or_else(|| self.overflow_error())?,
        )
    }

    fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.work(canonical_sort_work(items, key_bytes).ok_or_else(|| self.overflow_error())?)
    }
}
