#![allow(
    clippy::missing_const_for_thread_local,
    reason = "Engine::default is not const"
)]

use std::alloc::{Layout, handle_alloc_error};
#[cfg(not(test))]
use std::alloc::{alloc, dealloc};
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, MutexGuard};

use serde::Serialize;

use super::value::Value;
#[cfg(test)]
use fault_tests::{planned_alloc as alloc, planned_dealloc as dealloc};

const MT_BIT: usize = 1 << (usize::BITS - 1);
const COUNT_MASK: usize = !MT_BIT;
const IMMORTAL: usize = usize::MAX;

#[repr(C)]
struct Header {
    word: Cell<usize>,
    tag: TypeId,
}

#[repr(C)]
struct Node<T> {
    header: Header,
    drain: fn(&mut T, &mut Vec<Value>),
    reset: fn(&mut T, T),
    value: ManuallyDrop<T>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
pub struct RuntimeCounters {
    pub allocations: u64,
    pub system_allocations: u64,
    pub reuses: u64,
    pub retains: u64,
    pub releases: u64,
    pub logical_frees: u64,
    pub system_frees: u64,
    pub cow_clones: u64,
    /// `Bytes` slices made in O(1) as a window over storage they share.
    pub byte_slices: u64,
    /// The bytes outside each new slice's window that its shared storage
    /// held when the slice was made: what a retained small slice keeps alive.
    pub byte_slice_retained: u64,
    /// Bytes copied when a write to shared `Bytes` storage separated it.
    pub bytes_copied: u64,
    /// Values that crossed to another task with nothing else sharing them.
    pub crossing_moves: u64,
    /// Values that crossed still shared with their sender; copy-on-write
    /// separates the two at the first write.
    pub crossing_copies: u64,
    /// Atomic promotions at a crossing. Only shared-state construction
    /// promotes and none has shipped, so this stays zero.
    pub crossing_promotes: u64,
    pub immortal_allocations: u64,
    pub immortal_hits: u64,
    pub live: u64,
    pub peak_live: u64,
    pub pooled: u64,
    pub peak_pooled: u64,
    pub deferred: u64,
    pub peak_deferred: u64,
    pub deferred_enqueued: u64,
    pub deferred_drained: u64,
    pub deferred_turns: u64,
    pub max_deferred_batch: u64,
    /// Values retired with no heap task to defer them to: the one drain the
    /// per-turn bound does not cover, so the only proof it is not taken on a
    /// path is this count staying zero there.
    pub unbudgeted_drained: u64,
}

#[derive(Clone, Copy)]
struct FreeBlock {
    ptr: NonNull<u8>,
    layout: Layout,
    drop_value: unsafe fn(NonNull<u8>),
    initialized: bool,
}

struct UnpublishedNode<T: 'static> {
    ptr: NonNull<Node<T>>,
    initialized: bool,
    /// Acquired as a live counted node, so abandoning it gives the count back.
    counted: bool,
}

impl<T: 'static> UnpublishedNode<T> {
    fn take_value(&mut self) -> Option<T> {
        if !self.initialized {
            return None;
        }
        self.initialized = false;
        // SAFETY: `initialized` means the exclusively owned block contains a live
        // `Node<T>`, and clearing it before the take prevents a second drop.
        Some(unsafe { ManuallyDrop::take(&mut (*self.ptr.as_ptr()).value) })
    }

    fn fill(&mut self, node: Node<T>) {
        // SAFETY: the guard exclusively owns an allocation for `Node<T>`, and any
        // previous value was taken before this complete node is written.
        unsafe { self.ptr.as_ptr().write(node) };
        self.initialized = true;
    }

    fn publish(mut self, node: Node<T>) -> NonNull<Node<T>> {
        self.fill(node);
        self.release()
    }

    fn release(self) -> NonNull<Node<T>> {
        let ptr = self.ptr;
        std::mem::forget(self);
        ptr
    }
}

impl<T: 'static> Drop for UnpublishedNode<T> {
    fn drop(&mut self) {
        abandon_unpublished(self.ptr, self.initialized, self.counted);
    }
}

struct FramePool {
    limit: usize,
    count: usize,
    blocks: Vec<(TypeId, Vec<FreeBlock>)>,
}

impl FramePool {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            count: 0,
            blocks: Vec::new(),
        }
    }

    fn put(&mut self, tag: TypeId, block: FreeBlock) -> Result<(), FreeBlock> {
        if self.count == self.limit {
            return Err(block);
        }
        match self
            .blocks
            .iter_mut()
            .find(|(candidate, _)| *candidate == tag)
        {
            Some((_, blocks)) => blocks.push(block),
            None => self.blocks.push((tag, vec![block])),
        }
        self.count += 1;
        Ok(())
    }

    fn take(&mut self, tag: TypeId, layout: Layout) -> Option<FreeBlock> {
        let (_, blocks) = self
            .blocks
            .iter_mut()
            .find(|(candidate, _)| *candidate == tag)?;
        let block = blocks.pop()?;
        // Checked in release too: every reuse below writes through it.
        assert_eq!(block.layout, layout);
        self.count -= 1;
        Some(block)
    }
}

impl Drop for FramePool {
    fn drop(&mut self) {
        for block in self
            .blocks
            .iter_mut()
            .flat_map(|(_, blocks)| blocks.drain(..))
        {
            // SAFETY: the pool exclusively owns each block with its recorded layout;
            // `initialized` states whether its typed value still needs dropping.
            unsafe {
                if block.initialized {
                    (block.drop_value)(block.ptr);
                }
                dealloc(block.ptr.as_ptr(), block.layout);
            }
        }
    }
}

#[derive(Default)]
struct DeferredQueue {
    chunks: Vec<Vec<Value>>,
    len: usize,
}

