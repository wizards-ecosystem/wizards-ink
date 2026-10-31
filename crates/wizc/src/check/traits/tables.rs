use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::check::types::ModuleId;
use crate::check::types::materialize::Materializer;
use crate::check::types::materialize::Producer;
use crate::check::world::World;

use super::{ALL, Table, Trait};

/// Solved conformance tables, shared across every question asked of a world
/// whose nominal shapes are settled. While shapes are still changing, every
/// question solves afresh against the current declarations.
///
/// A miss solves outside the memo lock, so a whole-world solve never blocks an
/// unrelated hit. Two threads may then solve the same key; the second publish
/// loses and its table is retired, which costs one duplicate solve and keeps one
/// canonical entry per key.
///
/// A table depends on the asking module only through the opaque nominals that
/// module owns, so every module owning none shares one table per trait.
pub(in crate::check) struct TableCache {
    settled: bool,
    opaque_owners: OpaqueOwners,
    memo: Mutex<Memo>,
}

impl TableCache {
    pub(in crate::check) fn is_settled(&self) -> bool {
        self.settled
    }

    pub(in crate::check) fn unsettled<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        let opaque_owners = OpaqueOwners::new(meter)?;
        let memo = Memo::new(0, meter)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let cache = Self {
            settled: false,
            opaque_owners,
            memo: Mutex::new(memo),
        };
        meter.poll()?;
        Ok(cache)
    }

    pub(in crate::check) fn settled<M: Producer>(
        opaque_owners: OpaqueOwners,
        meter: &M,
    ) -> Result<Self, M::Error> {
        let domains = meter.add(opaque_owners.len(), 1)?;
        let mut entries = 0;
        for _ in ALL {
            entries = meter.add(entries, domains)?;
        }
        let memo = Memo::new(entries, meter)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let cache = Self {
            settled: true,
            opaque_owners,
            memo: Mutex::new(memo),
        };
        meter.poll()?;
        Ok(cache)
    }

    pub(in crate::check) fn prepare_drop<M: Producer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        self.opaque_owners.prepare_drop(meter)?;
        meter.work(1)?;
        let domains = meter.add(self.opaque_owners.len(), 1)?;
        let mut maximum = 0;
        if self.settled {
            for _ in ALL {
                maximum = meter.add(maximum, domains)?;
            }
        }
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        let mut snapshot = Vec::new();
        let mut capacity = 0;
        meter.grow(&mut snapshot, &mut capacity, maximum)?;
        for _ in 0..maximum {
            meter.nodes(1)?;
            meter.prepay_retirement(7)?;
        }
        meter.work(maximum)?;
        meter.poll()?;
        {
            let memo = self.memo.lock().expect("trait table memo");
            assert!(memo.tables.len() <= maximum, "trait memo key domain");
            for (key, table) in &memo.tables {
                snapshot.push((*key, Arc::clone(table)));
            }
        }
        let outcome = (|| {
            Memo::prepare_entries_drop(snapshot.iter().map(|(key, table)| (key, table)), meter)?;
            meter.work(1)?;
            for (key, _) in &snapshot {
                meter.work(Memo::entry_retirement_work(key))?;
                meter.work(2)?;
            }
            meter.poll()
        })();
        drop(snapshot);
        outcome
    }

    pub(in crate::check) fn entries(&self) -> usize {
        self.memo.lock().expect("trait table memo").tables.len()
    }

    pub(super) fn solve<M: Producer>(
        &self,
        world: &World,
        wanted: Trait,
        from: ModuleId,
        meter: &M,
    ) -> Result<Solved, M::Error> {
        meter.work(1)?;
        if !self.settled {
            let table = Table::solve(world, wanted, from, meter)?;
            return Solved::fresh(table, meter);
        }
        let opaque = self.opaque_owners.contains(&from, meter)?;
        meter.prepay_retirement(Memo::key_retirement_work(opaque))?;
        let key = (wanted, opaque.then_some(from));
        meter.poll()?;
        meter.work(1)?;
        meter.work(Memo::key_lookup_work(&key))?;
        let present = self
            .memo
            .lock()
            .expect("trait table memo")
            .tables
            .contains_key(&key);
        if present {
            meter.prepay_retirement(1)?;
            meter.work(Memo::key_lookup_work(&key))?;
            meter.poll()?;
            let memo = self.memo.lock().expect("trait table memo");
            let table = Arc::clone(
                memo.tables
                    .get(&key)
                    .expect("settled trait tables are not removed through a shared borrow"),
            );
            drop(memo);
            meter.poll()?;
            meter.work(Memo::key_retirement_work(key.1.is_some()))?;
            meter.poll()?;
            let _ = key;
            return Solved::shared(table, meter);
        }
        meter.poll()?;
        let table = Table::solve(world, wanted, from, meter)?;
        let table = self.publish(key, table, meter)?;
        Solved::shared(table, meter)
    }

    fn publish<M: Producer>(
        &self,
        key: (Trait, Option<ModuleId>),
        table: Table,
        meter: &M,
    ) -> Result<Arc<Table>, M::Error> {
        meter.nodes(2)?;
        meter.prepay_retirement(2)?;
        let table = Arc::new(table);
        meter.poll()?;
        meter.prepay_retirement(1)?;
        meter.prepay_retirement(1)?;
        let entry = MemoEntry { key, table };
        meter.prepay_retirement(1)?;
        let lookup_work = Memo::key_lookup_work(&entry.key);
        meter.work(meter.add(lookup_work, lookup_work)?)?;
        meter.poll()?;
        let mut memo = self.memo.lock().expect("trait table memo");
        let has_space = memo.tables.len() < memo.capacity as usize;
        let result = if memo.tables.contains_key(&entry.key) {
            Publish::Lost {
                published: Arc::clone(
                    memo.tables
                        .get(&entry.key)
                        .expect("a published trait table"),
                ),
                discarded: entry,
            }
        } else {
            assert!(has_space, "a settled trait memo has reserved capacity");
            let published = Arc::clone(&entry.table);
            let MemoEntry { key, table } = entry;
            assert!(
                memo.tables.insert(key, table).is_none(),
                "a new trait table"
            );
            Publish::Won(published)
        };
        drop(memo);
        meter.work(1)?;
        meter.poll()?;
        let table = match result {
            Publish::Won(table) => table,
            Publish::Lost {
                published,
                discarded,
            } => {
                meter.work(Memo::entry_retirement_work(&discarded.key))?;
                meter.work(2)?;
                meter.poll()?;
                let MemoEntry { key, table } = discarded;
                let _ = key;
                Arc::into_inner(table)
                    .expect("an unpublished trait table")
                    .prepare_drop(meter)?;
                published
            }
        };
        meter.poll()?;
        Ok(table)
    }
}

