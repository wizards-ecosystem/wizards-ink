use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::{ALL, Table, Trait};
use crate::check::types::ModuleId;
use crate::check::types::materialize::Materializer;
use crate::check::types::materialize::Producer;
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
pub(in crate::check) struct TableCache {
    settled: bool,
    opaque_owners: OpaqueOwners,
    memo: Mutex<Memo>,
}

struct Memo {
    tables: HashMap<(Trait, Option<ModuleId>), Arc<Table>>,
    capacity: u64,
}

pub(in crate::check) struct OpaqueOwners {
    values: HashSet<ModuleId>,
    capacity: u64,
}

pub(super) enum Solved {
    Fresh(Table),
    Shared(Arc<Table>),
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

impl Default for TableCache {
    fn default() -> Self {
        use crate::check::types::materialize::{Ordinary, ordinary};

        ordinary(Self::unsettled(&Ordinary))
    }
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

    fn len(&self) -> usize {
        self.values.len()
    }

    fn contains<M: Materializer>(&self, module: &ModuleId, meter: &M) -> Result<bool, M::Error> {
        meter.work(5)?;
        let contains = self.values.contains(module);
        meter.poll()?;
        Ok(contains)
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.values.len())?;
        meter.poll()
    }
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

    fn prepare_entries_drop<'a, M: Materializer>(
        entries: impl Iterator<Item = (&'a (Trait, Option<ModuleId>), &'a Arc<Table>)>,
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

impl Solved {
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
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Barrier, Condvar, PoisonError, mpsc};
    use std::thread::Scope;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::check::types::ModuleId;
    use crate::check::types::materialize::{Controlled, Ordinary, ordinary};
    use crate::compiler_control::materialize::Budget;
    use crate::compiler_control::{
        CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
    };

    fn limited(work: u64, storage: u64) -> CompilerControl {
        CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn assert_exact(
        work: u64,
        storage: u64,
        run: impl Fn(&CompilerControl) -> Result<(), CompilerError>,
    ) {
        let mut cases = vec![(work, storage, true), (work - 1, storage, false)];
        if storage != 0 {
            cases.push((work, storage - 1, false));
        }
        for (work_limit, storage_limit, succeeds) in cases {
            let control = limited(work_limit, storage_limit);
            let result = run(&control);
            if succeeds {
                result.unwrap();
                assert_eq!(
                    control.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Stop {
        Error,
        Cancel,
        Panic,
    }

    const STOPS: [Stop; 3] = [Stop::Error, Stop::Cancel, Stop::Panic];

    struct AdmissionBudget {
        control: CompilerControl,
        target: Option<(usize, Stop)>,
        seen: Cell<usize>,
        admitted: RefCell<Vec<u64>>,
        usage_at_stop: Cell<Option<CompilerUsage>>,
    }

    impl AdmissionBudget {
        fn new(target: Option<(usize, Stop)>) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                target,
                seen: Cell::new(0),
                admitted: RefCell::new(Vec::new()),
                usage_at_stop: Cell::new(None),
            }
        }

        fn assert_stopped(&self, expected: &[u64]) {
            assert_eq!(self.seen.get(), expected.len());
            assert_eq!(self.admitted.borrow().as_slice(), expected);
            assert_eq!(
                self.control.usage(),
                self.usage_at_stop.get().expect("admission stop usage")
            );
        }
    }

    impl Budget for AdmissionBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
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

        fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
            self.control.admit_retirement(work)?;
            self.admitted.borrow_mut().push(work);
            let seen = self.seen.get() + 1;
            self.seen.set(seen);
            let Some((target, stop)) = self.target else {
                return Ok(());
            };
            if seen != target {
                return Ok(());
            }
            self.usage_at_stop.set(Some(self.control.usage()));
            match stop {
                Stop::Error => Err(CompilerError::Invalidated),
                Stop::Cancel => {
                    self.control.cancel_handle().cancel();
                    Ok(())
                }
                Stop::Panic => panic!("trait table admission {target}"),
            }
        }
    }

    struct PollBudget {
        control: CompilerControl,
        target: usize,
        stop: Stop,
        seen: Cell<usize>,
        usage_at_stop: Cell<Option<CompilerUsage>>,
    }

    impl PollBudget {
        fn new(target: usize, stop: Stop) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                target,
                stop,
                seen: Cell::new(0),
                usage_at_stop: Cell::new(None),
            }
        }

