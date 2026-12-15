use crate::seq::{Holds, Seq};
use crate::value::{Value, equal, hashed};

/// A `Map`'s entries or a `Set`'s members (`V = ()`), in insertion order with keys unique under structural
/// equality. Each entry keeps the stamp it was inserted with, and an index sorted by structural hash and
/// stamp leads to it, so a lookup, an insertion and a removal are O(log n) and a copy is O(1).
#[derive(Clone, Debug)]
pub struct Table<V> {
    entries: Seq<Entry<V>>,
    index: Seq<(u64, u64)>,
}

#[derive(Clone, Debug)]
struct Entry<V> {
    stamp: u64,
    key: Value,
    value: V,
}

impl<V> Default for Table<V> {
    fn default() -> Self {
        Self {
            entries: Seq::new(),
            index: Seq::new(),
        }
    }
}

impl<V: Clone> Table<V> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry's position in insertion order, and its place in the index.
    fn find(&self, key: &Value) -> Option<(usize, usize)> {
        let hash = hashed(key);
        let mut at = self.index.rank(|(stored, _)| *stored < hash);
        while let Some(&(stored, stamp)) = self.index.get(at) {
            if stored != hash {
                return None;
            }
            let position = self.entries.rank(|entry| entry.stamp < stamp);
            if self
                .entries
                .get(position)
                .is_some_and(|entry| equal(&entry.key, key))
            {
                return Some((position, at));
            }
            at += 1;
        }
        None
    }

    pub fn contains(&self, key: &Value) -> bool {
        self.find(key).is_some()
    }

    pub fn get(&self, key: &Value) -> Option<&V> {
        let (position, _) = self.find(key)?;
        self.entries.get(position).map(|entry| &entry.value)
    }

    pub fn get_mut(&mut self, key: &Value) -> Option<&mut V> {
        let (position, _) = self.find(key)?;
        self.entries.get_mut(position).map(|entry| &mut entry.value)
    }

    /// A new key joins at the end; a present one keeps its position, takes the new key and value, and the
    /// displaced value is returned.
    pub fn insert(&mut self, key: Value, value: V) -> Option<V> {
        if let Some((position, _)) = self.find(&key) {
            let entry = self.entries.get_mut(position)?;
            entry.key = key;
            return Some(std::mem::replace(&mut entry.value, value));
        }
        let hash = hashed(&key);
        let stamp = self.entries.last().map_or(0, |entry| entry.stamp + 1);
        self.entries.push(Entry { stamp, key, value });
        let at = self.index.rank(|(stored, _)| *stored <= hash);
        self.index.insert(at, (hash, stamp));
        None
    }

    pub fn remove(&mut self, key: &Value) -> Option<(Value, V)> {
        let (position, at) = self.find(key)?;
        self.index.remove(at);
        self.entries
            .remove(position)
            .map(|entry| (entry.key, entry.value))
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Value, &V)> {
        self.entries.iter().map(|entry| (&entry.key, &entry.value))
    }

    pub fn keys(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.entries.iter().map(|entry| &entry.key)
    }
}

impl<V: Holds> Holds for Entry<V> {
    fn holds(&self) -> bool {
        self.value.holds()
    }
}

impl<V: Holds> Table<V> {
    /// Whether a value holds what `Holds` looks for.
    pub fn holds(&self) -> bool {
        self.entries.holds()
    }

    /// The values that hold what `Holds` looks for, in insertion order.
    pub fn held(&self) -> Vec<&V> {
        self.entries
            .held()
            .into_iter()
            .map(|entry| &entry.value)
            .collect()
    }
}

impl<V: Clone> FromIterator<(Value, V)> for Table<V> {
    fn from_iter<I: IntoIterator<Item = (Value, V)>>(entries: I) -> Self {
        let mut table = Self::default();
        for (key, value) in entries {
            table.insert(key, value);
        }
        table
    }
}
