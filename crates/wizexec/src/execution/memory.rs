use super::TaskKey;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryLimit {
    pub limit: u64,
    pub attempted: u64,
    pub task: TaskKey,
}

#[derive(Debug)]
pub(crate) struct GuestMemory {
    limit: u64,
    live: u64,
    task: TaskKey,
}

impl GuestMemory {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            limit,
            live: 0,
            task: TaskKey::ROOT,
        }
    }

    pub(crate) fn resume(&mut self, task: TaskKey) {
        self.task = task;
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Result<(), Box<MemoryLimit>> {
        let bytes = bytes as u64;
        if bytes > self.limit - self.live {
            return Err(Box::new(MemoryLimit {
                limit: self.limit,
                attempted: self.live.saturating_add(bytes),
                task: self.task,
            }));
        }
        self.live += bytes;
        Ok(())
    }

    pub(crate) fn release(&mut self, bytes: usize) {
        self.live = self
            .live
            .checked_sub(bytes as u64)
            .expect("released memory was live");
    }

    pub(crate) fn live(&self) -> u64 {
        self.live
    }
}
