#![allow(
    clippy::missing_const_for_thread_local,
    reason = "Engine::default is not const"
)]

use std::alloc::{Layout, handle_alloc_error};
use std::alloc::{alloc, dealloc};
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, MutexGuard};

use wizir::run_world::RunWorld;

use crate::execution::{BlockOwner, GuestMemory, MemoryCharge, MemoryLimit, TaskKey};
use crate::runtime::observations::Crossing;

use super::value::{RetirementWork, Value};

const MT_BIT: usize = 1 << (usize::BITS - 1);
/// The cached answer to whether a node's payload reaches a channel ([ADR-0209]): 0 not yet
/// known, 1 no, 2 yes; `make_mut` forgets it.
const REACH_SHIFT: u32 = usize::BITS - 3;
const REACH_MASK: usize = 0b11 << REACH_SHIFT;
const COUNT_MASK: usize = !(MT_BIT | REACH_MASK);
const IMMORTAL: usize = usize::MAX;

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
    static INSTRUMENTS: Cell<u8> = const { Cell::new(0) };
    static RETIRED: Cell<bool> = const { Cell::new(false) };
}

const COUNTING: u8 = 1;
const WATCHING: u8 = 2;

/// Every literal node the process has published, owned until it exits ([ADR-0146]).
static LITERALS: LazyLock<Mutex<HashMap<&'static str, Rooted>>> = LazyLock::new(Default::default);

#[repr(C)]
struct Header {
    word: Cell<usize>,
    charge: Cell<Option<MemoryCharge>>,
}

#[repr(C)]
struct Node<T> {
    header: Header,
    drain: fn(&mut T, &mut Vec<Value>),
    reset: fn(&mut T, T),
    value: ManuallyDrop<T>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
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
    /// Bytes outside each new slice's window that its storage held: what a small slice keeps alive.
    pub byte_slice_retained: u64,
    /// Bytes copied when a write to shared `Bytes` storage separated it.
    pub bytes_copied: u64,
    /// Values that crossed to another task with nothing else sharing them.
    pub crossing_moves: u64,
    /// Values that crossed still shared with their sender.
    pub crossing_copies: u64,
    /// Atomic promotions at a crossing: zero until shared-state construction ships.
    pub crossing_promotes: u64,
    pub immortal_allocations: u64,
    pub immortal_hits: u64,
    pub live: u64,
    pub peak_live: u64,
    pub peak_guest_bytes: u64,
    pub pooled: u64,
    pub peak_pooled: u64,
    pub deferred: u64,
    pub peak_deferred: u64,
    pub deferred_enqueued: u64,
    pub deferred_drained: u64,
    pub deferred_turns: u64,
    pub max_deferred_batch: u64,
    /// Values retired with no heap task to defer to, outside the per-turn bound. Zero on a path is
    /// the only proof that path avoids this drain.
    pub unbudgeted_drained: u64,
    /// `Arena` values released by their last owner, a `Graph`'s two included ([ADR-0206]).
    pub domains_retired: u64,
    /// Slots of released arenas reached by the drain cursor.
    pub domain_slots_reclaimed: u64,
    /// Values cleanup looked inside to find the resources an abandoned value holds.
    pub cleanup_visits: u64,
    /// Bytecode the VM dispatched, flushed when each machine drops; native code dispatches none.
    pub instructions: Instructions,
}

/// Dispatched VM instructions, in total and by the kind of work each does.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Instructions {
    pub total: u64,
    pub constants: u64,
    pub moves: u64,
    pub paths: u64,
    pub releases: u64,
    pub arithmetic: u64,
    pub compares: u64,
    pub branches: u64,
    pub calls: u64,
    pub builtin_calls: u64,
    pub returns: u64,
    pub cleanups: u64,
    pub builds: u64,
    pub variants: u64,
    pub iteration: u64,
    pub tasks: u64,
    pub other: u64,
}

impl Instructions {
    fn add(&mut self, other: &Self) {
        self.total += other.total;
        self.constants += other.constants;
        self.moves += other.moves;
        self.paths += other.paths;
        self.releases += other.releases;
        self.arithmetic += other.arithmetic;
        self.compares += other.compares;
        self.branches += other.branches;
        self.calls += other.calls;
        self.builtin_calls += other.builtin_calls;
        self.returns += other.returns;
        self.cleanups += other.cleanups;
        self.builds += other.builds;
        self.variants += other.variants;
        self.iteration += other.iteration;
        self.tasks += other.tasks;
        self.other += other.other;
    }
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
    fn fill(&mut self, node: Node<T>) {
        // SAFETY: the guard exclusively owns an allocation for `Node<T>`, and any
        // previous value was taken before this complete node is written.
        unsafe { self.ptr.as_ptr().write(node) };
        self.initialized = true;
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

/// What a released allocation can be reused for: a node of one payload type, or a block of one
/// field count.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReuseKey {
    Node(TypeId),
    Block(u32),
}

struct FramePool {
    limit: usize,
    count: usize,
    blocks: Vec<(ReuseKey, Vec<FreeBlock>)>,
}

impl FramePool {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            count: 0,
            blocks: Vec::new(),
        }
    }

    fn put(&mut self, tag: ReuseKey, block: FreeBlock) -> Result<(), FreeBlock> {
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
        sanitized(block, true);
        Ok(())
    }

    fn take(&mut self, tag: ReuseKey, layout: Layout) -> Option<FreeBlock> {
        let (_, blocks) = self
            .blocks
            .iter_mut()
            .find(|(candidate, _)| *candidate == tag)?;
        let block = blocks.pop()?;
        sanitized(block, false);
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
            sanitized(block, false);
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

#[cfg(wizzy_asan)]
unsafe extern "C" {
    fn __asan_poison_memory_region(address: *const u8, size: usize);
    fn __asan_unpoison_memory_region(address: *const u8, size: usize);
}

/// # Safety
/// The caller owns the region and no other thread accesses it while poisoned.
#[cfg(wizzy_asan)]
pub(crate) unsafe fn sanitize_region(address: *const u8, size: usize, pooled: bool) {
    // SAFETY: the caller owns the region for the requested transition.
    unsafe {
        if pooled {
            __asan_poison_memory_region(address, size);
        } else {
            __asan_unpoison_memory_region(address, size);
        }
    }
}

fn sanitized(block: FreeBlock, pooled: bool) {
    #[cfg(wizzy_asan)]
    // SAFETY: the frame pool owns this allocation until it is handed out or dropped.
    unsafe {
        sanitize_region(block.ptr.as_ptr(), block.layout.size(), pooled);
    }
    #[cfg(not(wizzy_asan))]
    let _ = (block, pooled);
}

#[derive(Default)]
struct DeferredQueue {
    chunks: Vec<RetirementWork>,
    len: usize,
}

#[derive(Default)]
struct Engine {
    active_frame: Option<(u64, FramePool)>,
    next_frame: u64,
    frames: BTreeMap<u64, FramePool>,
    active_task: Option<u64>,
    next_task: u64,
    tasks: HashMap<u64, DeferredQueue>,
    /// Drops left by a retired green task, under the per-turn budget ([ADR-0018], [ADR-0140]).
    orphaned: DeferredQueue,
    /// Values a channel or task identity owned when its last reference went: a running machine
    /// closes their linear parts before executing further ([ADR-0132]).
    retired: Vec<Value>,
    machines: u32,
    /// Where the running program's `Arena` keeps its slots, so its release counts as a domain's.
    domain: Option<DomainLayout>,
    live: u64,
    counters: RuntimeCounters,
    /// Elements each copy-on-write separation copied since a watch last took them.
    separations: Vec<u64>,
    separations_refused: bool,
    separation_span: u64,
    next_separation_span: u64,
}

impl Engine {
    fn active_frame_id(&self) -> Option<u64> {
        self.active_frame.as_ref().map(|(id, _)| *id)
    }

    /// An empty pool is not kept while its frame is suspended: activation makes it again.
    fn suspend_frame(&mut self) {
        if let Some((id, pool)) = self.active_frame.take()
            && pool.count > 0
        {
            assert!(self.frames.insert(id, pool).is_none());
        }
    }

    fn activate_frame(&mut self, id: u64, limit: usize) {
        if self.active_frame_id() == Some(id) {
            return;
        }
        self.suspend_frame();
        let pool = self
            .frames
            .remove(&id)
            .unwrap_or_else(|| FramePool::new(limit));
        self.active_frame = Some((id, pool));
    }

    fn remove_frame(&mut self, id: u64) -> FramePool {
        if self.active_frame_id() == Some(id) {
            self.active_frame.take().expect("active heap frame").1
        } else {
            self.frames.remove(&id).unwrap_or_else(|| FramePool::new(0))
        }
    }
}

/// The mark of a running machine, so identities that retire meanwhile hand it what they own.
#[derive(Debug)]
pub struct RunningMachine(PhantomData<Rc<()>>);

/// An `Arena`'s struct id and the field that holds its slots ([ADR-0206]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DomainLayout {
    pub arena: u32,
    pub values: usize,
}

