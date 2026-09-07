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
    use std::sync::{Barrier, Condvar, PoisonError, mpsc};
    use std::thread::Scope;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::check::types::ModuleId;
    use crate::check::types::materialize::Controlled;
    use crate::compiler_control::materialize::Budget;
    use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};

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