#[derive(Default)]
struct Engine {
    active_frame: Option<(u64, FramePool)>,
    next_frame: u64,
    frames: HashMap<u64, FramePool>,
    active_task: Option<u64>,
    next_task: u64,
    tasks: HashMap<u64, DeferredQueue>,
    /// Drops left by a retired green thread. They keep the scheduler's per-turn
    /// budget ([ADR-0018]); teardown retires them through synthetic turns under
    /// the same bound ([ADR-0140]).
    orphaned: DeferredQueue,
    /// Values a channel or task identity still owned when its last reference
    /// went. A running machine closes their linear parts before it executes
    /// further ([ADR-0132]); with no machine running they are ordinary drops.
    retired: Vec<Value>,
    machines: u32,
    live: u64,
    counters: RuntimeCounters,
    /// Elements each copy-on-write separation copied since a watch last took them.
    separations: Vec<u64>,
    separations_refused: bool,
    span: u64,
    next_span: u64,
}

impl Engine {
    fn active_frame_id(&self) -> Option<u64> {
        self.active_frame.as_ref().map(|(id, _)| *id)
    }

    fn suspend_frame(&mut self) {
        if let Some((id, pool)) = self.active_frame.take() {
            assert!(self.frames.insert(id, pool).is_none());
        }
    }

    fn activate_frame(&mut self, id: u64) {
        if self.active_frame_id() == Some(id) {
            return;
        }
        self.suspend_frame();
        let pool = self.frames.remove(&id).expect("heap frame is registered");
        self.active_frame = Some((id, pool));
    }

    fn has_frame(&self, id: u64) -> bool {
        self.active_frame_id() == Some(id) || self.frames.contains_key(&id)
    }

    fn remove_frame(&mut self, id: u64) -> FramePool {
        if self.active_frame_id() == Some(id) {
            self.active_frame.take().expect("active heap frame").1
        } else {
            self.frames.remove(&id).expect("heap frame is registered")
        }
    }
}

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
    static INSTRUMENTS: Cell<u8> = const { Cell::new(0) };
    static RETIRED: Cell<bool> = const { Cell::new(false) };
}

/// Hands what a retiring identity still owns to the running machine, or to
/// `work` to be freed when no machine runs.
pub(crate) fn retire_owned(values: impl Iterator<Item = Value>, work: &mut Vec<Value>) {
    let mut values = values.peekable();
    if values.peek().is_none() {
        return;
    }
    let collected = engine(|engine| {
        if engine.machines == 0 {
            return false;
        }
        engine.retired.extend(&mut values);
        true
    })
    .unwrap_or(false);
    if collected {
        RETIRED.set(true);
    } else {
        work.extend(values);
    }
}

/// Whether the active heap task or the orphaned queue still holds drops.
pub(crate) fn deferred_pending() -> bool {
    engine(|engine| {
        !engine.orphaned.chunks.is_empty()
            || engine
                .active_task
                .and_then(|task| engine.tasks.get(&task))
                .is_some_and(|queue| !queue.chunks.is_empty())
    })
    .unwrap_or(false)
}

pub(crate) fn retirements_pending() -> bool {
    RETIRED.get()
}

pub(crate) fn take_retired() -> Vec<Value> {
    RETIRED.set(false);
    engine(|engine| std::mem::take(&mut engine.retired)).unwrap_or_default()
}

/// Marks a machine as running for as long as it lives, so identities that
/// retire meanwhile hand it what they own.
pub(crate) struct RunningMachine(PhantomData<Rc<()>>);

impl RunningMachine {
    pub(crate) fn new() -> Self {
        let _ = engine(|engine| engine.machines += 1);
        Self(PhantomData)
    }
}