impl Default for TableCache {
    fn default() -> Self {
        use crate::check::types::materialize::{Ordinary, ordinary};

        ordinary(Self::unsettled(&Ordinary))
    }
}

struct Memo {
    tables: HashMap<(Trait, Option<ModuleId>), Arc<Table>>,
    capacity: u64,
}

impl Memo {
    fn new<M: Producer>(entries: usize, meter: &M) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let mut memo = Self {
            tables: HashMap::new(),
            capacity: 0,
        };
        meter.grow_map(&mut memo.tables, &mut memo.capacity, entries)?;
        meter.poll()?;
        Ok(memo)
    }

    fn key_retirement_work(opaque: bool) -> usize {
        3 + usize::from(opaque)
    }

    fn key_lookup_work(key: &(Trait, Option<ModuleId>)) -> usize {
        3 + 4 * usize::from(key.1.is_some())
    }

    fn entry_retirement_work(key: &(Trait, Option<ModuleId>)) -> usize {
        1 + Self::key_retirement_work(key.1.is_some())
    }

    fn prepare_entries_drop<'entries, M: Materializer>(
        entries: impl Iterator<Item = (&'entries (Trait, Option<ModuleId>), &'entries Arc<Table>)>,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(2)?;
        for (key, table) in entries {
            meter.work(Self::entry_retirement_work(key))?;
            meter.work(2)?;
            table.prepare_drop(meter)?;
        }
        meter.poll()
    }
}

pub(in crate::check) struct OpaqueOwners {
    values: HashSet<ModuleId>,
    capacity: u64,
}

impl OpaqueOwners {
    pub(in crate::check) fn new<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let owners = Self {
            values: HashSet::new(),
            capacity: 0,
        };
        meter.poll()?;
        Ok(owners)
    }

    pub(in crate::check) fn insert<M: Producer>(
        &mut self,
        module: ModuleId,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(5)?;
        if self.values.contains(&module) {
            meter.poll()?;
            return Ok(());
        }
        meter.nodes(1)?;
        meter.grow_set(&mut self.values, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        meter.poll()?;
        assert!(self.values.insert(module), "a new opaque owner");
        Ok(())
    }

    fn contains<M: Materializer>(&self, module: &ModuleId, meter: &M) -> Result<bool, M::Error> {
        meter.work(5)?;
        let contains = self.values.contains(module);
        meter.poll()?;
        Ok(contains)
    }

    fn len(&self) -> usize {
        self.values.len()
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.values.len())?;
        meter.poll()
    }
}

pub(super) enum Solved {
    Fresh(Table),
    Shared(Arc<Table>),
}

impl Solved {
    pub(super) fn table(&self) -> &Table {
        match self {
            Self::Fresh(table) => table,
            Self::Shared(table) => table,
        }
    }

    pub(super) fn release<M: Materializer>(self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.poll()?;
        match self {
            Self::Fresh(table) => table.prepare_drop(meter),
            Self::Shared(table) => {
                meter.work(1)?;
                meter.poll()?;
                drop(table);
                Ok(())
            }
        }
    }

    fn fresh<M: Producer>(table: Table, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        let solved = Self::Fresh(table);
        meter.poll()?;
        Ok(solved)
    }

    fn shared<M: Producer>(table: Arc<Table>, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        let solved = Self::Shared(table);
        meter.poll()?;
        Ok(solved)
    }
}

struct MemoEntry {
    key: (Trait, Option<ModuleId>),
    table: Arc<Table>,
}

enum Publish {
    Won(Arc<Table>),
    Lost {
        published: Arc<Table>,
        discarded: MemoEntry,
    },
}

#[cfg(test)]
mod tests;