impl DomainLayout {
    pub fn for_world(world: &RunWorld) -> Option<Self> {
        let arena = world.domains?.arena;
        let values = world
            .structs
            .get(arena.0 as usize)?
            .fields
            .iter()
            .position(|field| field == "values")?;
        Some(Self {
            arena: arena.0,
            values,
        })
    }
}

impl RunningMachine {
    pub fn new(domain: Option<DomainLayout>) -> Self {
        let _ = engine(|engine| {
            engine.machines += 1;
            engine.domain = domain;
        });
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

/// Where an observed machine takes the separations its spans recorded.
#[derive(Debug)]
pub struct SeparationWatch {
    taken: Vec<u64>,
    _confined: PhantomData<Rc<()>>,
}

impl Default for SeparationWatch {
    fn default() -> Self {
        Self::new()
    }
}

impl SeparationWatch {
    pub fn new() -> Self {
        Self {
            taken: Vec::new(),
            _confined: PhantomData,
        }
    }

    /// The elements of each separation since the last take, and whether one could not be recorded.
    pub fn take(&mut self) -> (&[u64], bool) {
        self.taken.clear();
        let refused = engine(|engine| {
            std::mem::swap(&mut engine.separations, &mut self.taken);
            std::mem::take(&mut engine.separations_refused)
        })
        .unwrap_or(false);
        (&self.taken, refused)
    }
}

/// The recording of separations while an observed machine executes, keeping an enclosing span's apart.
#[derive(Debug)]
pub struct SeparationSpan {
    armed: bool,
    span: u64,
    outer: Option<(Vec<u64>, bool)>,
    _confined: PhantomData<Rc<()>>,
}

impl SeparationSpan {
    pub fn begin() -> Self {
        let armed = instruments() & WATCHING != 0;
        let (span, outer) = engine(|engine| {
            engine.next_separation_span += 1;
            let span = std::mem::replace(&mut engine.separation_span, engine.next_separation_span);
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
            engine.separation_span = self.span;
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

/// The pause in recording while an unobserved machine lives inside an observed span, resuming if open.
#[derive(Debug)]
pub struct SeparationPause {
    paused: Option<u64>,
    _confined: PhantomData<Rc<()>>,
}

impl SeparationPause {
    #[expect(
        clippy::new_without_default,
        reason = "a pause takes the engine's open span as it is made; it has no neutral value"
    )]
    pub fn new() -> Self {
        let paused = (instruments() & WATCHING != 0)
            .then(|| engine(|engine| engine.separation_span))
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
            && engine(|engine| engine.separation_span) == Some(span)
        {
            set_instrument(WATCHING, true);
        }
    }
}

pub trait Elements {
    fn elements(&self) -> usize;
}

impl<T> Elements for Vec<T> {
    fn elements(&self) -> usize {
        self.len()
    }
}

impl<T> Elements for VecDeque<T> {
    fn elements(&self) -> usize {
        self.len()
    }
}

#[derive(Debug)]
pub struct FrameContext {
    id: Option<u64>,
    limit: usize,
    _confined: PhantomData<Rc<()>>,
}

impl FrameContext {
    pub fn new(limit: usize) -> Self {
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
            limit,
            _confined: PhantomData,
        }
    }

    pub fn activate(&self) {
        let id = self.id.expect("a live heap frame can be activated");
        engine(|engine| engine.activate_frame(id, self.limit))
            .expect("heap engine is available while a VM runs");
    }

    pub fn finish(&mut self) {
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

#[derive(Clone, Copy, Debug)]
pub enum TaskActivation {
    Active,
    Inactive,
}

#[derive(Debug)]
pub struct TaskContext {
    id: Option<u64>,
    _confined: PhantomData<Rc<()>>,
}

impl TaskContext {
    pub fn new(activation: TaskActivation) -> Self {
        let id = engine(|engine| {
            let id = engine.next_task;
            engine.next_task = engine.next_task.wrapping_add(1);
            assert!(
                engine.tasks.insert(id, DeferredQueue::default()).is_none(),
                "live heap task ids are unique"
            );
            if matches!(activation, TaskActivation::Active) {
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

    pub fn activate(&self) {
        let id = self.id.expect("a live heap task can be activated");
        engine(|engine| {
            assert!(engine.tasks.contains_key(&id), "heap task is registered");
            engine.active_task = Some(id);
        })
        .expect("heap engine is available while a VM runs");
    }

    pub fn finish(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let (restore_task, restore_frame) = engine(|engine| {
            let restore_task = (engine.active_task != Some(id))
                .then_some(engine.active_task)
                .flatten();
            let restore_frame = restore_task.and(
                engine
                    .active_frame
                    .as_ref()
                    .map(|(frame, pool)| (*frame, pool.limit)),
            );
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
            if let Some((frame, limit)) = restore_frame {
                engine.activate_frame(frame, limit);
            }
        });
    }
}

impl Drop for TaskContext {
    fn drop(&mut self) {
        self.finish();
    }
}

/// A published literal node, crossing threads because no code writes an immortal node afterwards.
#[derive(Clone, Copy)]
struct Rooted(NonNull<Node<String>>);

// SAFETY: after publication no code writes an immortal node's header or payload,
// and the root never frees one, so the pointer stays valid on every thread.
unsafe impl Send for Rooted {}

// SAFETY: after publication no code writes an immortal node's header or payload,
// so threads sharing the pointer only read an unwritten header and `String`.
unsafe impl Sync for Rooted {}

enum Publication {
    Published(Rooted),
    Lost(Rooted),
}

pub struct Heap<T: 'static> {
    ptr: NonNull<Node<T>>,
    _confined: PhantomData<Rc<()>>,
}

#[derive(Debug)]
#[must_use]
pub struct Nodes<T> {
    charge: Option<MemoryCharge>,
    payload: PhantomData<T>,
}

impl<T> Default for Nodes<T> {
    fn default() -> Self {
        Self {
            charge: None,
            payload: PhantomData,
        }
    }
}

impl<T: 'static> Nodes<T> {
    pub fn take(&mut self) -> Option<NodeReservation<T>> {
        let charge = self.charge.as_mut()?.split(size_of::<Node<T>>())?;
        Some(NodeReservation {
            charge: Some(charge),
            payload: PhantomData,
        })
    }
}

#[derive(Debug)]
#[must_use]
pub struct NodeReservation<T> {
    charge: Option<MemoryCharge>,
    payload: PhantomData<T>,
}

impl<T: super::value::HeapPayload + 'static> NodeReservation<T> {
    pub fn fill(self, value: T) -> Heap<T> {
        Heap::allocate(
            value,
            super::value::drain_payload::<T>,
            super::value::reset_payload::<T>,
            self.charge,
        )
    }
}

impl<T: 'static> Heap<T> {
    pub fn reserve_nodes(
        memory: &GuestMemory,
        task: TaskKey,
        count: usize,
    ) -> Result<Nodes<T>, MemoryLimit> {
        if count == 0 {
            return Ok(Nodes::default());
        }
        let bytes = count.saturating_mul(size_of::<Node<T>>());
        Ok(Nodes {
            charge: Some(memory.reserve(task, bytes)?),
            payload: PhantomData,
        })
    }

    pub fn reserve(
        memory: &GuestMemory,
        task: TaskKey,
        storage_bytes: usize,
    ) -> Result<NodeReservation<T>, MemoryLimit> {
        Self::reserve_with(storage_bytes, |bytes| memory.reserve(task, bytes).map(Some))
    }

    pub(crate) fn reserve_with<E>(
        storage_bytes: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<NodeReservation<T>, E> {
        let bytes = size_of::<Node<T>>().saturating_add(storage_bytes);
        Ok(NodeReservation {
            charge: reserve(bytes)?,
            payload: PhantomData,
        })
    }

    pub(super) fn admitted(&self) -> bool {
        if self.word() == IMMORTAL {
            return true;
        }
        // SAFETY: All handles of this live non-immortal node stay on the execution thread.
        let charge = unsafe { &self.ptr.as_ref().header.charge };
        let existing = charge.take();
        let admitted = existing.is_some();
        charge.set(existing);
        admitted
    }

    pub(super) fn admit(
        &self,
        memory: &GuestMemory,
        task: TaskKey,
        storage: impl FnOnce(&T) -> usize,
    ) -> Result<(), MemoryLimit> {
        if !self.admitted() {
            let bytes = size_of::<Node<T>>().saturating_add(storage(self));
            let charge = memory.reserve(task, bytes)?;
            // SAFETY: This node is live, thread-confined and has no existing charge.
            unsafe { self.ptr.as_ref().header.charge.set(Some(charge)) };
        }
        Ok(())
    }

    pub(crate) fn prepare_storage<E>(
        &mut self,
        storage_bytes: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
        copy: impl FnOnce(&T) -> T,
    ) -> Result<(), E>
    where
        T: super::value::HeapPayload + Elements,
    {
        if !self.is_unique() {
            let reservation = Self::reserve_with(storage_bytes, reserve)?;
            let replacement = reservation.fill(copy(self));
            record_cow_clone(replacement.elements());
            *self = replacement;
            return Ok(());
        }
        // SAFETY: The only owner may extend the charge before growing its backing storage.
        let charge = unsafe { (*self.ptr.as_ptr()).header.charge.get_mut() };
        let bytes = size_of::<Node<T>>().saturating_add(storage_bytes);
        if let Some(current) = charge {
            if let Some(extra) = bytes.checked_sub(current.bytes()).filter(|&n| n > 0) {
                current.extend(reserve(extra)?.expect("a guest buffer grows in its execution"));
            }
        } else {
            *charge = reserve(bytes)?;
        }
        Ok(())
    }

    pub(crate) fn storage_committed(&mut self, storage_bytes: usize) {
        assert!(self.is_unique(), "only a unique node can change capacity");
        // SAFETY: The only owner has finished replacing the payload's buffer.
        if let Some(charge) = unsafe { (*self.ptr.as_ptr()).header.charge.get_mut() } {
            charge.truncate(size_of::<Node<T>>().saturating_add(storage_bytes));
        }
    }

    pub fn new_with(value: T, drain: fn(&mut T, &mut Vec<Value>), reset: fn(&mut T, T)) -> Self {
        Self::allocate(value, drain, reset, None)
    }

    fn allocate(
        value: T,
        drain: fn(&mut T, &mut Vec<Value>),
        reset: fn(&mut T, T),
        charge: Option<MemoryCharge>,
    ) -> Self {
        let tag = TypeId::of::<T>();
        let layout = Layout::new::<Node<T>>();
        let reused = acquire(ReuseKey::Node(tag), layout);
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
                debug_assert!(node.header.charge.get_mut().is_none());
                node.header.word.set(1);
                node.drain = drain;
                node.reset = reset;
                if charge.is_some() {
                    *node.value = value;
                } else {
                    reset(&mut node.value, value);
                }
                node.header.charge.set(charge);
            } else {
                ptr.as_ptr().write(Node {
                    header: Header {
                        word: Cell::new(1),
                        charge: Cell::new(charge),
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

    pub fn make_mut(&mut self) -> &mut T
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
        let word = self.word();
        if word & REACH_MASK != 0 {
            // SAFETY: a unique live handle points to its initialized node header.
            unsafe { self.ptr.as_ref().header.word.set(word & !REACH_MASK) };
        }
        // SAFETY: the uniqueness check or replacement leaves this as the sole
        // handle to an initialized node confined to this thread.
        unsafe { &mut *(&raw mut (*self.ptr.as_ptr()).value).cast::<T>() }
    }

    /// The node's cached answer to whether its payload reaches a channel ([ADR-0209]).
    pub fn reach(&self) -> u8 {
        let word = self.word();
        if word == IMMORTAL {
            1
        } else {
            ((word & REACH_MASK) >> REACH_SHIFT) as u8
        }
    }

    pub fn set_reach(&self, reach: u8) {
        let word = self.word();
        if word != IMMORTAL {
            let word = (word & !REACH_MASK) | ((reach as usize) << REACH_SHIFT);
            // SAFETY: confinement excludes concurrent access to a live node's header.
            unsafe { self.ptr.as_ref().header.word.set(word) };
        }
    }

    pub fn is_unique(&self) -> bool {
        (self.word() & !REACH_MASK) == 1
    }

    pub fn strong_count(&self) -> usize {
        let word = self.word();
        if word == IMMORTAL {
            IMMORTAL
        } else {
            word & COUNT_MASK
        }
    }

    pub fn try_unwrap(self) -> Result<T, Self> {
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
        retire_node(ptr, false);
        Ok(value)
    }

    pub fn drain_into(self, work: &mut Vec<Value>) {
        let this = ManuallyDrop::new(self);
        if !this.release() {
            return;
        }
        // SAFETY: the final release leaves exclusive ownership of an initialized node.
        let drain = unsafe { this.ptr.as_ref().drain };
        // SAFETY: final ownership and thread confinement permit mutable payload access.
        let value = unsafe { &mut *(&raw mut (*this.ptr.as_ptr()).value).cast::<T>() };
        drain(value, work);
        retire_node(this.ptr, true);
    }

    fn word(&self) -> usize {
        // SAFETY: a live heap handle always points to its initialized node header;
        // an immortal one is never written after publication, so no thread races it.
        unsafe { self.ptr.as_ref().header.word.get() }
    }

    fn release(&self) -> bool {
        // SAFETY: a live heap handle always points to its initialized node header.
        release_word(unsafe { &self.ptr.as_ref().header.word })
    }
}

/// One release of a counted object's word; true when it was the last.
fn release_word(word: &Cell<usize>) -> bool {
    let value = word.get();
    if value == IMMORTAL {
        return false;
    }
    assert_eq!(value & MT_BIT, 0, "atomic heap objects require Shared<T>");
    let count = value & COUNT_MASK;
    assert!(count > 0, "a live heap handle has a positive count");
    // The cached reach bits sit above the count, so a decrement keeps them.
    word.set(value - 1);
    record_release();
    count == 1
}

fn retain_word(word: &Cell<usize>) {
    let value = word.get();
    if value != IMMORTAL {
        assert_eq!(value & MT_BIT, 0, "atomic heap objects require Shared<T>");
        let count = value & COUNT_MASK;
        assert!(count > 0 && count < COUNT_MASK, "heap count is in range");
        word.set(value + 1);
        record_retain();
    }
}

impl Heap<String> {
    /// The process root's node for `text`, published by the first load of that text ([ADR-0146]).
    pub fn literal(text: &str) -> Self {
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

impl<T: fmt::Display + 'static> fmt::Display for Heap<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(formatter)
    }
}

impl<T: 'static> Clone for Heap<T> {
    fn clone(&self) -> Self {
        // SAFETY: `self` keeps the initialized node alive through the increment.
        retain_word(unsafe { &self.ptr.as_ref().header.word });
        Self {
            ptr: self.ptr,
            _confined: PhantomData,
        }
    }
}

impl<T: fmt::Debug + 'static> fmt::Debug for Heap<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(formatter)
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
        unsafe { &*(&raw const (*self.ptr.as_ptr()).value).cast::<T>() }
    }
}

impl AsRef<str> for Heap<String> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<T: PartialEq + 'static> PartialEq for Heap<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq + 'static> Eq for Heap<T> {}

impl<T: PartialOrd + 'static> PartialOrd for Heap<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        (**self).partial_cmp(&**other)
    }
}

impl<T: Ord + 'static> Ord for Heap<T> {
    fn cmp(&self, other: &Self) -> Ordering {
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
        let value = unsafe { &mut *(&raw mut (*self.ptr.as_ptr()).value).cast::<T>() };
        let mut work = Vec::new();
        drain(value, &mut work);
        retire_node(self.ptr, true);
        super::value::drain_values(work);
    }
}

/// The 24 bytes before a struct value's, enum value's or tuple's fields ([ADR-0216]).
#[repr(C, align(8))]
#[derive(Debug)]
pub struct BlockHeader {
    word: Cell<usize>,
    id: u32,
    variant: u32,
    len: u32,
    kind: u8,
    owner: BlockOwner,
}

const _: () = assert!(std::mem::size_of::<BlockHeader>() == 24);
// `fields_of` steps one header past the start, which is where `block_layout` puts the fields.
const _: () = assert!(size_of::<BlockHeader>().is_multiple_of(align_of::<Value>()));
// Compiled code loads the count word as an I64 and a block register's payload as one pointer.
#[cfg(not(target_family = "wasm"))]
const _: () = assert!(
    std::mem::size_of::<usize>() == std::mem::size_of::<i64>()
        && std::mem::size_of::<Block>() == std::mem::size_of::<i64>()
);

/// What built a block, which compiled code needs to hand it back as a value.
pub const BLOCK_STRUCT: u8 = 0;
pub const BLOCK_ENUM: u8 = 1;
pub const BLOCK_TUPLE: u8 = 2;

#[cfg(not(target_family = "wasm"))]
pub const BLOCK_WORD: i32 = std::mem::offset_of!(BlockHeader, word) as i32;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_KIND: i32 = std::mem::offset_of!(BlockHeader, kind) as i32;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_ID: i32 = std::mem::offset_of!(BlockHeader, id) as i32;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_VARIANT: i32 = std::mem::offset_of!(BlockHeader, variant) as i32;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_LEN: i32 = std::mem::offset_of!(BlockHeader, len) as i32;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_FIELDS: i32 = std::mem::size_of::<BlockHeader>() as i32;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_COUNT_MASK: i64 = COUNT_MASK as i64;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_IMMORTAL: i64 = IMMORTAL as i64;
#[cfg(not(target_family = "wasm"))]
pub const BLOCK_REACH_MASK: i64 = REACH_MASK as i64;

/// A field-less block's kind, identity and variant.
type FieldlessKey = (u8, u32, u32);

/// The one block of each field-less variant, owned by the process ([ADR-0216]).
static FIELDLESS: LazyLock<Mutex<HashMap<FieldlessKey, RootedBlock>>> =
    LazyLock::new(Default::default);

thread_local! {
    static FIELDLESS_SEEN: RefCell<HashMap<FieldlessKey, RootedBlock>> =
        RefCell::new(HashMap::new());
}

/// A field-less block crossing threads because nothing writes an immortal block.
#[derive(Clone, Copy)]
struct RootedBlock(NonNull<BlockHeader>);

// SAFETY: an immortal block's header is written once before it is rooted and never again,
// and the root never frees it, so the pointer stays valid on every thread.
unsafe impl Send for RootedBlock {}

// SAFETY: after rooting no code writes an immortal block: the Rust count paths test the
// sentinel first and compiled code branches around its store, so threads only read its header.
unsafe impl Sync for RootedBlock {}

/// A struct value's, enum value's or tuple's fields in one counted allocation ([ADR-0216]).
#[repr(transparent)]
pub struct Block {
    ptr: NonNull<BlockHeader>,
    _confined: PhantomData<Rc<()>>,
}

#[derive(Debug)]
#[must_use]
pub struct BlockSlot<const N: u32> {
    charge: Option<MemoryCharge>,
}

pub type PayloadSlot = BlockSlot<1>;

impl<const N: u32> BlockSlot<N> {
    pub fn reserve<E>(
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        Ok(Self {
            charge: reserve(block_layout(N).size())?,
        })
    }

    fn owner(self) -> BlockOwner {
        self.charge.map(BlockOwner::attach).unwrap_or_default()
    }
}

impl BlockSlot<1> {
    pub fn variant(self, id: wizir::ids::EnumId, variant: u32, value: Value) -> Value {
        Value::Enum(Block::build(
            BLOCK_ENUM,
            id.0,
            variant,
            std::iter::once(value),
            self.owner(),
        ))
    }
}

impl BlockSlot<2> {
    pub fn pair(self, first: Value, second: Value) -> Value {
        Value::Tuple(Block::build(
            BLOCK_TUPLE,
            0,
            0,
            [first, second].into_iter(),
            self.owner(),
        ))
    }
}

impl Block {
    pub fn dictionary(
        memory: &GuestMemory,
        task: TaskKey,
        conformance: u32,
        mut witnesses: impl ExactSizeIterator<Item = Value>,
    ) -> Result<Self, MemoryLimit> {
        let count = witnesses
            .len()
            .checked_add(1)
            .expect("a dictionary fits in memory");
        let fields = (0..count).map(|index| {
            if index == 0 {
                Value::Int(i64::from(conformance))
            } else {
                witnesses.next().expect("one field for each witness")
            }
        });
        Self::try_new(memory, task, BLOCK_TUPLE, 0, 0, fields)
    }

    pub fn try_new(
        memory: &GuestMemory,
        task: TaskKey,
        kind: u8,
        id: u32,
        variant: u32,
        values: impl ExactSizeIterator<Item = Value>,
    ) -> Result<Self, MemoryLimit> {
        Self::try_with(kind, id, variant, values, |bytes| {
            memory.reserve(task, bytes).map(Some)
        })
    }

    pub(crate) fn try_with<E>(
        kind: u8,
        id: u32,
        variant: u32,
        values: impl ExactSizeIterator<Item = Value>,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        let len = u32::try_from(values.len()).expect("a block's field count fits its header");
        let owner = if len == 0 {
            BlockOwner::default()
        } else {
            reserve(block_layout(len).size())?
                .map(BlockOwner::attach)
                .unwrap_or_default()
        };
        Ok(Self::build(kind, id, variant, values, owner))
    }

    pub fn new(
        kind: u8,
        id: u32,
        variant: u32,
        values: impl ExactSizeIterator<Item = Value>,
    ) -> Self {
        Self::build(kind, id, variant, values, BlockOwner::default())
    }

    fn build(
        kind: u8,
        id: u32,
        variant: u32,
        values: impl ExactSizeIterator<Item = Value>,
        owner: BlockOwner,
    ) -> Self {
        let len = u32::try_from(values.len()).expect("a block's field count fits its header");
        if len == 0 {
            return Self::fieldless(kind, id, variant);
        }
        let layout = block_layout(len);
        let ptr = match acquire(ReuseKey::Block(len), layout) {
            Some(block) => block.ptr.cast::<BlockHeader>(),
            None => allocate_block(layout),
        };
        // SAFETY: `ptr` is an exclusively owned allocation of `layout`, whose first 24
        // bytes hold the header.
        unsafe {
            ptr.as_ptr().write(BlockHeader {
                word: Cell::new(1),
                id,
                variant,
                len,
                kind,
                owner,
            });
        }
        let mut unfilled = UnfilledBlock { ptr, written: 0 };
        for value in values {
            assert!(
                unfilled.written < len,
                "a block receives its declared field count"
            );
            // SAFETY: the slot lies inside the allocation's `len` fields and is unwritten.
            unsafe { fields_of(ptr).add(unfilled.written as usize).write(value) };
            unfilled.written += 1;
        }
        assert_eq!(
            unfilled.written, len,
            "a block receives its declared field count"
        );
        std::mem::forget(unfilled);
        Self {
            ptr,
            _confined: PhantomData,
        }
    }

    /// The process's one block of a field-less variant, which no count operation touches.
    fn fieldless(kind: u8, id: u32, variant: u32) -> Self {
        let key = (kind, id, variant);
        let seen = FIELDLESS_SEEN
            .try_with(|seen| seen.borrow().get(&key).copied())
            .ok()
            .flatten();
        let rooted = seen.unwrap_or_else(|| {
            let rooted = {
                let mut root = FIELDLESS
                    .lock()
                    .expect("the field-less root's critical sections cannot panic");
                *root.entry(key).or_insert_with(|| {
                    let ptr = allocate_block(block_layout(0));
                    // SAFETY: a fresh allocation of a header's layout, written once
                    // before any other thread can see it.
                    unsafe {
                        ptr.as_ptr().write(BlockHeader {
                            word: Cell::new(IMMORTAL),
                            id,
                            variant,
                            len: 0,
                            kind,
                            owner: BlockOwner::default(),
                        });
                    }
                    RootedBlock(ptr)
                })
            };
            let _ = FIELDLESS_SEEN.try_with(|seen| seen.borrow_mut().insert(key, rooted));
            rooted
        });
        Self {
            ptr: rooted.0,
            _confined: PhantomData,
        }
    }

    /// The address of the process's block of a field-less variant, which is never freed.
    #[cfg(not(target_family = "wasm"))]
    pub fn fieldless_raw(kind: u8, id: u32, variant: u32) -> i64 {
        Self::fieldless(kind, id, variant).into_raw()
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn kind(&self) -> u8 {
        self.header().kind
    }

    /// The count this handle held, handed to the pointer compiled code holds.
    #[cfg(not(target_family = "wasm"))]
    pub fn into_raw(self) -> i64 {
        ManuallyDrop::new(self).ptr.as_ptr().expose_provenance() as i64
    }

    /// The handle whose count compiled code held at `raw`.
    ///
    /// # Safety
    ///
    /// `raw` came from [`Block::into_raw`] on this thread, and its count is handed back once.
    #[cfg(not(target_family = "wasm"))]
    pub unsafe fn from_raw(raw: i64) -> Self {
        let ptr = std::ptr::with_exposed_provenance_mut::<BlockHeader>(raw as usize);
        let block = Self {
            ptr: NonNull::new(ptr).expect("a held block is not null"),
            _confined: PhantomData,
        };
        debug_assert!(
            block.strong_count() > 0,
            "a block register names a block its owner keeps alive"
        );
        block
    }

    /// A new handle to the live block compiled code holds at `raw`.
    ///
    /// # Safety
    ///
    /// `raw` points to a live block on this thread.
    #[cfg(not(target_family = "wasm"))]
    pub unsafe fn retained(raw: i64) -> Self {
        // SAFETY: the caller guarantees a live block, whose count this borrow does not own.
        let borrowed = ManuallyDrop::new(unsafe { Self::from_raw(raw) });
        Self::clone(&borrowed)
    }

    pub(super) fn admitted(&self) -> bool {
        let header = self.header();
        header.len == 0 || header.owner.attached()
    }

    pub(super) fn admit(&self, memory: &GuestMemory, task: TaskKey) -> Result<(), MemoryLimit> {
        if !self.admitted() {
            let header = self.header();
            header
                .owner
                .assign(memory.reserve(task, block_layout(header.len).size())?);
        }
        Ok(())
    }

    pub fn id(&self) -> u32 {
        self.header().id
    }

    pub fn variant(&self) -> u32 {
        self.header().variant
    }

    pub fn is_unique(&self) -> bool {
        (self.header().word.get() & !REACH_MASK) == 1
    }

    /// The block's cached answer to whether its fields reach a channel ([ADR-0209]), kept in
    /// the count word's reach bits as a node keeps it.
    pub fn reach(&self) -> u8 {
        let word = self.header().word.get();
        if word == IMMORTAL {
            1
        } else {
            ((word & REACH_MASK) >> REACH_SHIFT) as u8
        }
    }

    pub fn set_reach(&self, reach: u8) {
        let word = &self.header().word;
        if word.get() != IMMORTAL {
            word.set((word.get() & !REACH_MASK) | ((reach as usize) << REACH_SHIFT));
        }
    }

    pub fn strong_count(&self) -> usize {
        let word = self.header().word.get();
        if word == IMMORTAL {
            IMMORTAL
        } else {
            word & COUNT_MASK
        }
    }

    pub fn try_make_mut(
        &mut self,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<&mut [Value], MemoryLimit> {
        if !self.is_empty() && !self.is_unique() {
            let header = self.header();
            let replacement = Self::try_new(
                memory,
                task,
                header.kind,
                header.id,
                header.variant,
                self.iter().cloned(),
            )?;
            record_cow_clone(replacement.len());
            *self = replacement;
        }
        Ok(self.make_mut())
    }

    pub fn make_mut(&mut self) -> &mut [Value] {
        if self.header().len == 0 {
            return &mut [];
        }
        if !self.is_unique() {
            let header = self.header();
            let replacement =
                Self::new(header.kind, header.id, header.variant, self.iter().cloned());
            record_cow_clone(replacement.len());
            *self = replacement;
        }
        let word = &self.header().word;
        word.set(word.get() & !REACH_MASK);
        // SAFETY: the uniqueness check or replacement leaves this as the sole handle
        // to an initialized block confined to this thread.
        unsafe { std::slice::from_raw_parts_mut(fields_of(self.ptr), self.header().len as usize) }
    }

    pub fn drain_into(self, work: &mut Vec<Value>) {
        let this = ManuallyDrop::new(self);
        if !release_word(&this.header().word) {
            return;
        }
        let start = work.len();
        // SAFETY: the final release leaves exclusive ownership of every field.
        unsafe { take_fields(this.ptr, this.header().len, work) };
        count_released_domain(this.header(), &work[start..]);
        retire_block(this.ptr);
    }

    fn header(&self) -> &BlockHeader {
        // SAFETY: a live block handle points to its initialized header.
        unsafe { self.ptr.as_ref() }
    }
}

impl Clone for Block {
    fn clone(&self) -> Self {
        retain_word(&self.header().word);
        Self {
            ptr: self.ptr,
            _confined: PhantomData,
        }
    }
}

impl Deref for Block {
    type Target = [Value];

    fn deref(&self) -> &[Value] {
        debug_assert!(
            self.strong_count() > 0,
            "a block handle points at a live block"
        );
        // SAFETY: a positive count keeps every initialized field alive for this borrow.
        unsafe { std::slice::from_raw_parts(fields_of(self.ptr), self.header().len as usize) }
    }
}

impl fmt::Debug for Block {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if !release_word(&self.header().word) {
            return;
        }
        let mut work = Vec::new();
        // SAFETY: the final release leaves exclusive ownership of every field.
        unsafe { take_fields(self.ptr, self.header().len, &mut work) };
        count_released_domain(self.header(), &work);
        retire_block(self.ptr);
        super::value::drain_values(work);
    }
}

/// A block whose header and first `written` fields are written, until it is published.
struct UnfilledBlock {
    ptr: NonNull<BlockHeader>,
    written: u32,
}

impl Drop for UnfilledBlock {
    fn drop(&mut self) {
        let mut work = Vec::new();
        // SAFETY: the guard owns the only count and the initialized prefix.
        unsafe {
            let last = release_word(&self.ptr.as_ref().word);
            debug_assert!(last);
            take_fields(self.ptr, self.written, &mut work);
        }
        retire_block(self.ptr);
        super::value::drain_values(work);
    }
}

fn block_layout(len: u32) -> Layout {
    Layout::new::<BlockHeader>()
        .extend(Layout::array::<Value>(len as usize).expect("a block's layout fits the host"))
        .expect("a block's layout fits the host")
        .0
        .pad_to_align()
}

fn fields_of(ptr: NonNull<BlockHeader>) -> *mut Value {
    ptr.as_ptr().wrapping_add(1).cast::<Value>()
}

/// # Safety
///
/// The caller exclusively owns the block's first `len` initialized fields, which this moves out.
unsafe fn take_fields(ptr: NonNull<BlockHeader>, len: u32, into: &mut Vec<Value>) {
    let len = len as usize;
    into.reserve(len);
    for at in 0..len {
        // SAFETY: each initialized field is read exactly once.
        into.push(unsafe { fields_of(ptr).add(at).read() });
    }
}

fn allocate_block(layout: Layout) -> NonNull<BlockHeader> {
    // SAFETY: a block layout is never zero-sized: it holds at least the header.
    let raw = unsafe { alloc(layout) };
    NonNull::new(raw)
        .unwrap_or_else(|| handle_alloc_error(layout))
        .cast()
}

fn retire_block(ptr: NonNull<BlockHeader>) {
    // SAFETY: the caller moved every field out and owns the header.
    let header = unsafe { ptr.as_ref() };
    let len = header.len;
    let layout = block_layout(len);
    header.owner.release(layout.size());
    let block = FreeBlock {
        ptr: ptr.cast(),
        layout,
        drop_value: drop_nothing,
        initialized: false,
    };
    if !offer_to_frame(ReuseKey::Block(len), block) {
        // SAFETY: the last handle owns this exact allocation, whose fields are gone.
        unsafe { dealloc(block.ptr.as_ptr(), block.layout) };
    }
}

unsafe fn drop_nothing(_: NonNull<u8>) {}

/// The hand-over of what a retiring identity owns to the running machine, or to `work` when none runs.
pub fn retire_owned(values: impl Iterator<Item = Value>, work: &mut Vec<Value>) {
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

pub fn deferred_pending() -> bool {
    engine(|engine| {
        !engine.orphaned.chunks.is_empty()
            || engine
                .active_task
                .and_then(|task| engine.tasks.get(&task))
                .is_some_and(|queue| !queue.chunks.is_empty())
    })
    .unwrap_or(false)
}

#[inline]
pub fn retirements_pending() -> bool {
    RETIRED.get()
}

pub fn take_retired() -> Vec<Value> {
    RETIRED.set(false);
    engine(|engine| std::mem::take(&mut engine.retired)).unwrap_or_default()
}

pub fn deactivate_frame() {
    let _ = engine(Engine::suspend_frame);
}

pub fn deactivate_task() {
    let _ = engine(|engine| engine.active_task = None);
}

pub(crate) fn defer_values(mut values: RetirementWork) -> Result<(), RetirementWork> {
    values.compact();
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

/// A chunk to retire this turn, and whether it outlived its task. Orphans go first: nothing else
/// will ask for them.
pub(crate) fn take_deferred_chunk() -> Option<(RetirementWork, bool)> {
    let measured = tracking();
    engine(|engine| {
        let (queue, orphaned) = if engine.orphaned.chunks.is_empty() {
            (
                engine
                    .active_task
                    .and_then(|task| engine.tasks.get_mut(&task))?,
                false,
            )
        } else {
            (&mut engine.orphaned, true)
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

pub(crate) fn return_deferred_chunk(mut values: RetirementWork, orphaned: bool) {
    values.compact();
    if values.is_empty() {
        return;
    }
    let measured = tracking();
    let returned = engine(|engine| {
        let Some(queue) = (if orphaned {
            Some(&mut engine.orphaned)
        } else {
            engine
                .active_task
                .and_then(|task| engine.tasks.get_mut(&task))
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

/// Whether a synthetic teardown turn has orphaned work to retire ([ADR-0140]). The queue is shared
/// by every VM on this thread, so a machine leaving while another has tasks retires nothing.
pub fn orphaned_deferred_remains() -> bool {
    engine(|engine| {
        engine.tasks.is_empty()
            && engine.active_task.is_none()
            && !engine.orphaned.chunks.is_empty()
    })
    .unwrap_or(false)
}

pub fn record_deferred_drained(values: usize) {
    count(|counters| {
        counters.deferred_drained += values as u64;
        counters.deferred_turns += 1;
        counters.max_deferred_batch = counters.max_deferred_batch.max(values as u64);
    });
}

pub fn record_unbudgeted_drained(values: usize) {
    count(|counters| counters.unbudgeted_drained += values as u64);
}

pub fn record_cleanup_visits(values: u64) {
    count(|counters| counters.cleanup_visits += values);
}

pub fn reset_counters() {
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

pub fn stop_counters() {
    set_instrument(COUNTING, false);
}

pub fn record_crossing(crossing: Crossing) {
    count(|counters| match crossing {
        Crossing::Move => counters.crossing_moves += 1,
        Crossing::Copy => counters.crossing_copies += 1,
        Crossing::Promote => counters.crossing_promotes += 1,
    });
}

/// One copy of shared storage giving its new owner `elements` values, entries, members, or bytes.
pub fn record_cow_clone(elements: usize) {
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

pub fn record_byte_slice(retained: usize) {
    count(|counters| {
        counters.byte_slices += 1;
        counters.byte_slice_retained += retained as u64;
    });
}

pub fn record_bytes_copied(copied: usize) {
    count(|counters| counters.bytes_copied += copied as u64);
}

pub fn record_immortal_hit() {
    count(|counters| counters.immortal_hits += 1);
}

pub fn record_guest_peak(memory: &GuestMemory) {
    count(|counters| {
        counters.peak_guest_bytes = counters.peak_guest_bytes.max(memory.peak_bytes());
    });
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn record_native_pool(stats: crate::compiled::Stats) {
    count(|counters| {
        counters.allocations += stats.allocations;
        counters.logical_frees += stats.frees;
        counters.reuses += stats.reuses;
        counters.system_allocations += stats.system_allocations;
        counters.system_frees += stats.system_allocations;
        counters.peak_live = counters.peak_live.max(stats.peak_objects);
        counters.live += stats.allocations - stats.frees;
    });
}

pub fn record_instructions(dispatched: &Instructions) {
    count(|counters| counters.instructions.add(dispatched));
}

pub fn tracking() -> bool {
    instruments() & COUNTING != 0
}

pub fn counters() -> RuntimeCounters {
    engine(|engine| engine.counters).unwrap_or_default()
}

unsafe fn drop_value<T>(ptr: NonNull<u8>) {
    let mut ptr = ptr.cast::<Node<T>>();
    // SAFETY: callers use this function only for an initialized block tagged and
    // allocated as `Node<T>`, under the pool's exclusive ownership.
    unsafe { ManuallyDrop::drop(&mut ptr.as_mut().value) };
}

/// A released `Arena` retires one domain and leaves its slots to the drain cursor.
fn count_released_domain(header: &BlockHeader, fields: &[Value]) {
    if header.kind != BLOCK_STRUCT {
        return;
    }
    let measured = tracking();
    let _ = engine(|engine| {
        let Some(domain) = engine.domain.filter(|domain| domain.arena == header.id) else {
            return;
        };
        if measured {
            engine.counters.domains_retired += 1;
        }
        if let Some(Value::List(slots)) = fields.get(domain.values) {
            slots.mark_domain_slots();
        }
    });
}

pub(super) fn domain_slot_reclaimed() {
    count(|counters| counters.domain_slots_reclaimed += 1);
}

fn count(record: impl FnOnce(&mut RuntimeCounters)) {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| record(&mut engine.counters));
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

fn instruments() -> u8 {
    INSTRUMENTS.try_with(Cell::get).unwrap_or(0)
}

fn set_instrument(instrument: u8, on: bool) {
    let _ = INSTRUMENTS.try_with(|instruments| {
        instruments.set(if on {
            instruments.get() | instrument
        } else {
            instruments.get() & !instrument
        });
    });
}

fn acquire(tag: ReuseKey, layout: Layout) -> Option<FreeBlock> {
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

/// The one path from a node to the platform allocator: a failed allocation ends at
/// `handle_alloc_error` before anything reads the node (FD-07).
fn allocate_node<T: 'static>() -> NonNull<Node<T>> {
    let layout = Layout::new::<Node<T>>();
    // SAFETY: `layout` is the nonzero layout of `Node<T>`; null is handled
    // before the returned allocation is accessed.
    let raw = unsafe { alloc(layout) };
    NonNull::new(raw)
        .unwrap_or_else(|| handle_alloc_error(layout))
        .cast()
}

fn record_release() {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.releases += 1);
}

fn retire_node<T: 'static>(ptr: NonNull<Node<T>>, initialized: bool) {
    // SAFETY: The last owner holds the initialized header even if the payload was taken.
    unsafe { (*ptr.as_ptr()).header.charge.set(None) };
    let block = FreeBlock {
        ptr: ptr.cast(),
        layout: Layout::new::<Node<T>>(),
        drop_value: drop_value::<T>,
        initialized,
    };
    if !offer_to_frame(ReuseKey::Node(TypeId::of::<T>()), block) {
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

fn literal_root() -> MutexGuard<'static, HashMap<&'static str, Rooted>> {
    LITERALS
        .lock()
        .expect("the literal root's critical sections cannot panic")
}

/// The root of `text`: `candidate`, unless a load rooted that text first, in which case the candidate
/// is freed once the lock is released.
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
                    unsafe { &*std::ptr::from_ref((*candidate.ptr.as_ptr()).value.as_str()) };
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
            charge: Cell::new(None),
        },
        drain: super::value::drain_payload::<String>,
        reset: super::value::reset_payload::<String>,
        value: ManuallyDrop::new(text.to_owned()),
    });
    candidate
}

fn record_immortal_allocation() {
    count(|counters| counters.immortal_allocations += 1);
}

fn record_retain() {
    if !tracking() {
        return;
    }
    let _ = engine(|engine| engine.counters.retains += 1);
}

#[inline]
fn offer_to_frame(key: ReuseKey, block: FreeBlock) -> bool {
    let measured = tracking();
    engine(|engine| {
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
        if frame.put(key, block).is_ok() {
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
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::value::WzList;

    #[test]
    fn deferred_drop_releases_aliases_before_retiring_remaining_nodes() {
        let _machine = RunningMachine::new(None);
        let _task = TaskContext::new(TaskActivation::Active);
        reset_counters();
        let survivor = WzList::new(vec![Value::Int(7)]);
        let mut fields = (0..1500)
            .map(|_| Value::List(survivor.clone()))
            .collect::<Vec<_>>();
        fields.extend((0..1100).map(|index| Value::List(WzList::new(vec![Value::Int(index)]))));
        drop(Value::Tuple(Block::new(
            BLOCK_TUPLE,
            0,
            0,
            fields.into_iter(),
        )));
        assert!(survivor.is_unique());
        assert!(deferred_pending());
        crate::interp::value::drain_deferred(0);
        assert!(deferred_pending());
        crate::interp::value::drain_deferred(1);
        assert!(deferred_pending());
        while deferred_pending() {
            crate::interp::value::drain_deferred(256);
        }
        drop(survivor);
        let after = counters();
        stop_counters();
        assert_eq!(after.deferred, 0);
        assert!(after.max_deferred_batch <= 256);
        assert_eq!(after.unbudgeted_drained, 0);
    }

    #[test]
    fn arena_slots_are_reclaimed_as_the_deferred_cursor_advances() {
        const SLOTS: usize = 1100;
        let _machine = RunningMachine::new(Some(DomainLayout {
            arena: 7,
            values: 0,
        }));
        let _task = TaskContext::new(TaskActivation::Active);
        reset_counters();
        let slot = |value| Value::Enum(Block::new(BLOCK_ENUM, 8, 0, [value].into_iter()));
        let arena = |slots| {
            Value::Struct(Block::new(
                BLOCK_STRUCT,
                7,
                0,
                [Value::List(slots)].into_iter(),
            ))
        };
        let slots = WzList::new(
            (0..SLOTS)
                .map(|index| slot(Value::Int(index as i64)))
                .collect(),
        );
        let alias = slots.slice(2, 3);
        drop(arena(slots));
        assert_eq!(counters().domains_retired, 1);
        assert_eq!(counters().domain_slots_reclaimed, 0);
        drop(alias);
        assert!(counters().domain_slots_reclaimed < SLOTS as u64);
        assert!(deferred_pending());
        crate::interp::value::drain_deferred(256);
        assert!(!deferred_pending());
        assert_eq!(counters().domain_slots_reclaimed, SLOTS as u64);

        drop(arena(WzList::new(vec![slot(arena(WzList::new(vec![])))])));
        let reclaimed = counters();
        stop_counters();
        assert_eq!(reclaimed.domains_retired, 3);
        assert_eq!(reclaimed.domain_slots_reclaimed, SLOTS as u64 + 1);
        assert!(reclaimed.max_deferred_batch <= 256);
        assert_eq!(reclaimed.unbudgeted_drained, 0);
    }

    #[test]
    fn a_host_result_can_be_retried_after_partial_admission() {
        let memory = GuestMemory::new(4096);
        let task = TaskKey::ROOT;
        let child = Value::new_tuple([Value::Int(7)]);
        let result = Value::new_tuple([child.clone(), Value::str("host reply"), child.clone()]);
        let held = memory
            .reserve(task, memory.limit() as usize - block_layout(1).size())
            .unwrap();
        assert!(result.admit_host(&memory, task).is_err());
        assert_eq!(memory.live(), memory.limit());
        drop(held);
        let child_bytes = memory.live();
        result.admit_host(&memory, task).unwrap();
        let total = memory.live();
        assert!(total > child_bytes);
        result.admit_host(&memory, task).unwrap();
        assert_eq!(memory.live(), total);
        drop(result);
        assert_eq!(memory.live(), child_bytes);
        drop(child);
        assert_eq!(memory.live(), 0);
        assert_eq!(memory.peak_bytes(), memory.limit());
    }

    #[test]
    fn a_panicking_aggregate_initializer_releases_the_partial_block() {
        let memory = GuestMemory::new(block_layout(2).size() as u64);
        let task = TaskKey::ROOT;
        reset_counters();
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let fields = (0..2).map(|index| {
                if index == 0 {
                    Value::new_tuple([Value::str("already initialized")])
                } else {
                    panic!("field initializer failed");
                }
            });
            drop(Block::try_new(&memory, task, BLOCK_TUPLE, 0, 0, fields).unwrap());
        }));
        assert_eq!(memory.live(), 0);
        let make = || {
            Block::try_new(
                &memory,
                task,
                BLOCK_TUPLE,
                0,
                0,
                [Value::Int(1), Value::Int(2)].into_iter(),
            )
        };
        let block = make().unwrap();
        let alias = block.clone();
        drop(block);
        assert_eq!(make().unwrap_err().attempted, 2 * memory.limit());
        drop(alias);
        drop(make().unwrap());
        assert_eq!(memory.live(), 0);
        let after = counters();
        stop_counters();
        assert!(failure.is_err());
        assert_eq!(after.allocations, after.logical_frees);
        assert_eq!(after.releases, after.retains + after.logical_frees);
    }
}