impl Drop for RunningMachine {
    fn drop(&mut self) {
        let left = engine(|engine| {
            engine.machines -= 1;
            if engine.machines == 0 {
                std::mem::take(&mut engine.retired)
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default();
        if !left.is_empty() {
            RETIRED.set(false);
        }
        drop(left);
    }
}

const COUNTING: u8 = 1;
const WATCHING: u8 = 2;

fn instruments() -> u8 {
    INSTRUMENTS.try_with(Cell::get).unwrap_or(0)
}

fn set_instrument(instrument: u8, on: bool) {
    let _ = INSTRUMENTS.try_with(|instruments| {
        instruments.set(if on {
            instruments.get() | instrument
        } else {
            instruments.get() & !instrument
        })
    });
}

pub(crate) fn tracking() -> bool {
    instruments() & COUNTING != 0
}

/// Where an observed machine takes the separations its spans recorded.
pub(crate) struct SeparationWatch {
    taken: Vec<u64>,
    _confined: PhantomData<Rc<()>>,
}

impl SeparationWatch {
    pub(crate) fn new() -> Self {
        Self {
            taken: Vec::new(),
            _confined: PhantomData,
        }
    }

    /// The elements of each separation since the last take, and whether one
    /// could not be recorded.
    pub(crate) fn take(&mut self) -> (&[u64], bool) {
        self.taken.clear();
        let refused = engine(|engine| {
            std::mem::swap(&mut engine.separations, &mut self.taken);
            std::mem::take(&mut engine.separations_refused)
        })
        .unwrap_or(false);
        (&self.taken, refused)
    }
}

/// Records separations while an observed machine executes, keeping any an
/// enclosing span recorded apart until it ends.
pub(crate) struct SeparationSpan {
    armed: bool,
    span: u64,
    outer: Option<(Vec<u64>, bool)>,
    _confined: PhantomData<Rc<()>>,
}

impl SeparationSpan {
    pub(crate) fn begin() -> Self {
        let armed = instruments() & WATCHING != 0;
        let (span, outer) = engine(|engine| {
            engine.next_span += 1;
            let span = std::mem::replace(&mut engine.span, engine.next_span);
            let outer = (!engine.separations.is_empty() || engine.separations_refused).then(|| {
                (
                    std::mem::take(&mut engine.separations),
                    std::mem::take(&mut engine.separations_refused),
                )
            });
            (span, outer)
        })
        .unwrap_or((0, None));
        set_instrument(WATCHING, true);
        Self {
            armed,
            span,
            outer,
            _confined: PhantomData,
        }
    }
}

impl Drop for SeparationSpan {
    fn drop(&mut self) {
        let outer = self.outer.take();
        let _ = engine(|engine| {
            engine.span = self.span;
            if let Some((mut separations, refused)) = outer {
                if separations.try_reserve(engine.separations.len()).is_ok() {
                    separations.append(&mut engine.separations);
                } else {
                    engine.separations_refused = true;
                }
                engine.separations = separations;
                engine.separations_refused |= refused;
            }
        });
        set_instrument(WATCHING, self.armed);
    }
}

/// Stops recording for as long as a machine that is not observed lives
/// inside an observed span, and resumes it if that span is still open.
pub(crate) struct SeparationPause {
    paused: Option<u64>,
    _confined: PhantomData<Rc<()>>,
}

impl SeparationPause {
    pub(crate) fn new() -> Self {
        let paused = (instruments() & WATCHING != 0)
            .then(|| engine(|engine| engine.span))
            .flatten();
        if paused.is_some() {
            set_instrument(WATCHING, false);
        }
        Self {
            paused,
            _confined: PhantomData,
        }
    }
}

impl Drop for SeparationPause {
    fn drop(&mut self) {
        if let Some(span) = self.paused
            && engine(|engine| engine.span) == Some(span)
        {
            set_instrument(WATCHING, true);
        }
    }
}

pub(crate) trait Elements {
    fn elements(&self) -> usize;
}

impl<T> Elements for Vec<T> {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl<T> Elements for std::collections::VecDeque<T> {
    fn elements(&self) -> usize {
        self.len()
    }
}

fn engine<R>(f: impl FnOnce(&mut Engine) -> R) -> Option<R> {
    ENGINE
        .try_with(|engine| {
            engine
                .try_borrow_mut()
                .ok()
                .map(|mut engine| f(&mut engine))
        })
        .ok()
        .flatten()
}

pub(crate) struct FrameContext {
    id: Option<u64>,
    _confined: PhantomData<Rc<()>>,
}

pub(crate) struct TaskContext {
    id: Option<u64>,
    _confined: PhantomData<Rc<()>>,
}

impl TaskContext {
    pub(crate) fn new(active: bool) -> Self {
        let id = engine(|engine| {
            let id = engine.next_task;
            engine.next_task = engine.next_task.wrapping_add(1);
            assert!(
                engine.tasks.insert(id, DeferredQueue::default()).is_none(),
                "live heap task ids are unique"
            );
            if active {
                engine.active_task = Some(id);
            }
            id
        })
        .expect("heap engine is available while a VM runs");
        Self {
            id: Some(id),
            _confined: PhantomData,
        }
    }

    pub(crate) fn activate(&self) {
        let id = self.id.expect("a live heap task can be activated");
        engine(|engine| {
            assert!(engine.tasks.contains_key(&id), "heap task is registered");
            engine.active_task = Some(id);
        })
        .expect("heap engine is available while a VM runs");
    }

    pub(crate) fn finish(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let (restore_task, restore_frame) = engine(|engine| {
            let restore_task = (engine.active_task != Some(id))
                .then_some(engine.active_task)
                .flatten();
            let restore_frame = restore_task.and(engine.active_frame_id());
            engine.active_task = None;
            engine.suspend_frame();
            let queue = engine.tasks.remove(&id).expect("heap task is registered");
            engine.orphaned.len += queue.len;
            engine.orphaned.chunks.extend(queue.chunks);
            (restore_task, restore_frame)
        })
        .expect("heap engine is available while a VM runs");
        let _ = engine(|engine| {
            engine.active_task = restore_task.filter(|task| engine.tasks.contains_key(task));
            if let Some(frame) = restore_frame.filter(|frame| engine.has_frame(*frame)) {
                engine.activate_frame(frame);
            }
        });
    }
}

impl Drop for TaskContext {
    fn drop(&mut self) {
        self.finish();
    }
}

impl FrameContext {
    pub(crate) fn new(limit: usize) -> Self {
        let id = engine(|engine| {
            engine.suspend_frame();
            let id = engine.next_frame;
            engine.next_frame = engine.next_frame.wrapping_add(1);
            engine.active_frame = Some((id, FramePool::new(limit)));
            id
        })
        .expect("heap engine is available while a VM runs");
        Self {
            id: Some(id),
            _confined: PhantomData,
        }
    }

    pub(crate) fn activate(&self) {
        let id = self.id.expect("a live heap frame can be activated");
        engine(|engine| {
            assert!(engine.has_frame(id), "heap frame is registered");
            engine.activate_frame(id);
        })
        .expect("heap engine is available while a VM runs");
    }

    pub(crate) fn finish(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let measured = tracking();
        let pool = engine(|engine| {
            let pool = engine.remove_frame(id);
            if measured {
                engine.counters.pooled -= pool.count as u64;
                engine.counters.system_frees += pool.count as u64;
            }
            pool
        })
        .expect("heap engine is available while a VM runs");
        drop(pool);
    }
}

impl Drop for FrameContext {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(crate) fn deactivate_frame() {
    let _ = engine(Engine::suspend_frame);
}

pub(crate) fn deactivate_task() {
    let _ = engine(|engine| engine.active_task = None);
}

pub(crate) fn defer_values(values: Vec<Value>) -> Result<(), Vec<Value>> {
    if values.is_empty() {
        return Ok(());
    }
    let mut values = Some(values);
    let measured = tracking();
    let deferred = engine(|engine| {
        let Some(queue) = engine
            .active_task
            .and_then(|task| engine.tasks.get_mut(&task))
        else {
            return false;
        };
        let values = values.take().expect("deferred values move once");
        let len = values.len();
        queue.chunks.push(values);
        queue.len += len;
        if measured {
            engine.counters.deferred += len as u64;
            engine.counters.deferred_enqueued += len as u64;
            engine.counters.peak_deferred =
                engine.counters.peak_deferred.max(engine.counters.deferred);
        }
        true
    })
    .unwrap_or(false);
    if deferred {
        Ok(())
    } else {
        Err(values.expect("undeferred values stay owned"))
    }
}

/// A chunk to retire this turn, and whether it outlived its thread. Orphans go
/// first: nothing else will ask for them.
pub(crate) fn take_deferred_chunk() -> Option<(Vec<Value>, bool)> {
    let measured = tracking();
    engine(|engine| {
        let (queue, orphaned) = match engine.orphaned.chunks.is_empty() {
            false => (&mut engine.orphaned, true),
            true => (
                engine
                    .active_task
                    .and_then(|task| engine.tasks.get_mut(&task))?,
                false,
            ),
        };
        let chunk = queue.chunks.pop()?;
        queue.len -= chunk.len();
        if measured {
            engine.counters.deferred -= chunk.len() as u64;
        }
        Some((chunk, orphaned))
    })
    .flatten()
}

pub(crate) fn return_deferred_chunk(values: Vec<Value>, orphaned: bool) {
    if values.is_empty() {
        return;
    }
    let measured = tracking();
    let returned = engine(|engine| {
        let Some(queue) = (match orphaned {
            true => Some(&mut engine.orphaned),
            false => engine
                .active_task
                .and_then(|task| engine.tasks.get_mut(&task)),
        }) else {
            return false;
        };
        queue.len += values.len();
        if measured {
            engine.counters.deferred += values.len() as u64;
        }
        queue.chunks.push(values);
        true
    })
    .unwrap_or(false);
    assert!(returned, "deferred work belongs to an active heap task");
}

/// Whether a synthetic teardown turn has orphaned work to retire (ADR-0140).
///
/// The queue is shared by every VM on this thread, so a machine that leaves
/// while another still has tasks is not the last turn and retires nothing.
pub(crate) fn orphaned_deferred_remains() -> bool {
    engine(|engine| {
        engine.tasks.is_empty()
            && engine.active_task.is_none()
            && !engine.orphaned.chunks.is_empty()
    })
    .unwrap_or(false)
}

pub(crate) fn record_deferred_drained(values: usize) {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| {
        engine.counters.deferred_drained += values as u64;
        engine.counters.deferred_turns += 1;
        engine.counters.max_deferred_batch = engine.counters.max_deferred_batch.max(values as u64);
    });
}

pub(crate) fn record_unbudgeted_drained(values: usize) {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.unbudgeted_drained += values as u64);
}

pub(crate) fn counters() -> RuntimeCounters {
    engine(|engine| engine.counters).unwrap_or_default()
}

pub(crate) fn reset_counters() {
    let _ = engine(|engine| {
        let live = engine.live;
        let pooled = engine
            .frames
            .values()
            .map(|frame| frame.count as u64)
            .sum::<u64>()
            + engine
                .active_frame
                .as_ref()
                .map_or(0, |(_, frame)| frame.count as u64);
        // Skipping orphans here underflows on the next drain.
        let deferred = engine.orphaned.len as u64
            + engine
                .tasks
                .values()
                .map(|task| task.len as u64)
                .sum::<u64>();
        engine.counters = RuntimeCounters {
            live,
            peak_live: live,
            pooled,
            peak_pooled: pooled,
            deferred,
            peak_deferred: deferred,
            ..RuntimeCounters::default()
        };
    });
    set_instrument(COUNTING, true);
}

pub(crate) fn stop_counters() {
    set_instrument(COUNTING, false);
}

fn acquire(tag: TypeId, layout: Layout) -> Option<FreeBlock> {
    let measured = tracking();
    engine(|engine| {
        let reused = engine
            .active_frame
            .as_mut()
            .and_then(|(_, frame)| frame.take(tag, layout));
        engine.live += 1;
        if measured {
            let counters = &mut engine.counters;
            counters.allocations += 1;
            counters.live += 1;
            counters.peak_live = counters.peak_live.max(counters.live);
            if reused.is_some() {
                counters.reuses += 1;
                counters.pooled -= 1;
            } else {
                counters.system_allocations += 1;
            }
        }
        reused
    })
    .flatten()
}

/// The one path from a node to the platform allocator, and FD-07's boundary: a
/// failed allocation ends at `handle_alloc_error` before anything reads the node.
fn allocate_node<T: 'static>() -> NonNull<Node<T>> {
    let layout = Layout::new::<Node<T>>();
    // SAFETY: `layout` is the nonzero layout of `Node<T>`; null is handled
    // before the returned allocation is accessed.
    let raw = unsafe { alloc(layout) };
    NonNull::new(raw)
        .unwrap_or_else(|| handle_alloc_error(layout))
        .cast()
}

/// A published literal node. Immortal nodes cross threads under one invariant:
/// after publication no code writes an immortal node's header or payload.
#[derive(Clone, Copy)]
struct Rooted(NonNull<Node<String>>);

// SAFETY: after publication no code writes an immortal node's header or payload,
// and the root never frees one, so the pointer stays valid on every thread.
unsafe impl Send for Rooted {}
// SAFETY: after publication no code writes an immortal node's header or payload,
// so threads sharing the pointer only read an unwritten header and `String`.
unsafe impl Sync for Rooted {}

/// Every literal node the process has published, owned until it exits ([ADR-0146]).
static LITERALS: LazyLock<Mutex<HashMap<&'static str, Rooted>>> = LazyLock::new(Default::default);

fn literal_root() -> MutexGuard<'static, HashMap<&'static str, Rooted>> {
    LITERALS
        .lock()
        .expect("the literal root's critical sections cannot panic")
}

/// A complete immortal node that no root holds yet, built outside the lock.
fn literal_candidate(text: &str) -> UnpublishedNode<String> {
    let mut candidate = UnpublishedNode {
        ptr: allocate_node::<String>(),
        initialized: false,
        counted: false,
    };
    candidate.fill(Node {
        header: Header {
            word: Cell::new(IMMORTAL),
            tag: TypeId::of::<String>(),
        },
        drain: super::value::drain_payload::<String>,
        reset: super::value::reset_payload::<String>,
        value: ManuallyDrop::new(text.to_owned()),
    });
    candidate
}

enum Publication {
    Published(Rooted),
    Lost(Rooted),
}

/// Roots `candidate` under `text` unless a load rooted that text first, in which
/// case the candidate is freed once the lock is released.
fn publish_literal(text: &str, candidate: UnpublishedNode<String>) -> Publication {
    let outcome = {
        let mut root = literal_root();
        match root.get(text).copied() {
            Some(rooted) => Some(Publication::Lost(rooted)),
            None if root.try_reserve(1).is_err() => None,
            None => {
                // SAFETY: the candidate holds an initialized node, and once rooted
                // its payload is never written or freed, so the key outlives the root.
                let key: &'static str =
                    unsafe { &*((*candidate.ptr.as_ptr()).value.as_str() as *const str) };
                let rooted = Rooted(candidate.ptr);
                root.insert(key, rooted);
                Some(Publication::Published(rooted))
            }
        }
    };
    match outcome {
        Some(Publication::Published(rooted)) => {
            candidate.release();
            Publication::Published(rooted)
        }
        Some(lost) => {
            drop(candidate);
            lost
        }
        None => handle_alloc_error(Layout::new::<(&'static str, Rooted)>()),
    }
}

fn abandon_unpublished<T: 'static>(ptr: NonNull<Node<T>>, initialized: bool, counted: bool) {
    if counted {
        let measured = tracking();
        let _ = engine(|engine| {
            assert!(engine.live > 0, "an unpublished node was acquired as live");
            engine.live -= 1;
            if measured {
                let counters = &mut engine.counters;
                counters.logical_frees += 1;
                counters.system_frees += 1;
                counters.live -= 1;
            }
        });
    }
    // SAFETY: the construction guard exclusively owns this `Node<T>` allocation;
    // `initialized` states whether its value was left live before construction failed.
    unsafe {
        if initialized {
            ManuallyDrop::drop(&mut (*ptr.as_ptr()).value);
        }
        dealloc(ptr.cast().as_ptr(), Layout::new::<Node<T>>());
    }
}

fn record_retain() {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.retains += 1);
}

fn record_release() {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.releases += 1);
}

pub(crate) fn record_crossing(crossing: crate::runtime::observations::Crossing) {
    if !tracking() {
        return;
    }
    use crate::runtime::observations::Crossing;
    let _ = engine(|engine| match crossing {
        Crossing::Move => engine.counters.crossing_moves += 1,
        Crossing::Copy => engine.counters.crossing_copies += 1,
        Crossing::Promote => engine.counters.crossing_promotes += 1,
    });
}

/// One copy of shared storage that gave its new owner `elements` elements of
/// its own: values, map entries, set members, or bytes.
pub(crate) fn record_cow_clone(elements: usize) {
    let instruments = instruments();
    if instruments == 0 {
        return;
    }
    let _ = engine(|engine| {
        if instruments & COUNTING != 0 {
            engine.counters.cow_clones += 1;
        }
        if instruments & WATCHING != 0 {
            if engine.separations.try_reserve(1).is_ok() {
                engine.separations.push(elements as u64);
            } else {
                engine.separations_refused = true;
            }
        }
    });
}

pub(crate) fn record_byte_slice(retained: usize) {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| {
        engine.counters.byte_slices += 1;
        engine.counters.byte_slice_retained += retained as u64;
    });
}

