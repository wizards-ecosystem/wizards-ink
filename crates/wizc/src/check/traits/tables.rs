use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::{Table, Trait};
use crate::check::types::ModuleId;
use crate::check::types::materialize::Materializer;
use crate::check::world::World;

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
#[derive(Default)]
pub(in crate::check) struct TableCache {
    settled: bool,
    opaque_owners: HashSet<ModuleId>,
    memo: Mutex<Memo>,
}

#[derive(Default)]
struct Memo {
    tables: HashMap<(Trait, Option<ModuleId>), Arc<Table>>,
    capacity: u64,
}

pub(super) enum Solved {
    Fresh(Table),
    Shared(Arc<Table>),
}

impl TableCache {
    pub(in crate::check) fn settle(&mut self, opaque_owners: HashSet<ModuleId>) {
        self.settled = true;
        self.opaque_owners = opaque_owners;
        self.memo
            .get_mut()
            .expect("trait table memo")
            .tables
            .clear();
    }

    pub(in crate::check) fn unsettle(&mut self) {
        self.settled = false;
        self.opaque_owners.clear();
        self.memo
            .get_mut()
            .expect("trait table memo")
            .tables
            .clear();
    }

    pub(in crate::check) fn entries(&self) -> usize {
        self.memo.lock().expect("trait table memo").tables.len()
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
        let key = (wanted, self.opaque_owners.contains(&from).then_some(from));
        meter.work(1)?;
        if let Some(table) = self.published(&key) {
            meter.poll()?;
            return Ok(Solved::Shared(table));
        }
        let table = Table::solve(world, wanted, from, meter)?;
        meter.nodes(1)?;
        let mut memo = self.memo.lock().expect("trait table memo");
        let Memo { tables, capacity } = &mut *memo;
        if let Some(published) = tables.get(&key).map(Arc::clone) {
            drop(memo);
            table.prepare_drop(meter)?;
            meter.poll()?;
            return Ok(Solved::Shared(published));
        }
        let table = Arc::new(table);
        meter.grow_map(tables, capacity, 1)?;
        tables.insert(key, Arc::clone(&table));
        drop(memo);
        meter.poll()?;
        Ok(Solved::Shared(table))
    }

    fn published(&self, key: &(Trait, Option<ModuleId>)) -> Option<Arc<Table>> {
        self.memo
            .lock()
            .expect("trait table memo")
            .tables
            .get(key)
            .map(Arc::clone)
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Barrier, mpsc};
    use std::time::Duration;

    use super::*;
    use crate::check::types::ModuleId;
    use crate::check::types::materialize::Controlled;
    use crate::compiler_control::materialize::Budget;
    use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};

    /// Blocks the first charge a `Table::solve` makes for its own storage, which
    /// is the first charge `TableCache::solve` itself does not make.
    struct Gated {
        control: CompilerControl,
        entered: Barrier,
        release: Barrier,
        gated: AtomicBool,
    }

    impl Gated {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                control: CompilerControl::new(Default::default()),
                entered: Barrier::new(2),
                release: Barrier::new(2),
                gated: AtomicBool::new(false),
            })
        }
    }

    impl Budget for Gated {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            if usage.storage > 0 && !self.gated.swap(true, Ordering::SeqCst) {
                self.entered.wait();
                self.release.wait();
            }
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    fn settled() -> TableCache {
        let mut cache = TableCache::default();
        cache.settle(HashSet::new());
        cache
    }

    fn solve(cache: &TableCache, world: &World, wanted: Trait) -> Arc<Table> {
        let control = CompilerControl::new(Default::default());
        match cache
            .solve(world, wanted, ModuleId(u32::MAX), &Controlled(&control))
            .expect("an unconstrained solve")
        {
            Solved::Shared(table) => table,
            Solved::Fresh(_) => panic!("a settled cache publishes every table"),
        }
    }

    #[test]
    fn concurrent_trait_misses_produce_identical_results() {
        let world = World::new();
        let cache = settled();
        let start = Barrier::new(8);
        let tables = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        solve(&cache, &world, Trait::Show)
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().expect("a solving thread"))
                .collect::<Vec<_>>()
        });

        let canonical = &tables[0];
        for table in &tables {
            assert!(Arc::ptr_eq(canonical, table));
            assert_eq!(table.wanted, Trait::Show);
            assert_eq!(table.from, ModuleId(u32::MAX));
        }
    }

    #[test]
    fn unrelated_cache_hits_do_not_wait_for_a_slow_miss() {
        let world = World::new();
        let cache = settled();
        let warm = solve(&cache, &world, Trait::Eq);
        let gate = Gated::new();

        std::thread::scope(|scope| {
            let cache = &cache;
            let world = &world;
            let slow = {
                let gate = Arc::clone(&gate);
                scope.spawn(move || {
                    cache
                        .solve(world, Trait::Show, ModuleId(u32::MAX), &Controlled(&*gate))
                        .expect("the gated solve")
                })
            };
            gate.entered.wait();
            let (sender, receiver) = mpsc::channel();
            scope.spawn(move || {
                let _ = sender.send(solve(cache, world, Trait::Eq));
            });
            let hit = receiver
                .recv_timeout(Duration::from_secs(30))
                .expect("a hit must not wait behind a solve in flight");
            assert!(Arc::ptr_eq(&warm, &hit));
            gate.release.wait();
            slow.join().expect("the gated solve");
        });
    }

    #[test]
    fn cancelled_trait_solve_does_not_poison_the_cache() {
        let world = World::new();
        let cache = settled();
        let control = CompilerControl::new(Default::default());
        control.stop(CompilerError::Cancelled);
        let refused = cache
            .solve(
                &world,
                Trait::Show,
                ModuleId(u32::MAX),
                &Controlled(&control),
            )
            .err()
            .expect("a cancelled operation refuses");
        assert_eq!(refused, CompilerError::Cancelled);
        assert!(cache.published(&(Trait::Show, None)).is_none());

        let table = solve(&cache, &world, Trait::Show);
        assert_eq!(table.wanted, Trait::Show);
        assert!(Arc::ptr_eq(
            &table,
            &cache.published(&(Trait::Show, None)).expect("published")
        ));
    }

    #[test]
    fn racing_publish_leaves_a_valid_canonical_entry() {
        let world = World::new();
        let cache = settled();
        let gate = Gated::new();

        let (late, early) = std::thread::scope(|scope| {
            let cache = &cache;
            let world = &world;
            let late = {
                let gate = Arc::clone(&gate);
                scope.spawn(move || {
                    match cache
                        .solve(world, Trait::Show, ModuleId(u32::MAX), &Controlled(&*gate))
                        .expect("the gated solve")
                    {
                        Solved::Shared(table) => table,
                        Solved::Fresh(_) => panic!("a settled cache publishes every table"),
                    }
                })
            };
            gate.entered.wait();
            let early = solve(cache, world, Trait::Show);
            gate.release.wait();
            (late.join().expect("the gated solve"), early)
        });

        assert!(Arc::ptr_eq(&late, &early));
        assert_eq!(late.wanted, Trait::Show);
    }
}
