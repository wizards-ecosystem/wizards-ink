use super::{CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, canonical_sort_work};

pub(crate) trait Budget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError>;
    fn poll(&self) -> Result<(), CompilerError>;
    fn stop_error(&self, error: CompilerError) -> CompilerError;
    fn overflow_error(&self) -> CompilerError;

    /// While one is open a diagnostic is not charged: the outermost commit charges what it keeps.
    fn enter_speculation(&self) {}

    fn leave_speculation(&self) {}

    fn speculating(&self) -> bool {
        false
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