pub(crate) fn record_bytes_copied(count: usize) {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.bytes_copied += count as u64);
}

fn record_immortal_allocation() {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.immortal_allocations += 1);
}

pub(crate) fn record_immortal_hit() {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.immortal_hits += 1);
}

fn retire<T: 'static>(ptr: NonNull<Node<T>>) {
    let block = FreeBlock {
        ptr: ptr.cast(),
        layout: Layout::new::<Node<T>>(),
        drop_value: drop_value::<T>,
        initialized: true,
    };
    let measured = tracking();
    let pooled = engine(|engine| {
        engine.live -= 1;
        let counters = &mut engine.counters;
        if measured {
            counters.logical_frees += 1;
            counters.live -= 1;
        }
        let Some((_, frame)) = engine.active_frame.as_mut() else {
            if measured {
                counters.system_frees += 1;
            }
            return false;
        };
        if frame.put(TypeId::of::<T>(), block).is_ok() {
            if measured {
                counters.pooled += 1;
                counters.peak_pooled = counters.peak_pooled.max(counters.pooled);
            }
            true
        } else {
            if measured {
                counters.system_frees += 1;
            }
            false
        }
    })
    .unwrap_or(false);
    if !pooled {
        // SAFETY: the last handle transferred exclusive ownership of this block;
        // its recorded flag and layout describe the allocation exactly.
        unsafe {
            if block.initialized {
                (block.drop_value)(block.ptr);
            }
            dealloc(block.ptr.as_ptr(), block.layout);
        }
    }
}