        fn assert_stopped(&self) {
            assert_eq!(self.seen.get(), self.target);
            assert_eq!(
                self.control.usage(),
                self.usage_at_stop.get().expect("poll stop usage")
            );
        }
    }

    impl Budget for PollBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let seen = self.seen.get() + 1;
            self.seen.set(seen);
            if seen == self.target {
                self.usage_at_stop.set(Some(self.control.usage()));
                match self.stop {
                    Stop::Error => return Err(CompilerError::Invalidated),
                    Stop::Cancel => {
                        self.control.cancel_handle().cancel();
                    }
                    Stop::Panic => panic!("trait table poll {seen}"),
                }
            }
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    fn assert_stop<T>(stop: Stop, run: impl FnOnce() -> Result<T, CompilerError>) {
        match stop {
            Stop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
            Stop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
            Stop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
    }

    /// How long one side of a rendezvous waits for the other before the wait
    /// itself is the failure.
    const PATIENCE: Duration = Duration::from_secs(30);

    /// A rendezvous whose every wait is bounded and whose release cannot be
    /// skipped. The worker announces its arrival and holds; the controller
    /// waits for the arrival, works, and releases through a guard that fires on
    /// a panic as well as on a return, so a failing assertion is reported
    /// instead of leaving a held worker for the scoped join to wait on forever.
    struct Gate {
        patience: Duration,
        state: Mutex<GateState>,
        changed: Condvar,
    }

    #[derive(Default)]
    struct GateState {
        arrived: bool,
        released: bool,
        worker_done: bool,
    }

    impl Gate {
        fn new(patience: Duration) -> Self {
            Self {
                patience,
                state: Mutex::new(GateState::default()),
                changed: Condvar::new(),
            }
        }

        fn update(&self, change: impl FnOnce(&mut GateState)) {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            change(&mut state);
            drop(state);
            self.changed.notify_all();
        }

        fn wait_until(&self, done: impl Fn(&GateState) -> bool) -> bool {
            let deadline = Instant::now() + self.patience;
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            while !done(&state) {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                state = self
                    .changed
                    .wait_timeout(state, deadline - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            true
        }

        fn arrive_and_hold(&self) {
            self.update(|state| state.arrived = true);
            assert!(
                self.wait_until(|state| state.released),
                "the controller never released the held worker"
            );
        }

        /// A worker that finishes without reaching the gate is reported, not
        /// waited for.
        fn await_arrival(&self) {
            let in_time = self.wait_until(|state| state.arrived || state.worker_done);
            let arrived = self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .arrived;
            assert!(in_time, "the worker never reached the gate");
            assert!(arrived, "the worker finished without reaching the gate");
        }
    }

    /// Releases the gate when dropped, on every exit of the controlling scope.
    struct Release<'a>(&'a Gate);

    impl Drop for Release<'_> {
        fn drop(&mut self) {
            self.0.update(|state| state.released = true);
        }
    }

    /// Marks the worker finished when dropped, on a panic as well as a return.
    struct WorkerDone<'a>(&'a Gate);

    impl Drop for WorkerDone<'_> {
        fn drop(&mut self) {
            self.0.update(|state| state.worker_done = true);
        }
    }

    /// Holds the first charge a `Table::solve` makes for its own storage, which
    /// is the first charge `TableCache::solve` itself does not make, until the
    /// controller releases it. `fault` makes the held worker panic on release,
    /// which is one of the harness failure paths the harness tests exercise.
    struct Gated {
        control: CompilerControl,
        gate: Gate,
        gated: AtomicBool,
        fault: AtomicBool,
    }

    impl Gated {
        fn new() -> Arc<Self> {
            Self::with_patience(PATIENCE)
        }

        fn with_patience(patience: Duration) -> Arc<Self> {
            Arc::new(Self {
                control: CompilerControl::new(Default::default()),
                gate: Gate::new(patience),
                gated: AtomicBool::new(false),
                fault: AtomicBool::new(false),
            })
        }
    }

    impl Budget for Gated {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            if usage.storage > 0 && !self.gated.swap(true, Ordering::SeqCst) {
                self.gate.arrive_and_hold();
                assert!(
                    !self.fault.load(Ordering::SeqCst),
                    "the held worker faulted after its release"
                );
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
        settled_for(None)
    }

    fn settled_for(owner: Option<ModuleId>) -> TableCache {
        let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
        if let Some(owner) = owner {
            ordinary(owners.insert(owner, &Ordinary));
        }
        ordinary(TableCache::settled(owners, &Ordinary))
    }

    fn empty_world() -> World {
        let mut world = World::new();
        world.structs.clear();
        world.enums.clear();
        world
    }

    fn empty_table(wanted: Trait, from: ModuleId) -> Table {
        let world = empty_world();
        ordinary(Table::solve(&world, wanted, from, &Ordinary))
    }

    fn retire_arc<M: Materializer>(table: Arc<Table>, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.poll()?;
        drop(table);
        Ok(())
    }

    fn published(cache: &TableCache, key: &(Trait, Option<ModuleId>)) -> Option<Arc<Table>> {
        cache
            .memo
            .lock()
            .expect("trait table memo")
            .tables
            .get(key)
            .map(Arc::clone)
    }

    #[test]
    fn root_and_collection_owners_have_exact_lifecycle_costs() {
        assert_exact(4, 64, |control| {
            let meter = Controlled(control);
            let owners = OpaqueOwners::new(&meter)?;
            owners.prepare_drop(&meter)
        });
        assert_exact(4, 64, |control| {
            let meter = Controlled(control);
            let memo = Memo::new(0, &meter)?;
            Memo::prepare_entries_drop(memo.tables.iter(), &meter)
        });
        assert_exact(14, 256, |control| {
            let meter = Controlled(control);
            let cache = TableCache::unsettled(&meter)?;
            cache.prepare_drop(&meter)
        });
        assert_exact(70, 816, |control| {
            let meter = Controlled(control);
            let owners = OpaqueOwners::new(&meter)?;
            let cache = TableCache::settled(owners, &meter)?;
            cache.prepare_drop(&meter)
        });
    }

    #[test]
    fn immutable_retirement_callbacks_run_outside_the_memo_lock() {
        struct Unlocked<'a> {
            cache: &'a TableCache,
            control: CompilerControl,
        }
        impl Budget for Unlocked<'_> {
            fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
                assert!(self.cache.memo.try_lock().is_ok());
                self.control.charge(usage)
            }
            fn poll(&self) -> Result<(), CompilerError> {
                assert!(self.cache.memo.try_lock().is_ok());
                self.control.poll()
            }
            fn stop_error(&self, error: CompilerError) -> CompilerError {
                assert!(self.cache.memo.try_lock().is_ok());
                self.control.stop_error(error)
            }
            fn overflow_error(&self) -> CompilerError {
                assert!(self.cache.memo.try_lock().is_ok());
                self.control.overflow_error()
            }
        }
        let cache = settled_for(Some(ModuleId(7)));
        ordinary(cache.publish(
            (Trait::Show, Some(ModuleId(7))),
            empty_table(Trait::Show, ModuleId(7)),
            &Ordinary,
        ));
        let budget = Unlocked {
            cache: &cache,
            control: CompilerControl::new(CompilerProfile::default()),
        };
        cache.prepare_drop(&Controlled(&budget)).unwrap();
        assert_eq!(cache.entries(), 1);
    }

    #[test]
    fn immutable_retirement_preserves_memo_poison_failure() {
        let cache = settled();
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _memo = cache.memo.lock().unwrap();
            panic!("poison trait memo");
        }));
        assert!(poisoned.is_err());
        let retirement = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cache.prepare_drop(&Ordinary)
        }));
        assert!(retirement.is_err());
    }

    #[test]
    fn immutable_retirement_snapshot_preserves_published_tables_at_every_stop() {
        let cache = settled();
        let key = (Trait::Show, None);
        let table =
            ordinary(cache.publish(key, empty_table(Trait::Show, ModuleId(u32::MAX)), &Ordinary));
        let success = AdmissionBudget::new(None);
        cache.prepare_drop(&Controlled(&success)).unwrap();
        let admissions = success.admitted.borrow().clone();
        assert_eq!(admissions, [1, 7, 7, 7, 7, 7, 7, 7]);
        let usage = success.control.usage();
        assert_exact(usage.work, usage.storage, |control| {
            cache.prepare_drop(&Controlled(control))
        });
        for stop in STOPS {
            for target in 1..=admissions.len() {
                let budget = AdmissionBudget::new(Some((target, stop)));
                assert_stop(stop, || cache.prepare_drop(&Controlled(&budget)));
                budget.assert_stopped(&admissions[..target]);
                assert!(Arc::ptr_eq(&table, &published(&cache, &key).unwrap()));
                assert_eq!(cache.entries(), 1);
            }
        }
        let count = PollBudget::new(usize::MAX, Stop::Error);
        cache.prepare_drop(&Controlled(&count)).unwrap();
        for stop in STOPS {
            for target in 1..=count.seen.get() {
                let budget = PollBudget::new(target, stop);
                assert_stop(stop, || cache.prepare_drop(&Controlled(&budget)));
                budget.assert_stopped();
                assert!(Arc::ptr_eq(&table, &published(&cache, &key).unwrap()));
                assert_eq!(cache.entries(), 1);
            }
        }
    }

    #[test]
    fn opaque_insertion_and_duplicate_lookup_have_exact_costs() {
        assert_exact(9, 96, |control| {
            let meter = Controlled(control);
            let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
            owners.insert(ModuleId(7), &meter)?;
            assert!(owners.values.contains(&ModuleId(7)));
            owners.prepare_drop(&meter)
        });
        assert_exact(5, 0, |control| {
            let meter = Controlled(control);
            let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
            ordinary(owners.insert(ModuleId(7), &Ordinary));
            let before = (owners.values.len(), owners.capacity);
            owners.insert(ModuleId(7), &meter)?;
            assert_eq!((owners.values.len(), owners.capacity), before);
            Ok(())
        });
    }

    #[test]
    fn settled_miss_and_hit_have_exact_key_and_publication_costs() {
        for (owner, miss_work, hit_work) in [(None, 35, 23), (Some(ModuleId(7)), 48, 33)] {
            let from = owner.unwrap_or(ModuleId(u32::MAX));
            assert_exact(miss_work, 192, |control| {
                let meter = Controlled(control);
                let world = empty_world();
                let cache = settled_for(owner);
                let solved = cache.solve(&world, Trait::Show, from, &meter)?;
                solved.release(&meter)?;
                assert_eq!(cache.entries(), 1);
                Ok(())
            });
            assert_exact(hit_work, 0, |control| {
                let meter = Controlled(control);
                let world = empty_world();
                let cache = settled_for(owner);
                let warm = ordinary(cache.solve(&world, Trait::Show, from, &Ordinary));
                ordinary(warm.release(&Ordinary));
                let solved = cache.solve(&world, Trait::Show, from, &meter)?;
                solved.release(&meter)?;
                assert_eq!(cache.entries(), 1);
                Ok(())
            });
        }
    }

    #[test]
    fn won_and_lost_publication_bill_the_typed_entry_reservation_exactly() {
        for (owner, won_work, lost_work) in [(None, 13, 24), (Some(ModuleId(7)), 21, 33)] {
            let from = owner.unwrap_or(ModuleId(u32::MAX));
            let key = (Trait::Show, owner);
            assert_exact(won_work, 128, |control| {
                let meter = Controlled(control);
                let cache = settled_for(owner);
                let table = cache.publish(key, empty_table(Trait::Show, from), &meter)?;
                assert_eq!(cache.entries(), 1);
                retire_arc(table, &meter)
            });
            assert_exact(lost_work, 128, |control| {
                let meter = Controlled(control);
                let cache = settled_for(owner);
                let canonical =
                    ordinary(cache.publish(key, empty_table(Trait::Show, from), &Ordinary));
                let table = cache.publish(key, empty_table(Trait::Show, from), &meter)?;
                assert!(Arc::ptr_eq(&canonical, &table));
                assert_eq!(cache.entries(), 1);
                retire_arc(table, &meter)
            });
        }
    }

    #[test]
    fn constructors_admit_every_root_before_it_exists() {
        let opaque = AdmissionBudget::new(None);
        OpaqueOwners::new(&Controlled(&opaque)).unwrap();
        assert_eq!(opaque.admitted.borrow().as_slice(), [2]);
        let memo = AdmissionBudget::new(None);
        Memo::new(0, &Controlled(&memo)).unwrap();
        assert_eq!(memo.admitted.borrow().as_slice(), [2]);
        let cache = AdmissionBudget::new(None);
        TableCache::unsettled(&Controlled(&cache)).unwrap();
        const CACHE: [u64; 3] = [2, 2, 2];
        assert_eq!(cache.admitted.borrow().as_slice(), CACHE);
        let cache = AdmissionBudget::new(None);
        let owners = OpaqueOwners::new(&Controlled(&cache)).unwrap();
        TableCache::settled(owners, &Controlled(&cache)).unwrap();
        assert_eq!(cache.admitted.borrow().as_slice(), CACHE);

        for stop in STOPS {
            let budget = AdmissionBudget::new(Some((1, stop)));
            assert_stop(stop, || OpaqueOwners::new(&Controlled(&budget)));
            budget.assert_stopped(&[2]);

            let budget = AdmissionBudget::new(Some((1, stop)));
            assert_stop(stop, || Memo::new(0, &Controlled(&budget)));
            budget.assert_stopped(&[2]);
        }
        for target in 1..=CACHE.len() {
            for stop in STOPS {
                let budget = AdmissionBudget::new(Some((target, stop)));
                assert_stop(stop, || TableCache::unsettled(&Controlled(&budget)));
                budget.assert_stopped(&CACHE[..target]);

                let budget = AdmissionBudget::new(Some((target, stop)));
                assert_stop(stop, || {
                    let owners = OpaqueOwners::new(&Controlled(&budget))?;
                    TableCache::settled(owners, &Controlled(&budget))
                });
                budget.assert_stopped(&CACHE[..target]);
            }
        }
    }

    #[test]
    fn opaque_insert_admission_refusal_preserves_members_and_capacity() {
        let success = AdmissionBudget::new(None);
        let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
        owners.insert(ModuleId(8), &Controlled(&success)).unwrap();
        assert_eq!(success.admitted.borrow().as_slice(), [1]);
        assert_eq!(owners.values, HashSet::from([ModuleId(8)]));

        for stop in STOPS {
            let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
            ordinary(owners.insert(ModuleId(7), &Ordinary));
            owners.values.clear();
            let capacity = owners.capacity;
            let budget = AdmissionBudget::new(Some((1, stop)));
            assert_stop(stop, || owners.insert(ModuleId(8), &Controlled(&budget)));
            budget.assert_stopped(&[1]);
            assert!(owners.values.is_empty());
            assert_eq!(owners.capacity, capacity);
        }
    }

    #[test]
    fn hit_and_miss_admissions_leave_only_complete_memo_entries() {
        let world = empty_world();
        for owner in [None, Some(ModuleId(7))] {
            let from = owner.unwrap_or(ModuleId(u32::MAX));
            let key_work = 3 + u64::from(owner.is_some());
            let hit = [key_work, 1, 1];
            let miss = [key_work, 5, 2, 1, 1, 1, 1];

            let cache = settled_for(owner);
            let warm = ordinary(cache.solve(&world, Trait::Show, from, &Ordinary));
            ordinary(warm.release(&Ordinary));
            let success = AdmissionBudget::new(None);
            let solved = cache
                .solve(&world, Trait::Show, from, &Controlled(&success))
                .unwrap();
            solved.release(&Controlled(&success)).unwrap();
            assert_eq!(success.admitted.borrow().as_slice(), hit);

            let cache = settled_for(owner);
            let success = AdmissionBudget::new(None);
            let solved = cache
                .solve(&world, Trait::Show, from, &Controlled(&success))
                .unwrap();
            solved.release(&Controlled(&success)).unwrap();
            assert_eq!(success.admitted.borrow().as_slice(), miss);

            for target in 1..=hit.len() {
                for stop in STOPS {
                    let cache = settled_for(owner);
                    let warm = ordinary(cache.solve(&world, Trait::Show, from, &Ordinary));
                    ordinary(warm.release(&Ordinary));
                    let budget = AdmissionBudget::new(Some((target, stop)));
                    assert_stop(stop, || {
                        cache.solve(&world, Trait::Show, from, &Controlled(&budget))
                    });
                    budget.assert_stopped(&hit[..target]);
                    assert_eq!(cache.entries(), 1);
                }
            }

            for target in 1..=miss.len() {
                for stop in STOPS {
                    let cache = settled_for(owner);
                    let budget = AdmissionBudget::new(Some((target, stop)));
                    assert_stop(stop, || {
                        cache.solve(&world, Trait::Show, from, &Controlled(&budget))
                    });
                    budget.assert_stopped(&miss[..target]);
                    assert_eq!(cache.entries(), usize::from(target == miss.len()));
                }
            }
        }
    }

    #[test]
    fn won_and_lost_publication_admit_the_same_real_wrappers() {
        const ADMISSIONS: [u64; 4] = [2, 1, 1, 1];
        let key = (Trait::Show, None);
        for lost in [false, true] {
            let cache = settled();
            let canonical = lost.then(|| {
                ordinary(cache.publish(
                    key,
                    empty_table(Trait::Show, ModuleId(u32::MAX)),
                    &Ordinary,
                ))
            });
            let success = AdmissionBudget::new(None);
            let returned = cache
                .publish(
                    key,
                    empty_table(Trait::Show, ModuleId(u32::MAX)),
                    &Controlled(&success),
                )
                .unwrap();
            assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);
            if let Some(canonical) = canonical {
                assert!(Arc::ptr_eq(&canonical, &returned));
            }
            assert_eq!(cache.entries(), 1);

            for target in 1..=ADMISSIONS.len() {
                for stop in STOPS {
                    let cache = settled();
                    let canonical = lost.then(|| {
                        ordinary(cache.publish(
                            key,
                            empty_table(Trait::Show, ModuleId(u32::MAX)),
                            &Ordinary,
                        ))
                    });
                    let budget = AdmissionBudget::new(Some((target, stop)));
                    assert_stop(stop, || {
                        cache.publish(
                            key,
                            empty_table(Trait::Show, ModuleId(u32::MAX)),
                            &Controlled(&budget),
                        )
                    });
                    budget.assert_stopped(&ADMISSIONS[..target]);
                    assert_eq!(cache.entries(), usize::from(lost));
                    if let Some(canonical) = canonical {
                        assert!(Arc::ptr_eq(
                            &canonical,
                            &published(&cache, &key).expect("the canonical entry")
                        ));
                    }
                }
            }
        }
    }

    #[test]
    fn constructors_and_solved_wrappers_poll_after_construction() {
        for stop in STOPS {
            let budget = PollBudget::new(2, stop);
            assert_stop(stop, || OpaqueOwners::new(&Controlled(&budget)));
            budget.assert_stopped();

            let budget = PollBudget::new(3, stop);
            assert_stop(stop, || Memo::new(0, &Controlled(&budget)));
            budget.assert_stopped();

            let budget = PollBudget::new(7, stop);
            assert_stop(stop, || TableCache::unsettled(&Controlled(&budget)));
            budget.assert_stopped();

            let budget = PollBudget::new(7, stop);
            assert_stop(stop, || {
                let owners = OpaqueOwners::new(&Controlled(&budget))?;
                TableCache::settled(owners, &Controlled(&budget))
            });
            budget.assert_stopped();

            let budget = PollBudget::new(2, stop);
            assert_stop(stop, || {
                Solved::fresh(
                    empty_table(Trait::Show, ModuleId(u32::MAX)),
                    &Controlled(&budget),
                )
            });
            budget.assert_stopped();

            let budget = PollBudget::new(2, stop);
            assert_stop(stop, || {
                Solved::shared(
                    Arc::new(empty_table(Trait::Show, ModuleId(u32::MAX))),
                    &Controlled(&budget),
                )
            });
            budget.assert_stopped();
        }
    }

    #[test]
    fn duplicate_and_owner_lookup_poll_before_returning() {
        for stop in STOPS {
            let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
            ordinary(owners.insert(ModuleId(7), &Ordinary));
            let before = (owners.values.clone(), owners.capacity);
            let budget = PollBudget::new(1, stop);
            assert_stop(stop, || owners.insert(ModuleId(7), &Controlled(&budget)));
            budget.assert_stopped();
            assert_eq!((owners.values, owners.capacity), before);

            for module in [ModuleId(7), ModuleId(8)] {
                let owners = {
                    let mut owners = ordinary(OpaqueOwners::new(&Ordinary));
                    ordinary(owners.insert(ModuleId(7), &Ordinary));
                    owners
                };
                let budget = PollBudget::new(1, stop);
                assert_stop(stop, || owners.contains(&module, &Controlled(&budget)));
                budget.assert_stopped();
            }
        }
    }

    #[test]
    fn solved_release_polls_before_each_destructive_step() {
        for stop in STOPS {
            let budget = PollBudget::new(1, stop);
            let solved = ordinary(Solved::fresh(
                empty_table(Trait::Show, ModuleId(u32::MAX)),
                &Ordinary,
            ));
            assert_stop(stop, || solved.release(&Controlled(&budget)));
            budget.assert_stopped();

            for target in 1..=2 {
                let budget = PollBudget::new(target, stop);
                let solved = ordinary(Solved::shared(
                    Arc::new(empty_table(Trait::Show, ModuleId(u32::MAX))),
                    &Ordinary,
                ));
                assert_stop(stop, || solved.release(&Controlled(&budget)));
                budget.assert_stopped();
            }
        }
    }

    #[test]
    fn won_and_lost_publication_poll_before_lock_commit_and_disposal() {
        let key = (Trait::Show, None);
        for stop in STOPS {
            for target in [2, 6, 7, 8] {
                let cache = settled();
                let budget = PollBudget::new(target, stop);
                assert_stop(stop, || {
                    cache.publish(
                        key,
                        empty_table(Trait::Show, ModuleId(u32::MAX)),
                        &Controlled(&budget),
                    )
                });
                budget.assert_stopped();
                assert_eq!(cache.entries(), usize::from(target >= 7));
            }

            for target in [2, 6, 7, 8, 9, 10] {
                let cache = settled();
                let canonical = ordinary(cache.publish(
                    key,
                    empty_table(Trait::Show, ModuleId(u32::MAX)),
                    &Ordinary,
                ));
                let budget = PollBudget::new(target, stop);
                assert_stop(stop, || {
                    cache.publish(
                        key,
                        empty_table(Trait::Show, ModuleId(u32::MAX)),
                        &Controlled(&budget),
                    )
                });
                budget.assert_stopped();
                assert_eq!(cache.entries(), 1);
                assert!(Arc::ptr_eq(
                    &canonical,
                    &published(&cache, &key).expect("the canonical entry")
                ));
            }
        }
    }

    #[test]
    fn hit_and_miss_have_a_final_poll_after_the_solved_wrapper_exists() {
        for hit in [false, true] {
            let world = empty_world();
            let count = PollBudget::new(usize::MAX, Stop::Error);
            let cache = settled();
            if hit {
                let warm =
                    ordinary(cache.solve(&world, Trait::Show, ModuleId(u32::MAX), &Ordinary));
                ordinary(warm.release(&Ordinary));
            }
            cache
                .solve(&world, Trait::Show, ModuleId(u32::MAX), &Controlled(&count))
                .unwrap();
            let final_poll = count.seen.get();

            for stop in STOPS {
                let cache = settled();
                if hit {
                    let warm =
                        ordinary(cache.solve(&world, Trait::Show, ModuleId(u32::MAX), &Ordinary));
                    ordinary(warm.release(&Ordinary));
                }
                let budget = PollBudget::new(final_poll, stop);
                assert_stop(stop, || {
                    cache.solve(
                        &world,
                        Trait::Show,
                        ModuleId(u32::MAX),
                        &Controlled(&budget),
                    )
                });
                budget.assert_stopped();
                assert_eq!(cache.entries(), 1);
            }
        }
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

    /// One controlled interleaving: a gated `Show` solve on a scoped worker,
    /// `during` on the controller once the worker holds at the gate, and the
    /// release on every exit path before the scope joins the worker.
    fn while_a_solve_is_held<'env>(
        cache: &'env TableCache,
        world: &'env World,
        gate: &'env Arc<Gated>,
        during: impl for<'scope> FnOnce(&'scope Scope<'scope, 'env>),
    ) -> Result<Solved, CompilerError> {
        std::thread::scope(|scope| {
            let worker = {
                let gate = Arc::clone(gate);
                scope.spawn(move || {
                    let _done = WorkerDone(&gate.gate);
                    cache.solve(world, Trait::Show, ModuleId(u32::MAX), &Controlled(&*gate))
                })
            };
            let release = Release(&gate.gate);
            gate.gate.await_arrival();
            during(scope);
            drop(release);
            worker.join().expect("the held solve thread")
        })
    }

    /// Asks for a hit on its own scoped thread and waits a bounded time for
    /// the answer. The thread is joined by the enclosing scope after the held
    /// worker is released, so a hit stuck behind the miss reports a timeout
    /// here rather than a hang there.
    fn bounded_hit<'scope, 'env>(
        scope: &'scope Scope<'scope, 'env>,
        cache: &'env TableCache,
        world: &'env World,
        wanted: Trait,
        patience: Duration,
    ) -> Option<Arc<Table>> {
        let (sender, receiver) = mpsc::channel();
        scope.spawn(move || {
            let _ = sender.send(solve(cache, world, wanted));
        });
        receiver.recv_timeout(patience).ok()
    }

    #[test]
    fn unrelated_cache_hits_do_not_wait_for_a_slow_miss() {
        let world = World::new();
        let cache = settled();
        let warm = solve(&cache, &world, Trait::Eq);
        let gate = Gated::new();

        let slow = while_a_solve_is_held(&cache, &world, &gate, |scope| {
            let hit = bounded_hit(scope, &cache, &world, Trait::Eq, PATIENCE)
                .expect("a hit must not wait behind a solve in flight");
            assert!(Arc::ptr_eq(&warm, &hit));
        })
        .expect("the held solve");
        assert!(matches!(slow, Solved::Shared(_)));
    }

    enum Outcome {
        Finished,
        Panicked,
        Hung,
    }

    /// Runs a harness scenario on its own thread and says whether it finished,
    /// panicked, or was still running when the patience ran out. A hung
    /// scenario is abandoned: the process ends with the test run, so the report
    /// is the result and a stuck test process is what this measures against.
    fn outcome_of(patience: Duration, scenario: impl FnOnce() + Send + 'static) -> Outcome {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let finished = std::thread::spawn(scenario).join().is_ok();
            let _ = sender.send(finished);
        });
        match receiver.recv_timeout(patience) {
            Ok(true) => Outcome::Finished,
            Ok(false) => Outcome::Panicked,
            Err(_) => Outcome::Hung,
        }
    }

    const SHORT: Duration = Duration::from_millis(250);

    #[test]
    fn a_worker_that_never_reaches_the_gate_is_reported_not_awaited() {
        let outcome = outcome_of(Duration::from_secs(20), || {
            let world = World::new();
            let cache = settled();
            let gate = Gated::with_patience(SHORT);
            gate.gated.store(true, Ordering::SeqCst);
            let _ = while_a_solve_is_held(&cache, &world, &gate, |_| {
                panic!("the controller must not get past the arrival wait")
            });
        });
        assert!(matches!(outcome, Outcome::Panicked));
    }

    #[test]
    fn a_hit_that_never_answers_is_reported_and_the_held_worker_is_released() {
        let outcome = outcome_of(Duration::from_secs(20), || {
            let world = World::new();
            let cache = settled();
            let gate = Gated::with_patience(SHORT);
            let (_sender, receiver) = mpsc::channel::<Arc<Table>>();
            let _ = while_a_solve_is_held(&cache, &world, &gate, |_| {
                receiver
                    .recv_timeout(SHORT)
                    .expect("a hit that never answers is a reported failure");
            });
        });
        assert!(matches!(outcome, Outcome::Panicked));
    }

    #[test]
    fn an_assertion_failing_after_arrival_releases_the_held_worker() {
        let outcome = outcome_of(Duration::from_secs(20), || {
            let world = World::new();
            let cache = settled();
            let gate = Gated::with_patience(SHORT);
            let _ = while_a_solve_is_held(&cache, &world, &gate, |_| {
                assert!(
                    cache.entries() > 1_000,
                    "an assertion the harness fails on purpose"
                );
            });
        });
        assert!(matches!(outcome, Outcome::Panicked));
    }

    #[test]
    fn a_held_worker_that_panics_is_reported_by_the_join() {
        let outcome = outcome_of(Duration::from_secs(20), || {
            let world = World::new();
            let cache = settled();
            let gate = Gated::with_patience(SHORT);
            gate.fault.store(true, Ordering::SeqCst);
            let _ = while_a_solve_is_held(&cache, &world, &gate, |_| {});
        });
        assert!(matches!(outcome, Outcome::Panicked));
    }

    #[test]
    fn the_harness_finishes_when_nothing_fails() {
        let outcome = outcome_of(Duration::from_secs(20), || {
            let world = World::new();
            let cache = settled();
            let gate = Gated::with_patience(SHORT);
            while_a_solve_is_held(&cache, &world, &gate, |_| {}).expect("the held solve");
        });
        assert!(matches!(outcome, Outcome::Finished));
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
        assert!(published(&cache, &(Trait::Show, None)).is_none());

        let table = solve(&cache, &world, Trait::Show);
        assert_eq!(table.wanted, Trait::Show);
        assert!(Arc::ptr_eq(
            &table,
            &published(&cache, &(Trait::Show, None)).expect("published")
        ));
    }

    #[test]
    fn racing_publish_leaves_a_valid_canonical_entry() {
        let world = World::new();
        let cache = settled();
        let gate = Gated::new();
        let early = Mutex::new(None);

        let late = while_a_solve_is_held(&cache, &world, &gate, |_| {
            *early.lock().unwrap() = Some(solve(&cache, &world, Trait::Show));
        })
        .expect("the held solve");
        let early = early
            .into_inner()
            .unwrap()
            .expect("the early solve published");
        let Solved::Shared(late) = late else {
            panic!("a settled cache publishes every table");
        };

        assert!(Arc::ptr_eq(&late, &early));
        assert_eq!(late.wanted, Trait::Show);
        assert_eq!(cache.entries(), 1);
    }
}
