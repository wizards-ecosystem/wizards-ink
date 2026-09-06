use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::{Table, Trait};
use crate::check::types::ModuleId;
use crate::check::types::materialize::Materializer;
use crate::check::world::World;

/// Solved conformance tables, shared across every question asked of a world
/// whose nominal shapes are settled. While shapes are still changing, every
/// question solves afresh against the current declarations.
#[derive(Default)]
pub(in crate::check) struct TableCache {
    settled: bool,
    memo: Mutex<Memo>,
}

#[derive(Default)]
struct Memo {
    tables: HashMap<(Trait, ModuleId), Arc<Table>>,
    capacity: u64,
}

pub(super) enum Solved {
    Fresh(Table),
    Shared(Arc<Table>),
}

impl TableCache {
    pub(in crate::check) fn settle(&mut self) {
        self.settled = true;
        self.memo
            .get_mut()
            .expect("trait table memo")
            .tables
            .clear();
    }

    pub(in crate::check) fn unsettle(&mut self) {
        self.settled = false;
        self.memo
            .get_mut()
            .expect("trait table memo")
            .tables
            .clear();
    }

    pub(super) fn solve<M: Materializer>(
        &self,
        world: &World,
        wanted: Trait,
        from: ModuleId,
        meter: &M,
    ) -> Result<Solved, M::Error> {
        meter.work(1)?;
        if !self.settled {
            return Table::solve(world, wanted, from, meter).map(Solved::Fresh);
        }
        let mut memo = self.memo.lock().expect("trait table memo");
        let Memo { tables, capacity } = &mut *memo;
        meter.work(1)?;
        if let Some(table) = tables.get(&(wanted, from)) {
            meter.poll()?;
            return Ok(Solved::Shared(Arc::clone(table)));
        }
        let table = Arc::new(Table::solve(world, wanted, from, meter)?);
        meter.nodes(1)?;
        meter.grow_map(tables, capacity, 1)?;
        tables.insert((wanted, from), Arc::clone(&table));
        meter.poll()?;
        Ok(Solved::Shared(table))
    }
}

impl Solved {
    pub(super) fn table(&self) -> &Table {
        match self {
            Self::Fresh(table) => table,
            Self::Shared(table) => table,
        }
    }

    pub(super) fn release<M: Materializer>(self, meter: &M) -> Result<(), M::Error> {
        match self {
            Self::Fresh(table) => table.prepare_drop(meter),
            Self::Shared(_) => meter.work(1),
        }
    }
}