fn retire_taken<T: 'static>(ptr: NonNull<Node<T>>) {
    let block = FreeBlock {
        ptr: ptr.cast(),
        layout: Layout::new::<Node<T>>(),
        drop_value: drop_value::<T>,
        initialized: false,
    };
    let measured = tracking();
    let pooled = engine(|engine| {
        engine.live -= 1;
        let counters = &mut engine.counters;
        if measured {
            counters.logical_frees += 1;
            counters.live -= 1;
        }
        let Some((_, frame)) = engine.active_frame.as_mut() else {
            if measured {
                counters.system_frees += 1;
            }
            return false;
        };
        if frame.put(TypeId::of::<T>(), block).is_ok() {
            if measured {
                counters.pooled += 1;
                counters.peak_pooled = counters.peak_pooled.max(counters.pooled);
            }
            true
        } else {
            if measured {
                counters.system_frees += 1;
            }
            false
        }
    })
    .unwrap_or(false);
    if !pooled {
        // SAFETY: the value was taken and the last handle owns this exact allocation.
        unsafe { dealloc(block.ptr.as_ptr(), block.layout) };
    }
}

unsafe fn drop_value<T>(ptr: NonNull<u8>) {
    let mut ptr = ptr.cast::<Node<T>>();
    // SAFETY: callers use this function only for an initialized block tagged and
    // allocated as `Node<T>`, under the pool's exclusive ownership.
    unsafe { ManuallyDrop::drop(&mut ptr.as_mut().value) };
}

pub struct Heap<T: 'static> {
    ptr: NonNull<Node<T>>,
    _confined: PhantomData<Rc<()>>,
}

