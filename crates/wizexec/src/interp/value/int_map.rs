use std::collections::HashMap;

#[derive(Clone, Default, Debug)]
pub(crate) struct IntMap {
    pub(crate) entries: Vec<(i64, i64)>,
    dense: Vec<Option<usize>>,
    sparse: HashMap<i64, usize>,
}

impl IntMap {
    pub(crate) fn get(&self, key: i64) -> Option<i64> {
        if let Ok(at) = usize::try_from(key)
            && self.entries.get(at).is_some_and(|entry| entry.0 == key)
        {
            return Some(self.entries[at].1);
        }
        Some(self.entries[self.indexed_position(key)?].1)
    }

    pub(crate) fn insert(&mut self, key: i64, value: i64) {
        if let Ok(at) = usize::try_from(key)
            && self.entries.get(at).is_some_and(|entry| entry.0 == key)
        {
            self.entries[at].1 = value;
            return;
        }
        if let Some(at) = self.indexed_position(key) {
            self.entries[at].1 = value;
            return;
        }
        let at = self.entries.len();
        self.entries.push((key, value));
        self.index(key, at);
    }

    pub(crate) fn supports_raw_append(&self) -> bool {
        self.dense.is_empty() && self.sparse.is_empty()
    }

    fn indexed_position(&self, key: i64) -> Option<usize> {
        usize::try_from(key)
            .ok()
            .and_then(|key| self.dense.get(key))
            .copied()
            .flatten()
            .or_else(|| self.sparse.get(&key).copied())
    }

    fn index(&mut self, key: i64, at: usize) {
        let Ok(dense_key) = usize::try_from(key) else {
            self.sparse.insert(key, at);
            return;
        };
        if dense_key == at {
            return;
        }
        if dense_key >= self.dense.len() {
            let limit = self.dense.len().saturating_mul(2).max(1024);
            if dense_key > limit {
                self.sparse.insert(key, at);
                return;
            }
            self.dense.resize(dense_key + 1, None);
        }
        self.dense[dense_key] = Some(at);
    }

    /// # Safety
    ///
    /// Every entry between the current length and `len` has been initialized in place.
    pub(crate) unsafe fn sync_len(&mut self, len: usize) {
        let start = self.entries.len();
        assert!(
            (start..=self.entries.capacity()).contains(&len),
            "native map length stays within its initialized append window"
        );
        if len > start {
            // SAFETY: `len` is within the capacity, and the caller initialized the entries below it.
            unsafe { self.entries.set_len(len) };
        }
        for index in start..len {
            self.index(self.entries[index].0, index);
        }
    }
}