impl<T: 'static> Heap<T> {
    pub(crate) fn new_built(
        drain: fn(&mut T, &mut Vec<Value>),
        reset: fn(&mut T, T),
        build: impl FnOnce(Option<T>) -> T,
    ) -> Self {
        let tag = TypeId::of::<T>();
        let layout = Layout::new::<Node<T>>();
        let reused = acquire(tag, layout);
        let ptr = match reused {
            Some(block) => block.ptr.cast::<Node<T>>(),
            None => allocate_node::<T>(),
        };
        let mut unpublished = UnpublishedNode {
            ptr,
            initialized: reused.is_some_and(|block| block.initialized),
            counted: true,
        };
        let previous = unpublished.take_value();
        let value = build(previous);
        let ptr = unpublished.publish(Node {
            header: Header {
                word: Cell::new(1),
                tag,
            },
            drain,
            reset,
            value: ManuallyDrop::new(value),
        });
        Self {
            ptr,
            _confined: PhantomData,
        }
    }

    pub(crate) fn new_with(
        value: T,
        drain: fn(&mut T, &mut Vec<Value>),
        reset: fn(&mut T, T),
    ) -> Self {
        let tag = TypeId::of::<T>();
        let layout = Layout::new::<Node<T>>();
        let reused = acquire(tag, layout);
        let ptr = match reused {
            Some(block) => block.ptr.cast::<Node<T>>(),
            None => allocate_node::<T>(),
        };
        // SAFETY: `ptr` is a pooled block or a fresh allocation for `Node<T>`.
        // An initialized pooled block holds a live `Node<T>` nothing else
        // references (its count reached zero, and the pool is per frame and
        // per thread), so it is reset in place instead of dropped and
        // rewritten; anything else is memory of the right layout that `write`
        // initializes.
        unsafe {
            if reused.is_some_and(|block| block.initialized) {
                let node = &mut *ptr.as_ptr();
                assert_eq!(node.header.tag, tag);
                node.header.word.set(1);
                node.drain = drain;
                node.reset = reset;
                reset(&mut node.value, value);
            } else {
                ptr.as_ptr().write(Node {
                    header: Header {
                        word: Cell::new(1),
                        tag,
                    },
                    drain,
                    reset,
                    value: ManuallyDrop::new(value),
                });
            }
        }
        Self {
            ptr,
            _confined: PhantomData,
        }
    }

    pub(crate) fn make_mut(&mut self) -> &mut T
    where
        T: Clone + Elements,
    {
        if !self.is_unique() {
            // SAFETY: every live `Heap<T>` points to an initialized `Node<T>`.
            let drain = unsafe { self.ptr.as_ref().drain };
            // SAFETY: every live `Heap<T>` points to an initialized `Node<T>`.
            let reset = unsafe { self.ptr.as_ref().reset };
            let replacement = Self::new_with(T::clone(self), drain, reset);
            record_cow_clone(replacement.elements());
            *self = replacement;
        }
        // SAFETY: the uniqueness check or replacement leaves this as the sole
        // handle to an initialized node confined to this thread.
        unsafe { &mut *(&mut (*self.ptr.as_ptr()).value as *mut ManuallyDrop<T> as *mut T) }
    }

    pub(crate) fn is_unique(&self) -> bool {
        self.word() == 1
    }

    fn word(&self) -> usize {
        // SAFETY: a live heap handle always points to its initialized node header;
        // an immortal one is never written after publication, so no thread races it.
        unsafe { self.ptr.as_ref().header.word.get() }
    }

    pub(crate) fn strong_count(&self) -> usize {
        let word = self.word();
        if word == IMMORTAL {
            IMMORTAL
        } else {
            word & COUNT_MASK
        }
    }

    fn release(&self) -> bool {
        let word = self.word();
        if word == IMMORTAL {
            return false;
        }
        assert_eq!(word & MT_BIT, 0, "atomic heap objects require Shared<T>");
        let count = word & COUNT_MASK;
        assert!(count > 0, "a live heap handle has a positive count");
        // SAFETY: confinement excludes concurrent access, and this live handle
        // keeps the node allocated while its count is decremented.
        unsafe { self.ptr.as_ref().header.word.set(count - 1) };
        record_release();
        count == 1
    }

    pub(crate) fn try_unwrap(self) -> Result<T, Self> {
        if !self.is_unique() {
            return Err(self);
        }
        let this = ManuallyDrop::new(self);
        let ptr = this.ptr;
        // SAFETY: uniqueness and `ManuallyDrop` give exclusive ownership of the
        // initialized node while its final count is cleared.
        unsafe { ptr.as_ref().header.word.set(0) };
        record_release();
        // SAFETY: the same exclusive ownership permits taking the value exactly once.
        let value = unsafe { ManuallyDrop::take(&mut (*ptr.as_ptr()).value) };
        retire_taken(ptr);
        Ok(value)
    }

    pub(crate) fn drain_into(self, work: &mut Vec<Value>) {
        let this = ManuallyDrop::new(self);
        if !this.release() {
            return;
        }
        // SAFETY: the final release leaves exclusive ownership of an initialized node.
        let drain = unsafe { this.ptr.as_ref().drain };
        // SAFETY: final ownership and thread confinement permit mutable payload access.
        let value =
            unsafe { &mut *(&mut (*this.ptr.as_ptr()).value as *mut ManuallyDrop<T> as *mut T) };
        drain(value, work);
        retire(this.ptr);
    }

    #[cfg(test)]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        self.ptr == other.ptr
    }
}

impl Heap<String> {
    /// The process root's node for `text`, which the first load of that text in
    /// the process publishes ([ADR-0146]).
    pub(crate) fn literal(text: &str) -> Self {
        #[cfg(test)]
        fault_tests::record_root_load();
        let found = literal_root().get(text).copied();
        let rooted = match found {
            Some(rooted) => {
                record_immortal_hit();
                rooted
            }
            None => match publish_literal(text, literal_candidate(text)) {
                Publication::Published(rooted) => {
                    record_immortal_allocation();
                    rooted
                }
                Publication::Lost(rooted) => {
                    record_immortal_hit();
                    rooted
                }
            },
        };
        Self {
            ptr: rooted.0,
            _confined: PhantomData,
        }
    }
}

impl<T: 'static> Clone for Heap<T> {
    fn clone(&self) -> Self {
        let word = self.word();
        if word != IMMORTAL {
            assert_eq!(word & MT_BIT, 0, "atomic heap objects require Shared<T>");
            let count = word & COUNT_MASK;
            assert!(count > 0 && count < COUNT_MASK, "heap count is in range");
            // SAFETY: confinement excludes concurrent count access, and `self`
            // keeps the initialized node alive through the increment.
            unsafe { self.ptr.as_ref().header.word.set(count + 1) };
            record_retain();
        }
        Self {
            ptr: self.ptr,
            _confined: PhantomData,
        }
    }
}

impl<T: fmt::Debug + 'static> fmt::Debug for Heap<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(f)
    }
}

impl<T: 'static> Deref for Heap<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        assert!(
            self.strong_count() > 0,
            "a heap handle points at a live value"
        );
        // SAFETY: a positive count keeps the initialized value alive for this borrow;
        // an immortal payload is never written after publication or freed.
        unsafe { &*(&(*self.ptr.as_ptr()).value as *const ManuallyDrop<T> as *const T) }
    }
}

impl AsRef<str> for Heap<String> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<T: fmt::Display + 'static> fmt::Display for Heap<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(f)
    }
}

impl<T: PartialEq + 'static> PartialEq for Heap<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq + 'static> Eq for Heap<T> {}

impl<T: PartialOrd + 'static> PartialOrd for Heap<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        (**self).partial_cmp(&**other)
    }
}

impl<T: Ord + 'static> Ord for Heap<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (**self).cmp(&**other)
    }
}

impl<T: Hash + 'static> Hash for Heap<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: 'static> Drop for Heap<T> {
    fn drop(&mut self) {
        if !self.release() {
            return;
        }
        // SAFETY: the final release leaves exclusive ownership of an initialized node.
        let drain = unsafe { self.ptr.as_ref().drain };
        // SAFETY: final ownership and thread confinement permit mutable payload access.
        let value =
            unsafe { &mut *(&mut (*self.ptr.as_ptr()).value as *mut ManuallyDrop<T> as *mut T) };
        let mut work = Vec::new();
        drain(value, &mut work);
        retire(self.ptr);
        super::value::drain_values(work);
    }
}

#[cfg(test)]
mod cow_tests;

#[cfg(test)]
mod fault_tests;

#[cfg(test)]
mod literal_tests;

#[cfg(test)]
mod tests {
    use super::*;

    struct DropProbe(Rc<Cell<u64>>);

    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    fn no_children<T>(_value: &mut T, _work: &mut Vec<Value>) {}

    fn replace<T>(slot: &mut T, value: T) {
        *slot = value;
    }

    fn test_heap<T: 'static>(value: T) -> Heap<T> {
        Heap::new_with(value, no_children::<T>, replace::<T>)
    }

    #[test]
    fn panicking_fresh_builder_drops_input_and_retires_allocation() {
        reset_counters();
        let drops = Rc::new(Cell::new(0));
        let value = DropProbe(Rc::clone(&drops));

        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Heap::<DropProbe>::new_built(
                no_children::<DropProbe>,
                replace::<DropProbe>,
                move |previous| {
                    assert!(previous.is_none());
                    let _value = value;
                    panic!("fresh construction failed");
                },
            );
        }));

        assert!(failure.is_err());
        assert_eq!(drops.get(), 1);
        assert_eq!(
            counters(),
            RuntimeCounters {
                allocations: 1,
                system_allocations: 1,
                logical_frees: 1,
                system_frees: 1,
                peak_live: 1,
                ..RuntimeCounters::default()
            }
        );
    }

    #[test]
    fn panicking_reuse_builder_drops_previous_and_retires_block() {
        reset_counters();
        let drops = Rc::new(Cell::new(0));
        let mut frame = FrameContext::new(1);
        drop(test_heap(DropProbe(Rc::clone(&drops))));
        assert_eq!(drops.get(), 0, "the pool still owns the previous value");

        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Heap::<DropProbe>::new_built(
                no_children::<DropProbe>,
                replace::<DropProbe>,
                |previous| {
                    let _previous = previous.expect("the pooled value is reused");
                    panic!("reuse construction failed");
                },
            );
        }));
        frame.finish();

        assert!(failure.is_err());
        assert_eq!(drops.get(), 1);
        assert_eq!(
            counters(),
            RuntimeCounters {
                allocations: 2,
                system_allocations: 1,
                reuses: 1,
                releases: 1,
                logical_frees: 2,
                system_frees: 1,
                peak_live: 1,
                peak_pooled: 1,
                ..RuntimeCounters::default()
            }
        );
    }

    #[test]
    fn counts_and_frame_limited_reuse_are_exact() {
        reset_counters();
        let mut frame = FrameContext::new(1);
        let first = test_heap(String::from("first"));
        let address = first.ptr;
        let shared = first.clone();
        assert_eq!(first.strong_count(), 2);
        drop(shared);
        drop(first);

        let second = test_heap(String::from("second"));
        assert_eq!(second.ptr, address);
        drop(second);
        frame.finish();

        assert_eq!(
            counters(),
            RuntimeCounters {
                allocations: 2,
                system_allocations: 1,
                reuses: 1,
                retains: 1,
                releases: 3,
                logical_frees: 2,
                system_frees: 1,
                cow_clones: 0,
                byte_slices: 0,
                byte_slice_retained: 0,
                bytes_copied: 0,
                crossing_moves: 0,
                crossing_copies: 0,
                crossing_promotes: 0,
                immortal_allocations: 0,
                immortal_hits: 0,
                live: 0,
                peak_live: 1,
                pooled: 0,
                peak_pooled: 1,
                deferred: 0,
                peak_deferred: 0,
                deferred_enqueued: 0,
                deferred_drained: 0,
                deferred_turns: 0,
                max_deferred_batch: 0,
                unbudgeted_drained: 0,
            }
        );
    }

    #[test]
    fn active_frames_do_not_share_reuse_cells() {
        reset_counters();
        let mut first = FrameContext::new(1);
        drop(test_heap(1_u64));

        let mut second = FrameContext::new(1);
        let other = test_heap(2_u64);
        assert_eq!(counters().system_allocations, 2);
        drop(other);
        second.finish();

        first.activate();
        let reused = test_heap(3_u64);
        assert_eq!(counters().reuses, 1);
        drop(reused);
        first.finish();
        assert_eq!(counters().pooled, 0);
        assert_eq!(counters().system_allocations, counters().system_frees);
    }

    #[test]
    fn reused_value_vectors_keep_their_payload_storage() {
        let mut frame = FrameContext::new(1);
        let first = Heap::new(vec![Value::Int(1); 8]);
        let node = first.ptr;
        let storage = first.as_ptr();
        drop(first);

        let second = Heap::new(vec![Value::Int(2); 2]);
        assert_eq!(second.ptr, node);
        assert_eq!(second.as_ptr(), storage);
        drop(second);
        frame.finish();
    }

    #[test]
    fn deferred_work_is_budgeted_and_task_local() {
        let mut first = TaskContext::new(true);
        reset_counters();
        let children = (0..2048)
            .map(|_| Value::Tuple(Heap::new(Vec::new())))
            .collect();
        drop(Heap::new_with(
            children,
            super::super::value::drain_payload::<Vec<Value>>,
            super::super::value::reset_payload::<Vec<Value>>,
        ));
        assert_eq!(counters().deferred, 1024);

        let mut second = TaskContext::new(true);
        super::super::value::drain_deferred(256);
        assert_eq!(counters().deferred, 1024);
        second.finish();

        first.activate();
        super::super::value::drain_deferred(256);
        assert_eq!(counters().deferred, 768);
        assert_eq!(counters().deferred_drained, 256);
        assert_eq!(counters().deferred_turns, 1);
        assert_eq!(counters().max_deferred_batch, 256);

        // Retirement hands the rest to the scheduler ([ADR-0018]).
        first.finish();
        assert_eq!(counters().deferred, 768);
        assert_eq!(counters().deferred_drained, 256);
        for expected in [512, 256, 0] {
            super::super::value::drain_deferred(256);
            assert_eq!(counters().deferred, expected);
        }
        assert_eq!(counters().deferred_drained, 1024);
        assert_eq!(counters().max_deferred_batch, 256);
        assert_eq!(counters().deferred_turns, 4);
    }

    /// The first of two VMs to leave is not the last turn.
    #[test]
    fn a_departing_machine_leaves_orphans_to_whoever_is_still_running() {
        let mut leaving = TaskContext::new(true);
        reset_counters();
        let children = (0..2048)
            .map(|_| Value::Tuple(Heap::new(Vec::new())))
            .collect();
        drop(Heap::new_with(
            children,
            super::super::value::drain_payload::<Vec<Value>>,
            super::super::value::reset_payload::<Vec<Value>>,
        ));
        assert_eq!(counters().deferred, 1024);

        let mut still_running = TaskContext::new(false);
        leaving.finish();
        assert!(!orphaned_deferred_remains());
        assert_eq!(
            counters().deferred,
            1024,
            "another machine's tasks still have turns to charge"
        );

        still_running.finish();
        while orphaned_deferred_remains() {
            super::super::value::drain_deferred(256);
        }
        assert_eq!(counters().deferred, 0);
        assert_eq!(counters().deferred_drained, 1024);
        assert_eq!(counters().max_deferred_batch, 256);
    }

    #[test]
    fn orphaned_deferred_work_outlives_its_task_and_is_retired_at_teardown() {
        let mut task = TaskContext::new(true);
        reset_counters();
        let children = (0..2048)
            .map(|_| Value::Tuple(Heap::new(Vec::new())))
            .collect();
        drop(Heap::new_with(
            children,
            super::super::value::drain_payload::<Vec<Value>>,
            super::super::value::reset_payload::<Vec<Value>>,
        ));
        assert_eq!(counters().deferred, 1024);

        task.finish();
        assert_eq!(counters().deferred, 1024, "retirement drains nothing");
        assert_eq!(counters().deferred_drained, 0);

        super::super::value::drain_deferred(256);
        assert_eq!(counters().deferred, 768);
        assert_eq!(counters().max_deferred_batch, 256);

        let mut turns = counters().deferred_turns;
        while orphaned_deferred_remains() {
            super::super::value::drain_deferred(256);
            turns += 1;
            assert_eq!(counters().deferred_turns, turns);
        }
        assert_eq!(counters().deferred, 0);
        assert_eq!(counters().deferred_drained, 1024);
        assert_eq!(
            counters().max_deferred_batch,
            256,
            "no turn exceeds the bound"
        );
    }

    /// With no heap task there is no turn to defer to, so the remainder past
    /// the inline budget takes the one drain nothing budgets, and that drain is
    /// counted: the count is what every machine path is asserted to leave at
    /// zero, and here it is the exact number of values past the inline budget.
    #[test]
    fn a_value_dropped_with_no_task_active_is_drained_at_once_and_counted() {
        reset_counters();
        let children = (0..2048)
            .map(|_| Value::Tuple(Heap::new(Vec::new())))
            .collect();
        drop(Heap::new_with(
            children,
            super::super::value::drain_payload::<Vec<Value>>,
            super::super::value::reset_payload::<Vec<Value>>,
        ));
        assert_eq!(counters().deferred, 0);
        assert_eq!(counters().deferred_enqueued, 0);
        assert_eq!(counters().unbudgeted_drained, 1024);
        assert_eq!(counters().live, 0);
    }

    #[test]
    fn interned_strings_use_the_immortal_count_without_rc_traffic() {
        reset_counters();
        let first = Value::interned_str("heap-test-immortal-string");
        let second = Value::interned_str("heap-test-immortal-string");
        drop(first);
        drop(second);

        let counters = counters();
        assert_eq!(counters.immortal_allocations, 1);
        assert_eq!(counters.immortal_hits, 1);
        assert_eq!(counters.retains, 0);
        assert_eq!(counters.releases, 0);
        assert_eq!(counters.live, 0);
    }
}
