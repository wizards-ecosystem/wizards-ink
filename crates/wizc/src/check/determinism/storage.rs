use std::cmp::Ordering;

#[cfg(test)]
mod callable_tests;
mod canonical;
#[cfg(test)]
mod list_tests;
#[cfg(test)]
mod stack_tests;
mod trie;

use canonical::CanonicalCandidates;
use trie::{Trie, TrieRoot};

use super::*;
use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{self, Budget, RetirementPermit};

pub(super) type PathId = Option<usize>;
pub(super) type ContextId = Option<usize>;
pub(super) type ValueId = Option<usize>;
pub(super) type CallableValueId = Option<usize>;
pub(super) type EnvId = Option<usize>;
pub(super) type ReturnStackId = Option<usize>;
pub(super) type SiteStackId = Option<usize>;
pub(super) type FnStackId = Option<usize>;
pub(super) type TypeStackId = Option<usize>;
pub(super) type NominalStackId = Option<usize>;
pub(super) type MapListId = Option<usize>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ValueListEntry(ValueId);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ValueListId {
    root: TrieRoot<ValueListEntry>,
    len: u32,
}

impl ValueListId {
    pub(super) const EMPTY: Self = Self {
        root: TrieRoot::EMPTY,
        len: 0,
    };
}

impl Default for ValueListId {
    fn default() -> Self {
        Self::EMPTY
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CallableListEntry(CallableValueId);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CallableListId {
    root: TrieRoot<CallableListEntry>,
    len: u32,
}

impl CallableListId {
    pub(super) const EMPTY: Self = Self {
        root: TrieRoot::EMPTY,
        len: 0,
    };
}

impl Default for CallableListId {
    fn default() -> Self {
        Self::EMPTY
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Segment {
    pub(super) start: usize,
    pub(super) len: usize,
}

impl Segment {
    pub(super) const EMPTY: Self = Self { start: 0, len: 0 };

    pub(super) fn end(self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        self.start
            .checked_add(self.len)
            .ok_or_else(|| budget.overflow_error())
    }
}

pub(super) struct Arena<T> {
    pub(super) values: Vec<T>,
    capacity: u64,
}

pub(super) struct Stack<T: Copy> {
    values: Vec<T>,
    capacity: u64,
}

#[derive(Clone, Copy)]
struct LocalUpdate {
    slot: u32,
    value: ValueId,
    born: u64,
    order: u64,
}

pub(super) struct LocalUpdates {
    values: Vec<LocalUpdate>,
    capacity: u64,
}

impl<T: Copy> Stack<T> {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        retire::admit(budget, 2, || Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    pub(super) fn push(&mut self, budget: &dyn Budget, value: T) -> Result<(), CompilerError> {
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        budget.nodes(1)?;
        let value = retire::admit(budget, 1, || value)?;
        self.values.push(value);
        Ok(())
    }

    pub(super) fn pop(&mut self, budget: &dyn Budget) -> Result<Option<T>, CompilerError> {
        if self.values.is_empty() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        budget.work(1)?;
        budget.poll()?;
        Ok(self.values.pop())
    }

    pub(super) fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl<T: Copy> retire::Retirement for Stack<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(2)?;
        let entries = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        entries
            .checked_add(2)
            .ok_or_else(|| budget.overflow_error())
    }
}

impl LocalUpdates {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        retire::admit(budget, 2, || Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    pub(super) fn push(
        &mut self,
        budget: &dyn Budget,
        slot: u32,
        value: ValueId,
        born: u64,
    ) -> Result<(), CompilerError> {
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let order = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        budget.nodes(1)?;
        let update = retire::admit(budget, 1, || LocalUpdate {
            slot,
            value,
            born,
            order,
        })?;
        self.values.push(update);
        Ok(())
    }

    pub(super) fn canonicalize(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let count = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.sort(count, 12)?;
        budget.poll()?;
        self.values
            .sort_unstable_by_key(|update| (update.slot, update.order));

        let mut retained = 0usize;
        for index in 0..self.values.len() {
            budget.work(1)?;
            if index == 0 || self.values[index - 1].slot != self.values[index].slot {
                retained += 1;
            }
        }
        let removed = self
            .values
            .len()
            .checked_sub(retained)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(removed).map_err(|_| budget.overflow_error())?)?;
        budget.work(count)?;
        budget.poll()?;
        let mut output = 0usize;
        for index in 0..self.values.len() {
            let update = self.values[index];
            if output != 0 && self.values[output - 1].slot == update.slot {
                self.values[output - 1] = update;
            } else {
                self.values[output] = update;
                output += 1;
            }
        }
        debug_assert_eq!(output, retained);
        self.values.truncate(retained);
        Ok(())
    }

    pub(super) fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl retire::Retirement for LocalUpdates {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(2)?;
        let entries = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        entries
            .checked_add(2)
            .ok_or_else(|| budget.overflow_error())
    }
}

impl BindingBatch {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        retire::admit(budget, 2, || Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        key: u32,
        binding: Binding,
    ) -> Result<(), CompilerError> {
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        budget.nodes(1)?;
        let entry = retire::admit(budget, 1, || (key, binding))?;
        self.values.push(entry);
        Ok(())
    }

    pub(super) fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl retire::Retirement for BindingBatch {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(2)?;
        let entries = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        retire::add(budget, 2, entries)
    }
}

impl EnvMergeBuild {
    const LEFT_LOCALS: usize = 0;
    const RIGHT_LOCALS: usize = 1;
    const LEFT_CAPTURES: usize = 2;
    const RIGHT_CAPTURES: usize = 3;
    const LOCALS: usize = 4;
    const CAPTURES: usize = 5;
    const SHELL_RETIREMENT: u64 = 13;

    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(7)?;
        retire::admit(budget, Self::SHELL_RETIREMENT, || Self {
            values: std::array::from_fn(|_| Vec::new()),
            capacities: [0; 6],
        })
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        lane: usize,
        key: u32,
        binding: Binding,
    ) -> Result<(), CompilerError> {
        let required = self.values[lane]
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(
            budget,
            &mut self.values[lane],
            &mut self.capacities[lane],
            required,
        )?;
        budget.nodes(1)?;
        let entry = retire::admit(budget, 1, || (key, binding))?;
        self.values[lane].push(entry);
        Ok(())
    }

    fn lane(&self, lane: usize) -> &[(u32, Binding)] {
        &self.values[lane]
    }

    fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl retire::Retirement for EnvMergeBuild {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(Self::SHELL_RETIREMENT)?;
        let entries = self.values.iter().try_fold(0usize, |total, values| {
            total
                .checked_add(values.len())
                .ok_or_else(|| budget.overflow_error())
        })?;
        let entries = u64::try_from(entries).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        retire::add(budget, Self::SHELL_RETIREMENT, entries)
    }
}

impl<T> Arena<T> {
    pub(super) fn new() -> Self {
        Self {
            values: Vec::new(),
            capacity: 0,
        }
    }

    pub(super) fn prepare_slot(&mut self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        budget.work(1)?;
        let index = self.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        Ok(index)
    }

    pub(super) fn push_shallow(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> T,
    ) -> Result<usize, CompilerError> {
        let index = self.prepare_slot(budget)?;
        budget.nodes(1)?;
        let value = retire::admit(budget, 1, make)?;
        debug_assert_eq!(self.values.len(), index);
        self.values.push(value);
        Ok(index)
    }

    pub(super) fn push_tail_segment(
        &mut self,
        budget: &dyn Budget,
        segment: &mut Segment,
        make: impl FnOnce() -> T,
    ) -> Result<(), CompilerError> {
        let end = segment.end(budget)?;
        if end != self.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let next_len = segment
            .len
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let index = self.push_shallow(budget, make)?;
        debug_assert_eq!(index, end);
        segment.len = next_len;
        Ok(())
    }

    pub(super) fn pop_shallow(&mut self, budget: &dyn Budget) -> Result<Option<T>, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(self.values.pop())
    }

    pub(super) fn segment_from(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        let len = self
            .values
            .len()
            .checked_sub(start)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Segment { start, len })
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum IndexKey<'a> {
    Any,
    Int(crate::numeric::Exact),
    Bool(bool),
    Str(&'a str),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Projection<'a> {
    Field(u32),
    Variant(u32),
    Element(IndexKey<'a>),
    MapKey(IndexKey<'a>),
    TaskResult,
}

#[derive(Clone, Copy)]
pub(super) enum AggregateKind {
    Fields,
    Elements,
}

#[derive(Clone, Copy, Debug)]
struct PathNode<'a> {
    head: Projection<'a>,
    tail: PathId,
}

#[derive(Clone, Copy, Debug)]
struct ContextNode {
    parent: ContextId,
    site: Site,
    len: usize,
    anchor: Site,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum ChannelId {
    Created { site: Site, context: ContextId },
    External { site: Site, path: PathId },
}

#[derive(Clone, Copy)]
struct KnownChannel {
    path: PathId,
    id: ChannelId,
}

#[derive(Clone, Copy)]
struct ValueRecord {
    known: Segment,
    unknown: Segment,
}

#[must_use]
pub(super) struct ValueBuild {
    known: Segment,
    unknown: Segment,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CallableTarget {
    Named(FnId),
    Builtin(BuiltinId),
    Closure {
        module: ModuleId,
        expr: ExprId,
        captures: CaptureSnapshot,
    },
}

#[derive(Clone, Copy)]
struct CallableRecord {
    targets: Segment,
    unknown: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding {
    value: ValueId,
    callable: CallableValueId,
    born: Option<u64>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct CaptureSnapshot {
    root: TrieRoot<Binding>,
    len: u32,
}

#[derive(Clone, Copy)]
struct EnvRecord {
    locals: TrieRoot<Binding>,
    captures: CaptureSnapshot,
}

struct PreparedEnv {
    index: usize,
    capacity: u64,
    permit: RetirementPermit,
}

struct PreparedCallable {
    target_index: usize,
    callable_index: usize,
    target_capacity: u64,
    callable_capacity: u64,
    permit: RetirementPermit,
}

pub(super) struct BindingBatch {
    values: Vec<(u32, Binding)>,
    capacity: u64,
}

struct EnvMergeBuild {
    values: [Vec<(u32, Binding)>; 6],
    capacities: [u64; 6],
}

#[derive(Clone, Copy)]
struct ReturnFrame {
    values: ValueListId,
    parent: ReturnStackId,
}

#[derive(Clone, Copy)]
struct SiteStackNode {
    site: Site,
    parent: SiteStackId,
}

#[derive(Clone, Copy)]
struct FnStackNode {
    parent: FnStackId,
    members: TrieRoot<()>,
}

#[derive(Clone, Copy)]
struct TypeStackNode {
    args: Segment,
    parent: TypeStackId,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CleanupNominal {
    Struct(u32),
    Enum(u32),
}

#[derive(Clone, Copy)]
struct NominalStackNode {
    structs: TrieRoot<()>,
    enums: TrieRoot<()>,
}

#[derive(Clone, Copy)]
pub(super) struct ChannelFormula {
    pub(super) always: bool,
    pub(super) params: Segment,
}

#[derive(Clone, Copy)]
pub(super) struct CleanupLeaf<'a> {
    pub(super) close: FnId,
    pub(super) path: PathId,
    pub(super) ty: TypeRef<'a>,
    pub(super) imprecise: bool,
}

#[derive(Clone, Copy)]
struct ReachEdge {
    caller: usize,
    callee: FnId,
}

#[derive(Clone, Copy)]
struct ReachStep {
    module: ModuleId,
    expr: ExprId,
}

#[derive(Clone, Copy)]
struct MapEntry<'a> {
    key: IndexKey<'a>,
    ty: Option<TypeRef<'a>>,
    value: ValueId,
    parent: MapListId,
}

#[derive(Clone, Copy)]
pub(super) struct DriverFact {
    pub(super) owner: Owner,
    pub(super) operation: Site,
}

#[derive(Clone, Copy)]
pub(super) struct ChannelFact {
    pub(super) channel: ChannelId,
    pub(super) owner: Owner,
    pub(super) operation: Site,
    pub(super) send: bool,
}

/// A channel the scope sent a value into whose cleanup exercises authority,
/// or one it drained to `None`.
#[derive(Clone, Copy)]
pub(super) enum RetirementFact {
    Sent {
        channel: ChannelId,
        close: FnId,
        operation: Site,
    },
    Drained(ChannelId),
    Abandoned {
        close: FnId,
        operation: Site,
        cancelled: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UnknownKind {
    Channel,
    Call,
    Cleanup,
}

#[derive(Clone, Copy)]
pub(super) struct UnknownFact {
    pub(super) kind: UnknownKind,
    pub(super) site: Site,
}

#[derive(Clone, Copy)]
pub(super) enum TypeRef<'a> {
    Borrowed(&'a Ty),
    Stored(usize),
}

pub(super) struct Workspace<'a> {
    paths: Arena<PathNode<'a>>,
    contexts: Arena<ContextNode>,
    known_channels: Arena<KnownChannel>,
    unknown_paths: Arena<PathId>,
    values: Arena<ValueRecord>,
    callable_targets: Arena<CallableTarget>,
    callables: Arena<CallableRecord>,
    bindings: Trie<Binding>,
    envs: Arena<EnvRecord>,
    value_lists: Trie<ValueListEntry>,
    return_frames: Arena<ReturnFrame>,
    callable_lists: Trie<CallableListEntry>,
    site_stacks: Arena<SiteStackNode>,
    fn_stacks: Arena<FnStackNode>,
    memberships: Trie<()>,
    type_stacks: Arena<TypeStackNode>,
    nominal_stacks: Arena<NominalStackNode>,
    pub(super) types: Arena<Ty>,
    formula_params: Arena<u32>,
    formulas: Arena<ChannelFormula>,
    pub(super) struct_shapes: Arena<usize>,
    pub(super) enum_shapes: Arena<usize>,
    cleanup_leaves: Arena<CleanupLeaf<'a>>,
    reaches: Arena<bool>,
    reach_edges: Arena<ReachEdge>,
    reach_pending: Arena<ReachStep>,
    map_entries: Arena<MapEntry<'a>>,
    driver_facts: Arena<DriverFact>,
    channel_facts: Arena<ChannelFact>,
    retirement_facts: Arena<RetirementFact>,
    unknown_facts: Arena<UnknownFact>,
    diagnostic_log: Arena<ModuleId>,
    unknown_value: ValueId,
    unknown_callable: CallableValueId,
}

const WORKSPACE_ARENAS: u64 = 28;
const WORKSPACE_SHELL_RETIREMENT: u64 = 1 + 2 * WORKSPACE_ARENAS;
const TRIE_CARRIERS: u64 = 8;
pub(super) const EMPTY_WORKSPACE_RETIREMENT: u64 = WORKSPACE_SHELL_RETIREMENT + 16;

impl<'a> Workspace<'a> {
    #[cfg(test)]
    pub(super) fn local_binding_count(&self) -> usize {
        self.bindings.leaf_count()
    }

    #[cfg(test)]
    pub(super) fn env_count(&self) -> usize {
        self.envs.values.len()
    }

    #[cfg(test)]
    pub(super) fn value_count(&self) -> usize {
        self.values.values.len()
    }

    #[cfg(test)]
    fn value_list_entry_count(&self) -> usize {
        self.value_lists.leaf_count()
    }

    #[cfg(test)]
    fn callable_list_entry_count(&self) -> usize {
        self.callable_lists.leaf_count()
    }

    #[cfg(test)]
    pub(super) fn env_capacities(&self) -> (u64, u64, u64) {
        let (branches, leaves) = self.bindings.logical_capacities();
        (branches, leaves, self.envs.capacity)
    }

    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1 + WORKSPACE_ARENAS + TRIE_CARRIERS)?;
        retire::admit(budget, EMPTY_WORKSPACE_RETIREMENT, || Self {
            paths: Arena::new(),
            contexts: Arena::new(),
            known_channels: Arena::new(),
            unknown_paths: Arena::new(),
            values: Arena::new(),
            callable_targets: Arena::new(),
            callables: Arena::new(),
            bindings: Trie::new(),
            envs: Arena::new(),
            value_lists: Trie::new(),
            return_frames: Arena::new(),
            callable_lists: Trie::new(),
            site_stacks: Arena::new(),
            fn_stacks: Arena::new(),
            memberships: Trie::new(),
            type_stacks: Arena::new(),
            nominal_stacks: Arena::new(),
            types: Arena::new(),
            formula_params: Arena::new(),
            formulas: Arena::new(),
            struct_shapes: Arena::new(),
            enum_shapes: Arena::new(),
            cleanup_leaves: Arena::new(),
            reaches: Arena::new(),
            reach_edges: Arena::new(),
            reach_pending: Arena::new(),
            map_entries: Arena::new(),
            driver_facts: Arena::new(),
            channel_facts: Arena::new(),
            retirement_facts: Arena::new(),
            unknown_facts: Arena::new(),
            diagnostic_log: Arena::new(),
            unknown_value: None,
            unknown_callable: None,
        })
    }

    pub(super) fn text_cmp(
        &self,
        budget: &dyn Budget,
        left: &str,
        right: &str,
    ) -> Result<Ordering, CompilerError> {
        let common = left.len().min(right.len());
        for index in 0..common {
            budget.work(2)?;
            match left.as_bytes()[index].cmp(&right.as_bytes()[index]) {
                Ordering::Equal => {}
                ordering => return Ok(ordering),
            }
        }
        budget.work(1)?;
        Ok(left.len().cmp(&right.len()))
    }

    fn index_cmp(
        &self,
        budget: &dyn Budget,
        left: IndexKey<'a>,
        right: IndexKey<'a>,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        let rank = |key: IndexKey<'_>| match key {
            IndexKey::Any => 0,
            IndexKey::Int(_) => 1,
            IndexKey::Bool(_) => 2,
            IndexKey::Str(_) => 3,
        };
        let ordering = rank(left).cmp(&rank(right));
        if ordering != Ordering::Equal {
            return Ok(ordering);
        }
        match (left, right) {
            (IndexKey::Any, IndexKey::Any) => Ok(Ordering::Equal),
            (IndexKey::Int(left), IndexKey::Int(right)) => {
                budget.work(1)?;
                Ok(left.cmp(&right))
            }
            (IndexKey::Bool(left), IndexKey::Bool(right)) => {
                budget.work(1)?;
                Ok(left.cmp(&right))
            }
            (IndexKey::Str(left), IndexKey::Str(right)) => self.text_cmp(budget, left, right),
            _ => unreachable!("equal index-key ranks have equal variants"),
        }
    }

    fn projection_cmp(
        &self,
        budget: &dyn Budget,
        left: Projection<'a>,
        right: Projection<'a>,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        let rank = |projection: Projection<'_>| match projection {
            Projection::Field(_) => 0,
            Projection::Variant(_) => 1,
            Projection::Element(_) => 2,
            Projection::MapKey(_) => 3,
            Projection::TaskResult => 4,
        };
        let ordering = rank(left).cmp(&rank(right));
        if ordering != Ordering::Equal {
            return Ok(ordering);
        }
        match (left, right) {
            (Projection::Field(left), Projection::Field(right))
            | (Projection::Variant(left), Projection::Variant(right)) => {
                budget.work(1)?;
                Ok(left.cmp(&right))
            }
            (Projection::Element(left), Projection::Element(right))
            | (Projection::MapKey(left), Projection::MapKey(right)) => {
                self.index_cmp(budget, left, right)
            }
            (Projection::TaskResult, Projection::TaskResult) => Ok(Ordering::Equal),
            _ => unreachable!("equal projection ranks have equal variants"),
        }
    }

    pub(super) fn path_prepend(
        &mut self,
        budget: &dyn Budget,
        head: Projection<'a>,
        tail: PathId,
    ) -> Result<PathId, CompilerError> {
        self.paths
            .push_shallow(budget, || PathNode { head, tail })
            .map(Some)
    }

    pub(super) fn path_first(&self, path: PathId) -> Option<Projection<'a>> {
        path.map(|id| self.paths.values[id].head)
    }

    pub(super) fn path_crosses_task(
        &self,
        budget: &dyn Budget,
        mut path: PathId,
    ) -> Result<bool, CompilerError> {
        while let Some(id) = path {
            budget.work(1)?;
            let node = self.paths.values[id];
            if matches!(node.head, Projection::TaskResult) {
                return Ok(true);
            }
            path = node.tail;
        }
        Ok(false)
    }

    pub(super) fn path_tail(&self, path: PathId) -> PathId {
        path.and_then(|id| self.paths.values[id].tail)
    }

    fn path_concat(
        &mut self,
        budget: &dyn Budget,
        prefix: PathId,
        mut suffix: PathId,
    ) -> Result<PathId, CompilerError> {
        let mut projections = Stack::new(budget)?;
        let result = (|| {
            let mut path = prefix;
            while let Some(id) = path {
                budget.work(1)?;
                let node = self.paths.values[id];
                projections.push(budget, node.head)?;
                path = node.tail;
            }
            while let Some(projection) = projections.pop(budget)? {
                suffix = self.path_prepend(budget, projection, suffix)?;
            }
            budget.poll()?;
            Ok(suffix)
        })();
        projections.finish(budget, result)
    }

    pub(super) fn path_cmp(
        &self,
        budget: &dyn Budget,
        mut left: PathId,
        mut right: PathId,
    ) -> Result<Ordering, CompilerError> {
        loop {
            budget.work(1)?;
            match (left, right) {
                (None, None) => return Ok(Ordering::Equal),
                (None, Some(_)) => return Ok(Ordering::Less),
                (Some(_), None) => return Ok(Ordering::Greater),
                (Some(left_id), Some(right_id)) => {
                    let left_node = self.paths.values[left_id];
                    let right_node = self.paths.values[right_id];
                    let ordering = self.projection_cmp(budget, left_node.head, right_node.head)?;
                    if ordering != Ordering::Equal {
                        return Ok(ordering);
                    }
                    left = left_node.tail;
                    right = right_node.tail;
                }
            }
        }
    }

    pub(super) fn path_starts_with(
        &self,
        budget: &dyn Budget,
        mut path: PathId,
        mut prefix: PathId,
    ) -> Result<bool, CompilerError> {
        while let Some(prefix_id) = prefix {
            budget.work(1)?;
            let Some(path_id) = path else {
                return Ok(false);
            };
            let path_node = self.paths.values[path_id];
            let prefix_node = self.paths.values[prefix_id];
            if self.projection_cmp(budget, path_node.head, prefix_node.head)? != Ordering::Equal {
                return Ok(false);
            }
            path = path_node.tail;
            prefix = prefix_node.tail;
        }
        Ok(true)
    }

    pub(super) fn context_push(
        &mut self,
        budget: &dyn Budget,
        parent: ContextId,
        site: Site,
    ) -> Result<ContextId, CompilerError> {
        let (len, anchor) = match parent {
            Some(parent) => {
                let node = self.contexts.values[parent];
                (
                    node.len
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?,
                    node.anchor,
                )
            }
            None => (1, site),
        };
        self.contexts
            .push_shallow(budget, || ContextNode {
                parent,
                site,
                len,
                anchor,
            })
            .map(Some)
    }

    pub(super) fn context_parent(&self, context: ContextId) -> ContextId {
        context.and_then(|id| self.contexts.values[id].parent)
    }

    pub(super) fn context_anchor(&self, context: ContextId) -> Option<Site> {
        context.map(|id| self.contexts.values[id].anchor)
    }

    fn context_cmp(
        &self,
        budget: &dyn Budget,
        mut left: ContextId,
        mut right: ContextId,
    ) -> Result<Ordering, CompilerError> {
        let left_len = left.map(|id| self.contexts.values[id].len).unwrap_or(0);
        let right_len = right.map(|id| self.contexts.values[id].len).unwrap_or(0);
        let mut left_depth = left_len;
        let mut right_depth = right_len;
        while left_depth > right_depth {
            budget.work(1)?;
            left = self.contexts.values[left.expect("left context depth")].parent;
            left_depth -= 1;
        }
        while right_depth > left_depth {
            budget.work(1)?;
            right = self.contexts.values[right.expect("right context depth")].parent;
            right_depth -= 1;
        }
        let mut ordering = Ordering::Equal;
        while let (Some(left_id), Some(right_id)) = (left, right) {
            budget.work(1)?;
            let left_node = self.contexts.values[left_id];
            let right_node = self.contexts.values[right_id];
            let compared = left_node.site.cmp(&right_node.site);
            if compared != Ordering::Equal {
                ordering = compared;
            }
            left = left_node.parent;
            right = right_node.parent;
        }
        budget.work(1)?;
        budget.poll()?;
        if ordering == Ordering::Equal {
            Ok(left_len.cmp(&right_len))
        } else {
            Ok(ordering)
        }
    }

    pub(super) fn channel_cmp(
        &self,
        budget: &dyn Budget,
        left: ChannelId,
        right: ChannelId,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        match (left, right) {
            (
                ChannelId::Created {
                    site: left_site,
                    context: left_context,
                },
                ChannelId::Created {
                    site: right_site,
                    context: right_context,
                },
            ) => match left_site.cmp(&right_site) {
                Ordering::Equal => self.context_cmp(budget, left_context, right_context),
                ordering => Ok(ordering),
            },
            (ChannelId::Created { .. }, ChannelId::External { .. }) => Ok(Ordering::Less),
            (ChannelId::External { .. }, ChannelId::Created { .. }) => Ok(Ordering::Greater),
            (
                ChannelId::External {
                    site: left_site,
                    path: left_path,
                },
                ChannelId::External {
                    site: right_site,
                    path: right_path,
                },
            ) => match left_site.cmp(&right_site) {
                Ordering::Equal => self.path_cmp(budget, left_path, right_path),
                ordering => Ok(ordering),
            },
        }
    }

    fn known_cmp(
        &self,
        budget: &dyn Budget,
        left: KnownChannel,
        right: KnownChannel,
    ) -> Result<Ordering, CompilerError> {
        match self.path_cmp(budget, left.path, right.path)? {
            Ordering::Equal => self.channel_cmp(budget, left.id, right.id),
            ordering => Ok(ordering),
        }
    }

    pub(super) fn begin_value(&self) -> ValueBuild {
        ValueBuild {
            known: Segment {
                start: self.known_channels.values.len(),
                len: 0,
            },
            unknown: Segment {
                start: self.unknown_paths.values.len(),
                len: 0,
            },
        }
    }

    fn append_built_known(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        channel: KnownChannel,
    ) -> Result<(), CompilerError> {
        self.known_channels
            .push_tail_segment(budget, &mut value.known, || channel)
    }

    fn append_built_unknown(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        path: PathId,
    ) -> Result<(), CompilerError> {
        self.unknown_paths
            .push_tail_segment(budget, &mut value.unknown, || path)
    }

    fn push_built_known(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        channel: KnownChannel,
    ) -> Result<(), CompilerError> {
        let end = value.known.end(budget)?;
        if end != self.known_channels.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        if value.known.len != 0 {
            let previous = self.known_channels.values[end - 1];
            match self.known_cmp(budget, previous, channel)? {
                Ordering::Less => {}
                Ordering::Equal => {
                    budget.poll()?;
                    return Ok(());
                }
                Ordering::Greater => {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
        }
        self.append_built_known(budget, value, channel)
    }

    pub(super) fn value_push_external(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        site: Site,
        path: PathId,
    ) -> Result<(), CompilerError> {
        self.push_built_known(
            budget,
            value,
            KnownChannel {
                path,
                id: ChannelId::External { site, path },
            },
        )
    }

    pub(super) fn value_push_unknown_path(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        path: PathId,
    ) -> Result<(), CompilerError> {
        let end = value.unknown.end(budget)?;
        if end != self.unknown_paths.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        if value.unknown.len != 0 {
            let previous = self.unknown_paths.values[end - 1];
            match self.path_cmp(budget, previous, path)? {
                Ordering::Less => {}
                Ordering::Equal => {
                    budget.poll()?;
                    return Ok(());
                }
                Ordering::Greater => {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
        }
        self.append_built_unknown(budget, value, path)
    }

    pub(super) fn finish_value_build(
        &mut self,
        budget: &dyn Budget,
        value: ValueBuild,
    ) -> Result<ValueId, CompilerError> {
        self.finish_value(budget, value.known, value.unknown)
    }

    fn finish_value(
        &mut self,
        budget: &dyn Budget,
        known: Segment,
        unknown: Segment,
    ) -> Result<ValueId, CompilerError> {
        if known.end(budget)? != self.known_channels.values.len()
            || unknown.end(budget)? != self.unknown_paths.values.len()
        {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        if known.len == 0 && unknown.len == 0 {
            return Ok(None);
        }
        self.values
            .push_shallow(budget, || ValueRecord { known, unknown })
            .map(Some)
    }

    fn value_record(&self, value: ValueId) -> Option<ValueRecord> {
        value.map(|id| self.values.values[id])
    }

    fn known_slice(&self, segment: Segment) -> &[KnownChannel] {
        &self.known_channels.values[segment.start..segment.start + segment.len]
    }

    fn unknown_slice(&self, segment: Segment) -> &[PathId] {
        &self.unknown_paths.values[segment.start..segment.start + segment.len]
    }

    pub(super) fn value_created(
        &mut self,
        budget: &dyn Budget,
        site: Site,
        context: ContextId,
    ) -> Result<ValueId, CompilerError> {
        let mut value = self.begin_value();
        self.append_built_known(
            budget,
            &mut value,
            KnownChannel {
                path: None,
                id: ChannelId::Created { site, context },
            },
        )?;
        self.finish_value_build(budget, value)
    }

    pub(super) fn value_unknown(&mut self, budget: &dyn Budget) -> Result<ValueId, CompilerError> {
        if self.unknown_value.is_some() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(self.unknown_value);
        }
        let mut value = self.begin_value();
        self.append_built_unknown(budget, &mut value, None)?;
        let value = self.finish_value_build(budget, value)?;
        self.unknown_value = value;
        Ok(value)
    }

    #[cfg(test)]
    pub(super) fn value_with_unknown_path(
        &mut self,
        budget: &dyn Budget,
        path: PathId,
    ) -> Result<ValueId, CompilerError> {
        let mut value = self.begin_value();
        self.append_built_unknown(budget, &mut value, path)?;
        self.finish_value_build(budget, value)
    }

    pub(super) fn value_merge(
        &mut self,
        budget: &dyn Budget,
        left: ValueId,
        right: ValueId,
    ) -> Result<ValueId, CompilerError> {
        if left == right {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left);
        }
        if left.is_none() || right.is_none() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left.or(right));
        }
        let left = self.value_record(left).expect("present left value record");
        let right = self
            .value_record(right)
            .expect("present right value record");
        let mut value = self.begin_value();
        let mut left_at = 0usize;
        let mut right_at = 0usize;
        while left_at < left.known.len || right_at < right.known.len {
            budget.work(1)?;
            let candidate = match (
                (left_at < left.known.len)
                    .then(|| self.known_channels.values[left.known.start + left_at]),
                (right_at < right.known.len)
                    .then(|| self.known_channels.values[right.known.start + right_at]),
            ) {
                (Some(left), Some(right)) => match self.known_cmp(budget, left, right)? {
                    Ordering::Less => {
                        left_at += 1;
                        left
                    }
                    Ordering::Equal => {
                        left_at += 1;
                        right_at += 1;
                        left
                    }
                    Ordering::Greater => {
                        right_at += 1;
                        right
                    }
                },
                (Some(left), None) => {
                    left_at += 1;
                    left
                }
                (None, Some(right)) => {
                    right_at += 1;
                    right
                }
                (None, None) => unreachable!("an unfinished known-value merge"),
            };
            self.append_built_known(budget, &mut value, candidate)?;
        }
        left_at = 0;
        right_at = 0;
        while left_at < left.unknown.len || right_at < right.unknown.len {
            budget.work(1)?;
            let candidate = match (
                (left_at < left.unknown.len)
                    .then(|| self.unknown_paths.values[left.unknown.start + left_at]),
                (right_at < right.unknown.len)
                    .then(|| self.unknown_paths.values[right.unknown.start + right_at]),
            ) {
                (Some(left), Some(right)) => match self.path_cmp(budget, left, right)? {
                    Ordering::Less => {
                        left_at += 1;
                        left
                    }
                    Ordering::Equal => {
                        left_at += 1;
                        right_at += 1;
                        left
                    }
                    Ordering::Greater => {
                        right_at += 1;
                        right
                    }
                },
                (Some(left), None) => {
                    left_at += 1;
                    left
                }
                (None, Some(right)) => {
                    right_at += 1;
                    right
                }
                (None, None) => unreachable!("an unfinished unknown-value merge"),
            };
            self.append_built_unknown(budget, &mut value, candidate)?;
        }
        self.finish_value_build(budget, value)
    }

    pub(super) fn value_prefixed(
        &mut self,
        budget: &dyn Budget,
        value: ValueId,
        projection: Projection<'a>,
    ) -> Result<ValueId, CompilerError> {
        let Some(record) = self.value_record(value) else {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        };
        let mut prefixed = self.begin_value();
        for index in 0..record.known.len {
            budget.work(1)?;
            let mut entry = self.known_channels.values[record.known.start + index];
            entry.path = self.path_prepend(budget, projection, entry.path)?;
            self.append_built_known(budget, &mut prefixed, entry)?;
        }
        for index in 0..record.unknown.len {
            budget.work(1)?;
            let path = self.unknown_paths.values[record.unknown.start + index];
            let path = self.path_prepend(budget, projection, path)?;
            self.append_built_unknown(budget, &mut prefixed, path)?;
        }
        self.finish_value_build(budget, prefixed)
    }

    fn projections_overlap(
        &self,
        budget: &dyn Budget,
        left: Projection<'a>,
        right: Projection<'a>,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        match (left, right) {
            (Projection::Field(left), Projection::Field(right))
            | (Projection::Variant(left), Projection::Variant(right)) => Ok(left == right),
            (Projection::Element(left), Projection::Element(right))
            | (Projection::MapKey(left), Projection::MapKey(right)) => {
                if matches!(left, IndexKey::Any) || matches!(right, IndexKey::Any) {
                    Ok(true)
                } else {
                    Ok(self.index_cmp(budget, left, right)? == Ordering::Equal)
                }
            }
            (Projection::TaskResult, Projection::TaskResult) => Ok(true),
            _ => Ok(false),
        }
    }

    fn known_projection_bound(
        &self,
        budget: &dyn Budget,
        segment: Segment,
        projection: Projection<'a>,
        upper: bool,
    ) -> Result<usize, CompilerError> {
        let mut low = 0usize;
        let mut high = segment.len;
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            let entry = self.known_channels.values[segment.start + middle];
            let ordering = match self.path_first(entry.path) {
                Some(first) => self.projection_cmp(budget, first, projection)?,
                None => Ordering::Less,
            };
            if ordering == Ordering::Less || (upper && ordering == Ordering::Equal) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        budget.poll()?;
        Ok(low)
    }

    fn unknown_projection_bound(
        &self,
        budget: &dyn Budget,
        segment: Segment,
        projection: Projection<'a>,
        upper: bool,
    ) -> Result<usize, CompilerError> {
        let mut low = 0usize;
        let mut high = segment.len;
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            let path = self.unknown_paths.values[segment.start + middle];
            let ordering = match self.path_first(path) {
                Some(first) => self.projection_cmp(budget, first, projection)?,
                None => Ordering::Less,
            };
            if ordering == Ordering::Less || (upper && ordering == Ordering::Equal) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        budget.poll()?;
        Ok(low)
    }

    fn value_projected_exact(
        &mut self,
        budget: &dyn Budget,
        record: ValueRecord,
        projection: Projection<'a>,
    ) -> Result<ValueId, CompilerError> {
        let known_start = self.known_projection_bound(budget, record.known, projection, false)?;
        let known_end = self.known_projection_bound(budget, record.known, projection, true)?;
        let unknown_start =
            self.unknown_projection_bound(budget, record.unknown, projection, false)?;
        let unknown_end =
            self.unknown_projection_bound(budget, record.unknown, projection, true)?;
        let mut projected = self.begin_value();
        for index in known_start..known_end {
            budget.work(1)?;
            let mut entry = self.known_channels.values[record.known.start + index];
            entry.path = self.path_tail(entry.path);
            self.append_built_known(budget, &mut projected, entry)?;
        }
        let direct_unknown =
            record.unknown.len != 0 && self.unknown_paths.values[record.unknown.start].is_none();
        if direct_unknown {
            self.append_built_unknown(budget, &mut projected, None)?;
        }
        for index in unknown_start..unknown_end {
            budget.work(1)?;
            let path = self.path_tail(self.unknown_paths.values[record.unknown.start + index]);
            if direct_unknown && path.is_none() {
                continue;
            }
            self.append_built_unknown(budget, &mut projected, path)?;
        }
        self.finish_value_build(budget, projected)
    }

    pub(super) fn value_projected(
        &mut self,
        budget: &dyn Budget,
        value: ValueId,
        projection: Projection<'a>,
    ) -> Result<ValueId, CompilerError> {
        let Some(record) = self.value_record(value) else {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        };
        if matches!(
            projection,
            Projection::Field(_) | Projection::Variant(_) | Projection::TaskResult
        ) {
            return self.value_projected_exact(budget, record, projection);
        }
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = (|| {
            for index in 0..record.known.len {
                budget.work(1)?;
                let mut entry = self.known_channels.values[record.known.start + index];
                let Some(first) = self.path_first(entry.path) else {
                    continue;
                };
                if self.projections_overlap(budget, first, projection)? {
                    entry.path = self.path_tail(entry.path);
                    known.push(budget, entry)?;
                }
            }
            for index in 0..record.unknown.len {
                budget.work(1)?;
                let path = self.unknown_paths.values[record.unknown.start + index];
                match self.path_first(path) {
                    None => unknown.push(budget, None)?,
                    Some(first) if self.projections_overlap(budget, first, projection)? => {
                        unknown.push(budget, self.path_tail(path))?;
                    }
                    Some(_) => {}
                }
            }
            self.publish_value_candidates(budget, &mut known, &mut unknown)
        })();
        match result {
            Ok(value) => {
                drop(unknown);
                drop(known);
                Ok(value)
            }
            Err(error) => {
                let result = unknown.finish(budget, Err(error));
                known.finish(budget, result)
            }
        }
    }

    fn publish_value_candidates(
        &mut self,
        budget: &dyn Budget,
        known: &mut CanonicalCandidates<KnownChannel>,
        unknown: &mut CanonicalCandidates<PathId>,
    ) -> Result<ValueId, CompilerError> {
        known.sort_by(budget, |left, right| self.known_cmp(budget, left, right))?;
        unknown.sort_by(budget, |left, right| self.path_cmp(budget, left, right))?;
        known.dedup_by(budget, |left, right| {
            Ok(self.known_cmp(budget, left, right)? == Ordering::Equal)
        })?;
        unknown.dedup_by(budget, |left, right| {
            Ok(self.path_cmp(budget, left, right)? == Ordering::Equal)
        })?;

        let retirement = retire::add(
            budget,
            known.retirement_work_in(budget)?,
            unknown.retirement_work_in(budget)?,
        )?;
        let count = known
            .len()
            .checked_add(unknown.len())
            .ok_or_else(|| budget.overflow_error())?;
        if count == 0 {
            budget.work(retirement)?;
            budget.poll()?;
            return Ok(None);
        }

        let known_start = self.known_channels.values.len();
        let known_required = known_start
            .checked_add(known.len())
            .ok_or_else(|| budget.overflow_error())?;
        let mut known_capacity = self.known_channels.capacity;
        if known.len() != 0 {
            materialize::reserve_vec(
                budget,
                &mut self.known_channels.values,
                &mut known_capacity,
                known_required,
            )?;
        }
        let unknown_start = self.unknown_paths.values.len();
        let unknown_required = unknown_start
            .checked_add(unknown.len())
            .ok_or_else(|| budget.overflow_error())?;
        let mut unknown_capacity = self.unknown_paths.capacity;
        if unknown.len() != 0 {
            materialize::reserve_vec(
                budget,
                &mut self.unknown_paths.values,
                &mut unknown_capacity,
                unknown_required,
            )?;
        }
        let value_index = self.values.values.len();
        let value_required = value_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut value_capacity = self.values.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.values.values,
            &mut value_capacity,
            value_required,
        )?;

        let nodes = count
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let nodes = u64::try_from(nodes).map_err(|_| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.work(retirement)?;
        budget.poll()?;

        let record = ValueRecord {
            known: Segment {
                start: known_start,
                len: known.len(),
            },
            unknown: Segment {
                start: unknown_start,
                len: unknown.len(),
            },
        };
        permit
            .create(|| {
                for index in 0..known.len() {
                    self.known_channels
                        .values
                        .push(known.get(index).expect("prepared known candidate"));
                }
                for index in 0..unknown.len() {
                    self.unknown_paths
                        .values
                        .push(unknown.get(index).expect("prepared unknown candidate"));
                }
                self.known_channels.capacity = known_capacity;
                self.unknown_paths.capacity = unknown_capacity;
                self.values.capacity = value_capacity;
                self.values.values.push(record);
            })
            .into_inner();
        Ok(Some(value_index))
    }

    pub(super) fn value_join_list(
        &mut self,
        budget: &dyn Budget,
        values: ValueListId,
    ) -> Result<ValueId, CompilerError> {
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = (|| {
            for index in 0..self.value_list_len(values) {
                budget.work(1)?;
                let value = self
                    .value_list_get(budget, values, index)?
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                if let Some(record) = self.value_record(value) {
                    for index in 0..record.known.len {
                        budget.work(1)?;
                        known.push(
                            budget,
                            self.known_channels.values[record.known.start + index],
                        )?;
                    }
                    for index in 0..record.unknown.len {
                        budget.work(1)?;
                        unknown.push(
                            budget,
                            self.unknown_paths.values[record.unknown.start + index],
                        )?;
                    }
                }
            }
            self.publish_value_candidates(budget, &mut known, &mut unknown)
        })();
        match result {
            Ok(value) => {
                drop(unknown);
                drop(known);
                Ok(value)
            }
            Err(error) => {
                let result = unknown.finish(budget, Err(error));
                known.finish(budget, result)
            }
        }
    }

    pub(super) fn value_projected_path(
        &mut self,
        budget: &dyn Budget,
        mut value: ValueId,
        mut path: PathId,
    ) -> Result<ValueId, CompilerError> {
        while let Some(path_id) = path {
            budget.work(1)?;
            let node = self.paths.values[path_id];
            value = self.value_projected(budget, value, node.head)?;
            path = node.tail;
        }
        budget.poll()?;
        Ok(value)
    }

    fn path_precise(&self, budget: &dyn Budget, mut path: PathId) -> Result<bool, CompilerError> {
        while let Some(id) = path {
            budget.work(1)?;
            let node = self.paths.values[id];
            if matches!(
                node.head,
                Projection::Element(IndexKey::Any) | Projection::MapKey(IndexKey::Any)
            ) {
                return Ok(false);
            }
            path = node.tail;
        }
        Ok(true)
    }

    pub(super) fn value_replace(
        &mut self,
        budget: &dyn Budget,
        base: ValueId,
        path: PathId,
        replacement: ValueId,
    ) -> Result<ValueId, CompilerError> {
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = (|| {
            let precise = self.path_precise(budget, path)?;
            if let Some(record) = self.value_record(base) {
                for index in 0..record.known.len {
                    budget.work(1)?;
                    let entry = self.known_channels.values[record.known.start + index];
                    if !precise || !self.path_starts_with(budget, entry.path, path)? {
                        known.push(budget, entry)?;
                    }
                }
                for index in 0..record.unknown.len {
                    budget.work(1)?;
                    let candidate = self.unknown_paths.values[record.unknown.start + index];
                    if !precise || !self.path_starts_with(budget, candidate, path)? {
                        unknown.push(budget, candidate)?;
                    }
                }
            }
            if let Some(record) = self.value_record(replacement) {
                for index in 0..record.known.len {
                    budget.work(1)?;
                    let mut entry = self.known_channels.values[record.known.start + index];
                    entry.path = self.path_concat(budget, path, entry.path)?;
                    known.push(budget, entry)?;
                }
                for index in 0..record.unknown.len {
                    budget.work(1)?;
                    let candidate = self.unknown_paths.values[record.unknown.start + index];
                    let prefixed = self.path_concat(budget, path, candidate)?;
                    unknown.push(budget, prefixed)?;
                }
            }
            self.publish_value_candidates(budget, &mut known, &mut unknown)
        })();
        match result {
            Ok(value) => {
                drop(unknown);
                drop(known);
                Ok(value)
            }
            Err(error) => {
                let result = unknown.finish(budget, Err(error));
                known.finish(budget, result)
            }
        }
    }

    pub(super) fn value_direct(
        &self,
        budget: &dyn Budget,
        value: ValueId,
    ) -> Result<(Segment, bool), CompilerError> {
        let Some(record) = self.value_record(value) else {
            budget.work(1)?;
            return Ok((Segment::EMPTY, false));
        };
        let mut direct_start = None;
        let mut direct_len = 0usize;
        for (offset, entry) in self.known_slice(record.known).iter().enumerate() {
            budget.work(1)?;
            if entry.path.is_none() {
                direct_start.get_or_insert(record.known.start + offset);
                direct_len += 1;
            }
        }
        let mut unknown = false;
        for path in self.unknown_slice(record.unknown) {
            budget.work(1)?;
            unknown |= path.is_none();
        }
        Ok((
            Segment {
                start: direct_start.unwrap_or(0),
                len: direct_len,
            },
            unknown,
        ))
    }

    pub(super) fn direct_channel(&self, segment: Segment, index: usize) -> ChannelId {
        self.known_channels.values[segment.start + index].id
    }

    pub(super) fn value_known_entries(
        &self,
        value: ValueId,
    ) -> impl Iterator<Item = (PathId, ChannelId)> + '_ {
        let segment = self
            .value_record(value)
            .map(|record| record.known)
            .unwrap_or(Segment::EMPTY);
        self.known_slice(segment)
            .iter()
            .map(|entry| (entry.path, entry.id))
    }

    pub(super) fn callable_unknown(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<CallableValueId, CompilerError> {
        if self.unknown_callable.is_some() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(self.unknown_callable);
        }
        let callable = self
            .callables
            .push_shallow(budget, || CallableRecord {
                targets: Segment::EMPTY,
                unknown: true,
            })
            .map(Some)?;
        self.unknown_callable = callable;
        Ok(callable)
    }

    fn prepare_single_callable(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<PreparedCallable, CompilerError> {
        budget.work(2)?;
        let target_index = self.callable_targets.values.len();
        let target_required = target_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut target_capacity = self.callable_targets.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.callable_targets.values,
            &mut target_capacity,
            target_required,
        )?;

        let callable_index = self.callables.values.len();
        let callable_required = callable_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut callable_capacity = self.callables.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.callables.values,
            &mut callable_capacity,
            callable_required,
        )?;
        budget.nodes(2)?;
        let permit = RetirementPermit::new(budget, 2)?;
        Ok(PreparedCallable {
            target_index,
            callable_index,
            target_capacity,
            callable_capacity,
            permit,
        })
    }

    fn publish_single_callable(
        &mut self,
        prepared: PreparedCallable,
        target: CallableTarget,
    ) -> CallableValueId {
        let record = CallableRecord {
            targets: Segment {
                start: prepared.target_index,
                len: 1,
            },
            unknown: false,
        };
        let (target, record) = prepared.permit.create(|| (target, record)).into_inner();
        debug_assert_eq!(self.callable_targets.values.len(), prepared.target_index);
        debug_assert_eq!(self.callables.values.len(), prepared.callable_index);
        self.callable_targets.capacity = prepared.target_capacity;
        self.callables.capacity = prepared.callable_capacity;
        self.callable_targets.values.push(target);
        self.callables.values.push(record);
        Some(prepared.callable_index)
    }

    pub(super) fn callable_single(
        &mut self,
        budget: &dyn Budget,
        target: CallableTarget,
    ) -> Result<CallableValueId, CompilerError> {
        let prepared = self.prepare_single_callable(budget)?;
        Ok(self.publish_single_callable(prepared, target))
    }

    pub(super) fn callable_closure(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        expr: ExprId,
        captures: BindingBatch,
    ) -> Result<CallableValueId, CompilerError> {
        let prepared = match self.prepare_single_callable(budget) {
            Ok(prepared) => prepared,
            Err(error) => return captures.finish(budget, Err(error)),
        };
        let captures = self.finish_capture_build(budget, captures)?;
        Ok(self.publish_single_callable(
            prepared,
            CallableTarget::Closure {
                module,
                expr,
                captures,
            },
        ))
    }

    fn callable_target_cmp(
        &self,
        budget: &dyn Budget,
        left: CallableTarget,
        right: CallableTarget,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        match (left, right) {
            (CallableTarget::Named(left), CallableTarget::Named(right)) => {
                budget.work(1)?;
                Ok(left.0.cmp(&right.0))
            }
            (CallableTarget::Named(_), _) => Ok(Ordering::Less),
            (_, CallableTarget::Named(_)) => Ok(Ordering::Greater),
            (CallableTarget::Builtin(left), CallableTarget::Builtin(right)) => {
                budget.work(1)?;
                Ok(left.0.cmp(&right.0))
            }
            (CallableTarget::Builtin(_), CallableTarget::Closure { .. }) => Ok(Ordering::Less),
            (CallableTarget::Closure { .. }, CallableTarget::Builtin(_)) => Ok(Ordering::Greater),
            (
                CallableTarget::Closure {
                    module: left_module,
                    expr: left_expr,
                    captures: left_captures,
                },
                CallableTarget::Closure {
                    module: right_module,
                    expr: right_expr,
                    captures: right_captures,
                },
            ) => {
                budget.work(4)?;
                Ok(left_module
                    .0
                    .cmp(&right_module.0)
                    .then(left_expr.0.cmp(&right_expr.0))
                    .then(left_captures.len.cmp(&right_captures.len))
                    .then(left_captures.root.identity_cmp(right_captures.root)))
            }
        }
    }

    fn callable_candidates_match(
        &self,
        budget: &dyn Budget,
        candidates: &CanonicalCandidates<CallableTarget>,
        unknown: bool,
        record: CallableRecord,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if record.unknown != unknown || record.targets.len != candidates.len() {
            return Ok(false);
        }
        for index in 0..record.targets.len {
            budget.work(1)?;
            let candidate = candidates
                .get(index)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let existing = self.callable_targets.values[record.targets.start + index];
            if self.callable_target_cmp(budget, candidate, existing)? != Ordering::Equal {
                return Ok(false);
            }
        }
        budget.poll()?;
        Ok(true)
    }

    fn publish_callable_candidates(
        &mut self,
        budget: &dyn Budget,
        candidates: &CanonicalCandidates<CallableTarget>,
        unknown: bool,
    ) -> Result<CallableValueId, CompilerError> {
        let retirement = candidates.retirement_work_in(budget)?;
        if candidates.len() == 0 && !unknown {
            budget.work(retirement)?;
            budget.poll()?;
            return Ok(None);
        }

        let target_start = self.callable_targets.values.len();
        let target_required = target_start
            .checked_add(candidates.len())
            .ok_or_else(|| budget.overflow_error())?;
        let mut target_capacity = self.callable_targets.capacity;
        if candidates.len() != 0 {
            materialize::reserve_vec(
                budget,
                &mut self.callable_targets.values,
                &mut target_capacity,
                target_required,
            )?;
        }

        let callable_index = self.callables.values.len();
        let callable_required = callable_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut callable_capacity = self.callables.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.callables.values,
            &mut callable_capacity,
            callable_required,
        )?;

        let nodes = candidates
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let nodes = u64::try_from(nodes).map_err(|_| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.work(retirement)?;
        budget.poll()?;

        let record = CallableRecord {
            targets: Segment {
                start: target_start,
                len: candidates.len(),
            },
            unknown,
        };
        permit
            .create(|| {
                for index in 0..candidates.len() {
                    self.callable_targets.values.push(
                        candidates
                            .get(index)
                            .expect("a prepared callable target candidate"),
                    );
                }
                self.callable_targets.capacity = target_capacity;
                self.callables.capacity = callable_capacity;
                self.callables.values.push(record);
            })
            .into_inner();
        Ok(Some(callable_index))
    }

    pub(super) fn callable_merge(
        &mut self,
        budget: &dyn Budget,
        left: CallableValueId,
        right: CallableValueId,
    ) -> Result<CallableValueId, CompilerError> {
        if left == right {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left);
        }
        if left.is_none() || right.is_none() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left.or(right));
        }
        let left_record = self.callables.values[left.expect("left callable record")];
        let right_record = self.callables.values[right.expect("right callable record")];
        let unknown = left_record.unknown || right_record.unknown;
        let mut candidates = CanonicalCandidates::new(budget)?;
        let built = (|| {
            for value in [left, right] {
                let record = self.callables.values[value.expect("callable record")];
                for index in 0..record.targets.len {
                    budget.work(1)?;
                    let target = self.callable_targets.values[record.targets.start + index];
                    candidates.push(budget, target)?;
                }
            }
            candidates.sort_by(budget, |left, right| {
                self.callable_target_cmp(budget, left, right)
            })?;
            candidates.dedup_by(budget, |left, right| {
                Ok(self.callable_target_cmp(budget, left, right)? == Ordering::Equal)
            })
        })();
        if let Err(error) = built {
            return candidates.finish(budget, Err(error));
        }

        let matches_left =
            self.callable_candidates_match(budget, &candidates, unknown, left_record);
        match matches_left {
            Ok(true) => return candidates.finish(budget, Ok(left)),
            Ok(false) => {}
            Err(error) => return candidates.finish(budget, Err(error)),
        }
        let matches_right =
            self.callable_candidates_match(budget, &candidates, unknown, right_record);
        match matches_right {
            Ok(true) => return candidates.finish(budget, Ok(right)),
            Ok(false) => {}
            Err(error) => return candidates.finish(budget, Err(error)),
        }

        let result = self.publish_callable_candidates(budget, &candidates, unknown);
        match result {
            Ok(value) => {
                drop(candidates);
                Ok(value)
            }
            Err(error) => candidates.finish(budget, Err(error)),
        }
    }

    pub(super) fn callable_info(&self, value: CallableValueId) -> (Segment, bool) {
        value
            .map(|id| {
                let record = self.callables.values[id];
                (record.targets, record.unknown)
            })
            .unwrap_or((Segment::EMPTY, false))
    }

    pub(super) fn callable_target(&self, segment: Segment, index: usize) -> CallableTarget {
        self.callable_targets.values[segment.start + index]
    }

    pub(super) fn begin_captures(
        &self,
        budget: &dyn Budget,
    ) -> Result<BindingBatch, CompilerError> {
        BindingBatch::new(budget)
    }

    pub(super) fn push_capture(
        &self,
        budget: &dyn Budget,
        captures: &mut BindingBatch,
        value: ValueId,
        callable: CallableValueId,
    ) -> Result<(), CompilerError> {
        let key = u32::try_from(captures.values.len()).map_err(|_| budget.overflow_error())?;
        captures.push(
            budget,
            key,
            Binding {
                value,
                callable,
                born: None,
            },
        )
    }

    fn finish_capture_build(
        &mut self,
        budget: &dyn Budget,
        captures: BindingBatch,
    ) -> Result<CaptureSnapshot, CompilerError> {
        let len = match u32::try_from(captures.values.len()) {
            Ok(len) => len,
            Err(_) => return captures.finish(budget, Err(budget.overflow_error())),
        };
        if len == 0 {
            return captures.finish(budget, Ok(CaptureSnapshot::default()));
        }
        let retirement = match captures.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return captures.finish(budget, Err(error)),
        };
        let inserted = self.bindings.insert_sorted_many_retiring(
            budget,
            [TrieRoot::EMPTY],
            [&captures.values],
            retirement,
        );
        match inserted {
            Ok([root]) => {
                drop(captures);
                Ok(CaptureSnapshot { root, len })
            }
            Err(error) => captures.finish(budget, Err(error)),
        }
    }

    fn prepare_env(&mut self, budget: &dyn Budget) -> Result<PreparedEnv, CompilerError> {
        budget.work(1)?;
        let index = self.envs.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.envs.capacity;
        materialize::reserve_vec(budget, &mut self.envs.values, &mut capacity, required)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        Ok(PreparedEnv {
            index,
            capacity,
            permit,
        })
    }

    fn publish_env(&mut self, prepared: PreparedEnv, record: EnvRecord) -> EnvId {
        let record = prepared.permit.create(|| record).into_inner();
        debug_assert_eq!(self.envs.values.len(), prepared.index);
        self.envs.capacity = prepared.capacity;
        self.envs.values.push(record);
        Some(prepared.index)
    }

    pub(super) fn env_from_capture_build(
        &mut self,
        budget: &dyn Budget,
        captures: BindingBatch,
    ) -> Result<EnvId, CompilerError> {
        if captures.values.is_empty() {
            return captures.finish(budget, Ok(None));
        }
        let prepared = match self.prepare_env(budget) {
            Ok(prepared) => prepared,
            Err(error) => return captures.finish(budget, Err(error)),
        };
        let captures = self.finish_capture_build(budget, captures)?;
        Ok(self.publish_env(
            prepared,
            EnvRecord {
                locals: TrieRoot::EMPTY,
                captures,
            },
        ))
    }

    pub(super) fn env_from_captures(
        &mut self,
        budget: &dyn Budget,
        captures: CaptureSnapshot,
    ) -> Result<EnvId, CompilerError> {
        if captures.len == 0 {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        let prepared = self.prepare_env(budget)?;
        Ok(self.publish_env(
            prepared,
            EnvRecord {
                locals: TrieRoot::EMPTY,
                captures,
            },
        ))
    }

    fn env_record(&self, env: EnvId) -> EnvRecord {
        env.map(|id| self.envs.values[id]).unwrap_or(EnvRecord {
            locals: TrieRoot::EMPTY,
            captures: CaptureSnapshot::default(),
        })
    }

    fn env_local_binding(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<Binding>, CompilerError> {
        self.bindings.get(budget, self.env_record(env).locals, slot)
    }

    fn env_capture_binding(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<Binding>, CompilerError> {
        let captures = self.env_record(env).captures;
        if index >= captures.len {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        match self.bindings.get(budget, captures.root, index)? {
            Some(binding) => Ok(Some(binding)),
            None => Err(budget.stop_error(CompilerError::Invalidated)),
        }
    }

    pub(super) fn env_local(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<ValueId>, CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .map(|binding| binding.value))
    }

    pub(super) fn env_local_callable(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<CallableValueId>, CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .map(|binding| binding.callable))
    }

    pub(super) fn env_local_born(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<Option<u64>, CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .and_then(|binding| binding.born))
    }

    pub(super) fn env_local_parts(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
    ) -> Result<(ValueId, CallableValueId), CompilerError> {
        Ok(self
            .env_local_binding(budget, env, slot)?
            .map(|binding| (binding.value, binding.callable))
            .unwrap_or((None, None)))
    }

    pub(super) fn env_capture(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<ValueId>, CompilerError> {
        Ok(self
            .env_capture_binding(budget, env, index)?
            .map(|binding| binding.value))
    }

    pub(super) fn env_capture_callable(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<CallableValueId>, CompilerError> {
        Ok(self
            .env_capture_binding(budget, env, index)?
            .map(|binding| binding.callable))
    }

    pub(super) fn env_capture_parts(
        &self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
    ) -> Result<Option<(ValueId, CallableValueId)>, CompilerError> {
        Ok(self
            .env_capture_binding(budget, env, index)?
            .map(|binding| (binding.value, binding.callable)))
    }

    pub(super) fn env_bind_local_updates(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        mut updates: LocalUpdates,
    ) -> Result<EnvId, CompilerError> {
        if let Err(error) = updates.canonicalize(budget) {
            return updates.finish(budget, Err(error));
        }
        if updates.values.is_empty() {
            return updates.finish(budget, Ok(env));
        }
        let record = self.env_record(env);
        let mut batch = match BindingBatch::new(budget) {
            Ok(batch) => batch,
            Err(error) => return updates.finish(budget, Err(error)),
        };
        let built = (|| {
            for update in &updates.values {
                let previous = self.bindings.get(budget, record.locals, update.slot)?;
                batch.push(
                    budget,
                    update.slot,
                    Binding {
                        value: update.value,
                        callable: previous.and_then(|binding| binding.callable),
                        born: Some(update.born),
                    },
                )?;
            }
            Ok(())
        })();
        if let Err(error) = built {
            let error = retire::reject_owner(budget, batch, error);
            return updates.finish(budget, Err(error));
        }
        if let Err(error) = updates.finish(budget, Ok(())) {
            return batch.finish(budget, Err(error));
        }
        self.env_with_local_batch(budget, record, batch)
    }

    fn env_with_local_batch(
        &mut self,
        budget: &dyn Budget,
        record: EnvRecord,
        batch: BindingBatch,
    ) -> Result<EnvId, CompilerError> {
        let retirement = match batch.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return batch.finish(budget, Err(error)),
        };
        let prepared = match self.prepare_env(budget) {
            Ok(prepared) => prepared,
            Err(error) => return batch.finish(budget, Err(error)),
        };
        let inserted = self.bindings.insert_sorted_many_retiring(
            budget,
            [record.locals],
            [&batch.values],
            retirement,
        );
        match inserted {
            Ok([locals]) => {
                drop(batch);
                Ok(self.publish_env(
                    prepared,
                    EnvRecord {
                        locals,
                        captures: record.captures,
                    },
                ))
            }
            Err(error) => batch.finish(budget, Err(error)),
        }
    }

    fn rebuild_env_local(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        update: impl FnOnce(Option<Binding>) -> Binding,
    ) -> Result<EnvId, CompilerError> {
        let record = self.env_record(env);
        let previous = self.bindings.get(budget, record.locals, slot)?;
        let binding = update(previous);
        if previous == Some(binding) {
            budget.work(1)?;
            budget.poll()?;
            return Ok(env);
        }
        let prepared = self.prepare_env(budget)?;
        let locals = self.bindings.insert(budget, record.locals, slot, binding)?;
        Ok(self.publish_env(
            prepared,
            EnvRecord {
                locals,
                captures: record.captures,
            },
        ))
    }

    pub(super) fn env_bind_local(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        value: ValueId,
        born: u64,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value,
            callable: previous.and_then(|binding| binding.callable),
            born: Some(born),
        })
    }

    pub(super) fn env_set_local_value(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        value: ValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value,
            callable: previous.and_then(|binding| binding.callable),
            born: previous.and_then(|binding| binding.born),
        })
    }

    pub(super) fn env_set_local_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        callable: CallableValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value: previous.and_then(|binding| binding.value),
            callable,
            born: previous.and_then(|binding| binding.born),
        })
    }

    pub(super) fn env_set_local_value_and_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        slot: u32,
        value: ValueId,
        callable: Option<CallableValueId>,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_local(budget, env, slot, |previous| Binding {
            value,
            callable: callable.unwrap_or_else(|| previous.and_then(|binding| binding.callable)),
            born: previous.and_then(|binding| binding.born),
        })
    }

    fn rebuild_env_capture(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        value: Option<ValueId>,
        callable: Option<CallableValueId>,
    ) -> Result<EnvId, CompilerError> {
        let record = self.env_record(env);
        let Some(mut binding) = self.env_capture_binding(budget, env, index)? else {
            return Ok(env);
        };
        let previous = binding;
        if let Some(value) = value {
            binding.value = value;
        }
        if let Some(callable) = callable {
            binding.callable = callable;
        }
        if binding == previous {
            budget.work(1)?;
            budget.poll()?;
            return Ok(env);
        }
        let prepared = self.prepare_env(budget)?;
        let root = self
            .bindings
            .insert(budget, record.captures.root, index, binding)?;
        Ok(self.publish_env(
            prepared,
            EnvRecord {
                locals: record.locals,
                captures: CaptureSnapshot {
                    root,
                    len: record.captures.len,
                },
            },
        ))
    }

    pub(super) fn env_set_capture_value(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        value: ValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_capture(budget, env, index, Some(value), None)
    }

    #[cfg(test)]
    pub(super) fn env_set_capture_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        callable: CallableValueId,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_capture(budget, env, index, None, Some(callable))
    }

    pub(super) fn env_set_capture_value_and_callable(
        &mut self,
        budget: &dyn Budget,
        env: EnvId,
        index: u32,
        value: ValueId,
        callable: Option<CallableValueId>,
    ) -> Result<EnvId, CompilerError> {
        self.rebuild_env_capture(budget, env, index, Some(value), callable)
    }

    fn value_covers(
        &self,
        budget: &dyn Budget,
        wide: ValueId,
        narrow: ValueId,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let Some(narrow) = self.value_record(narrow) else {
            return Ok(true);
        };
        let Some(wide) = self.value_record(wide) else {
            return Ok(false);
        };
        let wide_unknown = self.unknown_slice(wide.unknown);
        if wide_unknown.iter().any(Option::is_none) {
            return Ok(true);
        }
        let wide_known = self.known_slice(wide.known);
        let mut at = 0usize;
        for &entry in self.known_slice(narrow.known) {
            loop {
                budget.work(1)?;
                let Some(&held) = wide_known.get(at) else {
                    return Ok(false);
                };
                match self.known_cmp(budget, held, entry)? {
                    Ordering::Less => at += 1,
                    Ordering::Equal => break,
                    Ordering::Greater => return Ok(false),
                }
            }
        }
        let mut at = 0usize;
        for &path in self.unknown_slice(narrow.unknown) {
            loop {
                budget.work(1)?;
                let Some(&held) = wide_unknown.get(at) else {
                    return Ok(false);
                };
                match self.path_cmp(budget, held, path)? {
                    Ordering::Less => at += 1,
                    Ordering::Equal => break,
                    Ordering::Greater => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    fn callable_covers(
        &self,
        budget: &dyn Budget,
        wide: CallableValueId,
        narrow: CallableValueId,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let Some(narrow) = narrow.map(|id| self.callables.values[id]) else {
            return Ok(true);
        };
        let Some(wide) = wide.map(|id| self.callables.values[id]) else {
            return Ok(false);
        };
        if wide.unknown {
            return Ok(true);
        }
        if narrow.unknown {
            return Ok(false);
        }
        for index in 0..narrow.targets.len {
            let target = self.callable_targets.values[narrow.targets.start + index];
            let mut found = false;
            for held in 0..wide.targets.len {
                let held = self.callable_targets.values[wide.targets.start + held];
                if self.callable_target_cmp(budget, held, target)? == Ordering::Equal {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether every binding of `narrow` that `wide` has is already held
    /// there: a loop whose next head adds nothing has reached its fixed point.
    /// A binding `wide` lacks was declared in the body and is bound afresh
    /// each turn.
    pub(super) fn env_covers(
        &self,
        budget: &dyn Budget,
        wide: EnvId,
        narrow: EnvId,
    ) -> Result<bool, CompilerError> {
        if wide == narrow {
            budget.work(1)?;
            return Ok(true);
        }
        let (wide, narrow) = (self.env_record(wide), self.env_record(narrow));
        let mut covered = true;
        for (wide_root, narrow_root) in [
            (wide.locals, narrow.locals),
            (wide.captures.root, narrow.captures.root),
        ] {
            self.bindings
                .for_each(budget, narrow_root, |key, binding| {
                    if !covered {
                        return budget.work(1);
                    }
                    covered = match self.bindings.get(budget, wide_root, key)? {
                        Some(held) => {
                            self.value_covers(budget, held.value, binding.value)?
                                && self.callable_covers(budget, held.callable, binding.callable)?
                        }
                        None => true,
                    };
                    Ok(())
                })?;
        }
        Ok(covered)
    }

    /// `head` with every binding `entry` does not cover made unknown, so a
    /// loop whose channel facts keep growing still ends.
    pub(super) fn env_widen(
        &mut self,
        budget: &dyn Budget,
        entry: EnvId,
        head: EnvId,
    ) -> Result<EnvId, CompilerError> {
        let (entry_record, head_record) = (self.env_record(entry), self.env_record(head));
        let mut grown = Stack::new(budget)?;
        let collected = (|| {
            for (capture, entry_root, head_root) in [
                (false, entry_record.locals, head_record.locals),
                (true, entry_record.captures.root, head_record.captures.root),
            ] {
                self.bindings.for_each(budget, head_root, |key, binding| {
                    let held = self.bindings.get(budget, entry_root, key)?;
                    let (value, callable) = match held {
                        Some(held) => (
                            !self.value_covers(budget, held.value, binding.value)?,
                            !self.callable_covers(budget, held.callable, binding.callable)?,
                        ),
                        None => (false, false),
                    };
                    if value || callable {
                        grown.push(budget, (capture, key, value, callable))?;
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })();
        if let Err(error) = collected {
            return grown.finish(budget, Err(error));
        }
        let mut env = head;
        let widened = (|| {
            let unknown = self.value_unknown(budget)?;
            let unknown_callable = self.callable_unknown(budget)?;
            while let Some((capture, key, value, callable)) = grown.pop(budget)? {
                let current = if capture {
                    self.env_capture_binding(budget, env, key)?
                } else {
                    self.env_local_binding(budget, env, key)?
                };
                let Some(current) = current else {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                };
                let value = if value {
                    self.value_merge(budget, current.value, unknown)?
                } else {
                    current.value
                };
                let callable = if callable {
                    Some(self.callable_merge(budget, current.callable, unknown_callable)?)
                } else {
                    None
                };
                env = if capture {
                    self.env_set_capture_value_and_callable(budget, env, key, value, callable)?
                } else {
                    self.env_set_local_value_and_callable(budget, env, key, value, callable)?
                };
            }
            Ok(env)
        })();
        grown.finish(budget, widened)
    }

    /// Returns the facts to the lengths of `mark`, discarding what a loop
    /// turn that did not reach its fixed point recorded.
    pub(super) fn facts_rewind(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        mark: ScopeFacts,
    ) -> Result<(), CompilerError> {
        for (segment, kept, len) in [
            (
                &mut facts.drivers,
                mark.drivers,
                self.driver_facts.values.len(),
            ),
            (
                &mut facts.channels,
                mark.channels,
                self.channel_facts.values.len(),
            ),
            (
                &mut facts.retirements,
                mark.retirements,
                self.retirement_facts.values.len(),
            ),
            (
                &mut facts.unknown,
                mark.unknown,
                self.unknown_facts.values.len(),
            ),
        ] {
            budget.work(1)?;
            if segment.start != kept.start || segment.end(budget)? != len || kept.len > segment.len
            {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            segment.len = kept.len;
        }
        self.driver_facts
            .values
            .truncate(facts.drivers.end(budget)?);
        self.channel_facts
            .values
            .truncate(facts.channels.end(budget)?);
        self.retirement_facts
            .values
            .truncate(facts.retirements.end(budget)?);
        self.unknown_facts
            .values
            .truncate(facts.unknown.end(budget)?);
        budget.poll()
    }

    pub(super) fn diagnostic_logged(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
    ) -> Result<(), CompilerError> {
        self.diagnostic_log
            .push_shallow(budget, || module)
            .map(|_| ())
    }

    pub(super) fn diagnostic_log_len(&self) -> usize {
        self.diagnostic_log.values.len()
    }

    pub(super) fn diagnostic_log_pop(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<ModuleId>, CompilerError> {
        self.diagnostic_log.pop_shallow(budget)
    }

    fn collect_env_merge(
        &self,
        budget: &dyn Budget,
        build: &mut EnvMergeBuild,
        left: EnvRecord,
        right: EnvRecord,
    ) -> Result<(), CompilerError> {
        for (root, lane) in [
            (left.locals, EnvMergeBuild::LEFT_LOCALS),
            (right.locals, EnvMergeBuild::RIGHT_LOCALS),
            (left.captures.root, EnvMergeBuild::LEFT_CAPTURES),
            (right.captures.root, EnvMergeBuild::RIGHT_CAPTURES),
        ] {
            self.bindings.for_each(budget, root, |key, binding| {
                build.push(budget, lane, key, binding)
            })?;
        }
        Ok(())
    }

    fn merge_env_lane(
        &mut self,
        budget: &dyn Budget,
        build: &mut EnvMergeBuild,
        left_lane: usize,
        right_lane: usize,
        output_lane: usize,
    ) -> Result<(), CompilerError> {
        let (mut left_index, mut right_index) = (0usize, 0usize);
        while left_index < build.values[left_lane].len()
            || right_index < build.values[right_lane].len()
        {
            budget.work(1)?;
            let left = build.values[left_lane].get(left_index).copied();
            let right = build.values[right_lane].get(right_index).copied();
            match (left, right) {
                (Some((left_key, _)), Some((right_key, _))) if left_key < right_key => {
                    left_index += 1;
                }
                (Some((left_key, left)), Some((right_key, right))) if left_key == right_key => {
                    left_index += 1;
                    right_index += 1;
                    let merged = Binding {
                        value: self.value_merge(budget, left.value, right.value)?,
                        callable: self.callable_merge(budget, left.callable, right.callable)?,
                        born: left.born.or(right.born),
                    };
                    if merged != left {
                        build.push(budget, output_lane, left_key, merged)?;
                    }
                }
                (_, Some((key, right))) => {
                    right_index += 1;
                    build.push(budget, output_lane, key, right)?;
                }
                (Some(_), None) => left_index += 1,
                (None, None) => break,
            }
        }
        Ok(())
    }

    pub(super) fn env_merge(
        &mut self,
        budget: &dyn Budget,
        left: EnvId,
        right: EnvId,
    ) -> Result<EnvId, CompilerError> {
        if left == right {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left);
        }
        if left.is_none() || right.is_none() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left.or(right));
        }
        let left_record = self.env_record(left);
        let right_record = self.env_record(right);
        let mut build = EnvMergeBuild::new(budget)?;
        let built = (|| {
            self.collect_env_merge(budget, &mut build, left_record, right_record)?;
            self.merge_env_lane(
                budget,
                &mut build,
                EnvMergeBuild::LEFT_LOCALS,
                EnvMergeBuild::RIGHT_LOCALS,
                EnvMergeBuild::LOCALS,
            )?;
            self.merge_env_lane(
                budget,
                &mut build,
                EnvMergeBuild::LEFT_CAPTURES,
                EnvMergeBuild::RIGHT_CAPTURES,
                EnvMergeBuild::CAPTURES,
            )?;
            Ok(())
        })();
        if let Err(error) = built {
            return build.finish(budget, Err(error));
        }
        let capture_len = left_record.captures.len.max(right_record.captures.len);
        if build.values[EnvMergeBuild::LOCALS].is_empty()
            && build.values[EnvMergeBuild::CAPTURES].is_empty()
            && capture_len == left_record.captures.len
        {
            return build.finish(budget, Ok(left));
        }
        let retirement = match build.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return build.finish(budget, Err(error)),
        };
        let prepared = match self.prepare_env(budget) {
            Ok(prepared) => prepared,
            Err(error) => return build.finish(budget, Err(error)),
        };
        let inserted = self.bindings.insert_sorted_many_retiring(
            budget,
            [left_record.locals, left_record.captures.root],
            [
                build.lane(EnvMergeBuild::LOCALS),
                build.lane(EnvMergeBuild::CAPTURES),
            ],
            retirement,
        );
        match inserted {
            Ok([locals, captures]) => {
                drop(build);
                Ok(self.publish_env(
                    prepared,
                    EnvRecord {
                        locals,
                        captures: CaptureSnapshot {
                            root: captures,
                            len: capture_len,
                        },
                    },
                ))
            }
            Err(error) => build.finish(budget, Err(error)),
        }
    }

    pub(super) fn value_list_push(
        &mut self,
        budget: &dyn Budget,
        parent: ValueListId,
        value: ValueId,
    ) -> Result<ValueListId, CompilerError> {
        let len = parent
            .len
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let root =
            self.value_lists
                .insert(budget, parent.root, parent.len, ValueListEntry(value))?;
        Ok(ValueListId { root, len })
    }

    pub(super) fn value_list_len(&self, list: ValueListId) -> usize {
        list.len as usize
    }

    pub(super) fn value_list_get(
        &self,
        budget: &dyn Budget,
        list: ValueListId,
        index: usize,
    ) -> Result<Option<ValueId>, CompilerError> {
        let len = self.value_list_len(list);
        if index >= len {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        let key = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        let entry = self
            .value_lists
            .get(budget, list.root, key)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Some(entry.0))
    }

    pub(super) fn return_frame_push(
        &mut self,
        budget: &dyn Budget,
        parent: ReturnStackId,
    ) -> Result<ReturnStackId, CompilerError> {
        self.return_frames
            .push_shallow(budget, || ReturnFrame {
                values: ValueListId::EMPTY,
                parent,
            })
            .map(Some)
    }

    pub(super) fn return_frame_add(
        &mut self,
        budget: &dyn Budget,
        frame: ReturnStackId,
        value: ValueId,
    ) -> Result<(), CompilerError> {
        let id = frame.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let current = self
            .return_frames
            .values
            .get(id)
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let values = self.value_list_push(budget, current.values, value)?;
        self.return_frames.values[id].values = values;
        Ok(())
    }

    pub(super) fn return_frame_pop(
        &mut self,
        budget: &dyn Budget,
        frame: ReturnStackId,
    ) -> Result<(ValueId, ReturnStackId), CompilerError> {
        let frame = frame
            .and_then(|id| self.return_frames.values.get(id))
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let value = self.value_join_list(budget, frame.values)?;
        Ok((value, frame.parent))
    }

    pub(super) fn return_frame_discard(
        &self,
        budget: &dyn Budget,
        frame: ReturnStackId,
    ) -> Result<ReturnStackId, CompilerError> {
        budget.work(1)?;
        let parent = frame
            .and_then(|id| self.return_frames.values.get(id))
            .map(|frame| frame.parent)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.poll()?;
        Ok(parent)
    }

    pub(super) fn value_from_list(
        &mut self,
        budget: &dyn Budget,
        list: ValueListId,
        kind: AggregateKind,
    ) -> Result<ValueId, CompilerError> {
        let mut aggregate = self.begin_value();
        for index in 0..self.value_list_len(list) {
            let value = self
                .value_list_get(budget, list, index)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let projection = match kind {
                AggregateKind::Fields => {
                    Projection::Field(u32::try_from(index).map_err(|_| budget.overflow_error())?)
                }
                AggregateKind::Elements => {
                    Projection::Element(IndexKey::Int(crate::numeric::Exact::new(
                        false,
                        u128::try_from(index).map_err(|_| budget.overflow_error())?,
                    )))
                }
            };
            if let Some(record) = self.value_record(value) {
                for offset in 0..record.known.len {
                    budget.work(1)?;
                    let mut entry = self.known_channels.values[record.known.start + offset];
                    entry.path = self.path_prepend(budget, projection, entry.path)?;
                    self.append_built_known(budget, &mut aggregate, entry)?;
                }
                for offset in 0..record.unknown.len {
                    budget.work(1)?;
                    let path = self.unknown_paths.values[record.unknown.start + offset];
                    let path = self.path_prepend(budget, projection, path)?;
                    self.append_built_unknown(budget, &mut aggregate, path)?;
                }
            }
        }
        self.finish_value_build(budget, aggregate)
    }

    pub(super) fn callable_list_push(
        &mut self,
        budget: &dyn Budget,
        parent: CallableListId,
        value: CallableValueId,
    ) -> Result<CallableListId, CompilerError> {
        let len = parent
            .len
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let root = self.callable_lists.insert(
            budget,
            parent.root,
            parent.len,
            CallableListEntry(value),
        )?;
        Ok(CallableListId { root, len })
    }

    pub(super) fn callable_list_get(
        &self,
        budget: &dyn Budget,
        list: CallableListId,
        index: usize,
    ) -> Result<Option<CallableValueId>, CompilerError> {
        let len = list.len as usize;
        if index >= len {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        let key = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        let entry = self
            .callable_lists
            .get(budget, list.root, key)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Some(entry.0))
    }

    pub(super) fn site_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: SiteStackId,
        site: Site,
    ) -> Result<SiteStackId, CompilerError> {
        self.site_stacks
            .push_shallow(budget, || SiteStackNode { site, parent })
            .map(Some)
    }

    pub(super) fn site_stack_top(&self, stack: SiteStackId) -> Option<Site> {
        stack.map(|id| self.site_stacks.values[id].site)
    }

    pub(super) fn site_stack_pop(&self, stack: SiteStackId) -> SiteStackId {
        stack.and_then(|id| self.site_stacks.values[id].parent)
    }

    pub(super) fn fn_stack_contains(
        &self,
        budget: &dyn Budget,
        stack: FnStackId,
        function: FnId,
    ) -> Result<bool, CompilerError> {
        let members = match stack {
            Some(id) => {
                self.fn_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .members
            }
            None => TrieRoot::EMPTY,
        };
        Ok(self.memberships.get(budget, members, function.0)?.is_some())
    }

    pub(super) fn fn_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: FnStackId,
        function: FnId,
    ) -> Result<FnStackId, CompilerError> {
        let parent_members = match parent {
            Some(id) => {
                self.fn_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .members
            }
            None => TrieRoot::EMPTY,
        };
        let index = self.fn_stacks.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.fn_stacks.capacity;
        materialize::reserve_vec(budget, &mut self.fn_stacks.values, &mut capacity, required)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        let members = self
            .memberships
            .insert(budget, parent_members, function.0, ())?;
        let node = permit
            .create(|| FnStackNode { parent, members })
            .into_inner();
        self.fn_stacks.values.push(node);
        self.fn_stacks.capacity = capacity;
        Ok(Some(index))
    }

    pub(super) fn fn_stack_pop(&self, stack: FnStackId) -> FnStackId {
        stack.and_then(|id| self.fn_stacks.values[id].parent)
    }

    pub(super) fn type_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: TypeStackId,
        args: Segment,
    ) -> Result<TypeStackId, CompilerError> {
        self.type_stacks
            .push_shallow(budget, || TypeStackNode { args, parent })
            .map(Some)
    }

    pub(super) fn type_stack_top(&self, stack: TypeStackId) -> Segment {
        stack
            .map(|id| self.type_stacks.values[id].args)
            .unwrap_or(Segment::EMPTY)
    }

    pub(super) fn type_stack_pop(&self, stack: TypeStackId) -> TypeStackId {
        stack.and_then(|id| self.type_stacks.values[id].parent)
    }

    pub(super) fn nominal_push(
        &mut self,
        budget: &dyn Budget,
        parent: NominalStackId,
        nominal: CleanupNominal,
    ) -> Result<NominalStackId, CompilerError> {
        let (mut structs, mut enums) = match parent {
            Some(id) => {
                let node = self
                    .nominal_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                (node.structs, node.enums)
            }
            None => (TrieRoot::EMPTY, TrieRoot::EMPTY),
        };
        let index = self.nominal_stacks.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.nominal_stacks.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.nominal_stacks.values,
            &mut capacity,
            required,
        )?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        match nominal {
            CleanupNominal::Struct(index) => {
                structs = self.memberships.insert(budget, structs, index, ())?;
            }
            CleanupNominal::Enum(index) => {
                enums = self.memberships.insert(budget, enums, index, ())?;
            }
        }
        let node = permit
            .create(|| NominalStackNode { structs, enums })
            .into_inner();
        self.nominal_stacks.values.push(node);
        self.nominal_stacks.capacity = capacity;
        Ok(Some(index))
    }

    pub(super) fn nominal_contains(
        &self,
        budget: &dyn Budget,
        stack: NominalStackId,
        nominal: CleanupNominal,
    ) -> Result<bool, CompilerError> {
        let roots = match stack {
            Some(id) => {
                let node = self
                    .nominal_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                (node.structs, node.enums)
            }
            None => (TrieRoot::EMPTY, TrieRoot::EMPTY),
        };
        let found = match nominal {
            CleanupNominal::Struct(index) => self.memberships.get(budget, roots.0, index)?,
            CleanupNominal::Enum(index) => self.memberships.get(budget, roots.1, index)?,
        };
        Ok(found.is_some())
    }

    pub(super) fn push_type_prepaid(
        &mut self,
        budget: &dyn Budget,
        ty: crate::check::types::PrepaidTy,
    ) -> Result<usize, CompilerError> {
        let index = self.types.prepare_slot(budget)?;
        budget.nodes(1)?;
        self.types.values.push(ty.transfer());
        Ok(index)
    }

    pub(super) fn push_type(
        &mut self,
        budget: &dyn Budget,
        ty: Ty,
    ) -> Result<usize, CompilerError> {
        let index = self.types.prepare_slot(budget)?;
        budget.nodes(1)?;
        self.types.values.push(ty);
        Ok(index)
    }

    pub(super) fn type_ref(&self, ty: TypeRef<'a>) -> &Ty {
        match ty {
            TypeRef::Borrowed(ty) => ty,
            TypeRef::Stored(id) => &self.types.values[id],
        }
    }

    pub(super) fn type_slice(&self, segment: Segment) -> &[Ty] {
        &self.types.values[segment.start..segment.start + segment.len]
    }

    pub(super) fn begin_types(&self) -> usize {
        self.types.values.len()
    }

    pub(super) fn finish_types(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        self.types.segment_from(budget, start)
    }

    pub(super) fn formula(&self, id: usize) -> ChannelFormula {
        self.formulas.values[id]
    }

    pub(super) fn formula_params(&self, formula: ChannelFormula) -> &[u32] {
        &self.formula_params.values[formula.params.start..formula.params.start + formula.params.len]
    }

    #[cfg(test)]
    pub(super) fn build_canonical_formula(
        &mut self,
        budget: &dyn Budget,
        always: bool,
        params: &[u32],
    ) -> Result<usize, CompilerError> {
        for pair in params.windows(2) {
            budget.work(1)?;
            if pair[0] >= pair[1] {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        }
        budget.poll()?;
        let start = self.formula_params.values.len();
        for param in params.iter().copied() {
            budget.work(1)?;
            self.formula_params.push_shallow(budget, || param)?;
        }
        let stored = self.formula_params.segment_from(budget, start)?;
        self.formulas.push_shallow(budget, || ChannelFormula {
            always,
            params: stored,
        })
    }

    pub(super) fn publish_channel_shapes(
        &mut self,
        budget: &dyn Budget,
        params: &[u32],
        formulas: &[ChannelFormula],
        struct_count: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !self.formula_params.values.is_empty()
            || !self.formulas.values.is_empty()
            || !self.struct_shapes.values.is_empty()
            || !self.enum_shapes.values.is_empty()
            || struct_count > formulas.len()
        {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }

        let mut cursor = 0usize;
        for formula in formulas {
            budget.work(1)?;
            if formula.params.start != cursor {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            let end = formula.params.end(budget)?;
            if end > params.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            for pair in params[formula.params.start..end].windows(2) {
                budget.work(1)?;
                if pair[0] >= pair[1] {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
            cursor = end;
        }
        if cursor != params.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()?;

        let mut param_capacity = self.formula_params.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.formula_params.values,
            &mut param_capacity,
            params.len(),
        )?;
        let mut formula_capacity = self.formulas.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.formulas.values,
            &mut formula_capacity,
            formulas.len(),
        )?;
        let mut struct_capacity = self.struct_shapes.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.struct_shapes.values,
            &mut struct_capacity,
            struct_count,
        )?;
        let enum_count = formulas
            .len()
            .checked_sub(struct_count)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut enum_capacity = self.enum_shapes.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.enum_shapes.values,
            &mut enum_capacity,
            enum_count,
        )?;

        let param_count = u64::try_from(params.len()).map_err(|_| budget.overflow_error())?;
        let formula_count = u64::try_from(formulas.len()).map_err(|_| budget.overflow_error())?;
        let nodes = formula_count
            .checked_mul(2)
            .and_then(|count| count.checked_add(param_count))
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.poll()?;

        permit
            .create(|| {
                self.formula_params.values.extend_from_slice(params);
                self.formulas.values.extend_from_slice(formulas);
                self.struct_shapes.values.extend(0..struct_count);
                self.enum_shapes.values.extend(struct_count..formulas.len());
                self.formula_params.capacity = param_capacity;
                self.formulas.capacity = formula_capacity;
                self.struct_shapes.capacity = struct_capacity;
                self.enum_shapes.capacity = enum_capacity;
            })
            .into_inner();
        Ok(())
    }

    pub(super) fn cleanup_start(&self) -> usize {
        self.cleanup_leaves.values.len()
    }

    pub(super) fn push_cleanup_leaf(
        &mut self,
        budget: &dyn Budget,
        leaf: CleanupLeaf<'a>,
    ) -> Result<(), CompilerError> {
        self.cleanup_leaves.push_shallow(budget, || leaf)?;
        Ok(())
    }

    pub(super) fn cleanup_segment(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        self.cleanup_leaves.segment_from(budget, start)
    }

    pub(super) fn cleanup_leaf(&self, segment: Segment, index: usize) -> CleanupLeaf<'a> {
        self.cleanup_leaves.values[segment.start + index]
    }

    pub(super) fn loop_fresh(
        &self,
        budget: &dyn Budget,
        channel: ChannelId,
        of: Site,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let ChannelId::Created { site, context } = channel else {
            return Ok(false);
        };
        let anchor = self.context_anchor(context).unwrap_or(site);
        Ok(anchor.module == of.module && of.start <= anchor.start && anchor.end <= of.end)
    }

    pub(super) fn reach_init(
        &mut self,
        budget: &dyn Budget,
        count: usize,
    ) -> Result<(), CompilerError> {
        for _ in 0..count {
            budget.work(1)?;
            self.reaches.push_shallow(budget, || false)?;
        }
        budget.poll()
    }

    pub(super) fn reach_mark(
        &mut self,
        budget: &dyn Budget,
        function: usize,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let value = self
            .reaches
            .values
            .get_mut(function)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let changed = !*value;
        *value = true;
        Ok(changed)
    }

    pub(super) fn reaches(&self, function: FnId) -> bool {
        self.reaches.values[function.0 as usize]
    }

    pub(super) fn reach_edge(
        &mut self,
        budget: &dyn Budget,
        caller: usize,
        callee: FnId,
    ) -> Result<(), CompilerError> {
        self.reach_edges
            .push_shallow(budget, || ReachEdge { caller, callee })?;
        Ok(())
    }

    pub(super) fn propagate_reach(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let count =
            u64::try_from(self.reach_edges.values.len()).map_err(|_| budget.overflow_error())?;
        budget.sort(count, 12)?;
        budget.poll()?;
        self.reach_edges
            .values
            .sort_unstable_by_key(|edge| (edge.callee.0, edge.caller));

        let before = self.reach_edges.values.len();
        let mut retained = 0usize;
        for index in 0..before {
            budget.work(1)?;
            if index == 0
                || (
                    self.reach_edges.values[index - 1].callee.0,
                    self.reach_edges.values[index - 1].caller,
                ) != (
                    self.reach_edges.values[index].callee.0,
                    self.reach_edges.values[index].caller,
                )
            {
                retained = retained
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
        }
        let removed = before
            .checked_sub(retained)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(removed).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.reach_edges
            .values
            .dedup_by_key(|edge| (edge.callee.0, edge.caller));
        debug_assert_eq!(self.reach_edges.values.len(), retained);

        let mut pending = Stack::new(budget)?;
        let result = (|| {
            for function in 0..self.reaches.values.len() {
                budget.work(1)?;
                if self.reaches.values[function] {
                    pending.push(budget, function)?;
                }
            }
            while let Some(callee) = pending.pop(budget)? {
                let range = self.reach_edge_range(budget, callee)?;
                for index in range.start..range.end(budget)? {
                    budget.work(1)?;
                    let edge = self.reach_edges.values[index];
                    if edge.callee.0 as usize != callee || edge.caller >= self.reaches.values.len()
                    {
                        return Err(budget.stop_error(CompilerError::Invalidated));
                    }
                    if !self.reaches.values[edge.caller] {
                        self.reaches.values[edge.caller] = true;
                        pending.push(budget, edge.caller)?;
                    }
                }
            }
            budget.poll()
        })();
        pending.finish(budget, result)
    }

    fn reach_edge_range(
        &self,
        budget: &dyn Budget,
        callee: usize,
    ) -> Result<Segment, CompilerError> {
        let callee = u32::try_from(callee).map_err(|_| budget.overflow_error())?;
        let bound = |upper: bool| -> Result<usize, CompilerError> {
            let mut low = 0usize;
            let mut high = self.reach_edges.values.len();
            while low < high {
                budget.work(1)?;
                let middle = low + (high - low) / 2;
                let found = self.reach_edges.values[middle].callee.0;
                if found < callee || (upper && found == callee) {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            Ok(low)
        };
        let start = bound(false)?;
        let end = bound(true)?;
        budget.poll()?;
        Ok(Segment {
            start,
            len: end
                .checked_sub(start)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?,
        })
    }

    pub(super) fn reach_push(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        expr: ExprId,
    ) -> Result<(), CompilerError> {
        self.reach_pending
            .push_shallow(budget, || ReachStep { module, expr })?;
        Ok(())
    }

    pub(super) fn reach_pop(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<(ModuleId, ExprId)>, CompilerError> {
        self.reach_pending
            .pop_shallow(budget)
            .map(|step| step.map(|step| (step.module, step.expr)))
    }

    pub(super) fn map_push(
        &mut self,
        budget: &dyn Budget,
        parent: MapListId,
        key: IndexKey<'a>,
        ty: Option<TypeRef<'a>>,
        value: ValueId,
    ) -> Result<MapListId, CompilerError> {
        self.map_entries
            .push_shallow(budget, || MapEntry {
                key,
                ty,
                value,
                parent,
            })
            .map(Some)
    }

    pub(super) fn map_entry(
        &self,
        entry: MapListId,
    ) -> Option<(IndexKey<'a>, Option<TypeRef<'a>>, ValueId, MapListId)> {
        entry.map(|entry| {
            let entry = self.map_entries.values[entry];
            (entry.key, entry.ty, entry.value, entry.parent)
        })
    }

    pub(super) fn index_keys_overlap(
        &self,
        budget: &dyn Budget,
        left: IndexKey<'a>,
        right: IndexKey<'a>,
    ) -> Result<bool, CompilerError> {
        if matches!(left, IndexKey::Any) || matches!(right, IndexKey::Any) {
            budget.work(1)?;
            return Ok(true);
        }
        Ok(self.index_cmp(budget, left, right)? == Ordering::Equal)
    }

    pub(super) fn facts_start(&self, module: ModuleId, scope: Site, body: ExprId) -> ScopeFacts {
        ScopeFacts {
            module,
            scope,
            body,
            drivers: Segment {
                start: self.driver_facts.values.len(),
                len: 0,
            },
            channels: Segment {
                start: self.channel_facts.values.len(),
                len: 0,
            },
            retirements: Segment {
                start: self.retirement_facts.values.len(),
                len: 0,
            },
            unknown: Segment {
                start: self.unknown_facts.values.len(),
                len: 0,
            },
        }
    }

    fn owner_cmp(
        &self,
        budget: &dyn Budget,
        left: Owner,
        right: Owner,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        Ok(left.cmp(&right))
    }

    pub(super) fn fact_driver(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        owner: Owner,
        operation: Site,
    ) -> Result<(), CompilerError> {
        let end = facts.drivers.end(budget)?;
        if end != self.driver_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        self.driver_facts
            .push_tail_segment(budget, &mut facts.drivers, || DriverFact {
                owner,
                operation,
            })
    }

    fn channel_fact_cmp(
        &self,
        budget: &dyn Budget,
        left: ChannelFact,
        right: ChannelFact,
    ) -> Result<Ordering, CompilerError> {
        match self.channel_cmp(budget, left.channel, right.channel)? {
            Ordering::Equal => match (!left.send).cmp(&(!right.send)) {
                Ordering::Equal => self.owner_cmp(budget, left.owner, right.owner),
                ordering => Ok(ordering),
            },
            ordering => Ok(ordering),
        }
    }

    pub(super) fn fact_channel(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        value: ValueId,
        owner: Owner,
        operation: Site,
        send: bool,
    ) -> Result<(), CompilerError> {
        let (direct, unknown) = self.value_direct(budget, value)?;
        if unknown || direct.len == 0 {
            self.fact_unknown(budget, facts, UnknownKind::Channel, operation)?;
        }
        for at in 0..direct.len {
            budget.work(1)?;
            let candidate = ChannelFact {
                channel: self.direct_channel(direct, at),
                owner,
                operation,
                send,
            };
            let end = facts.channels.end(budget)?;
            if end != self.channel_facts.values.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            self.channel_facts
                .push_tail_segment(budget, &mut facts.channels, || candidate)?;
        }
        Ok(())
    }

    pub(super) fn fact_retirement(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        fact: RetirementFact,
    ) -> Result<(), CompilerError> {
        self.retirement_facts
            .push_tail_segment(budget, &mut facts.retirements, || fact)
    }

    pub(super) fn fact_unknown(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
        kind: UnknownKind,
        site: Site,
    ) -> Result<(), CompilerError> {
        let candidate = UnknownFact { kind, site };
        let end = facts.unknown.end(budget)?;
        if end != self.unknown_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        self.unknown_facts
            .push_tail_segment(budget, &mut facts.unknown, || candidate)
    }

    pub(super) fn canonicalize_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        self.canonicalize_driver_facts(budget, facts)?;
        self.canonicalize_channel_facts(budget, facts)?;
        self.canonicalize_unknown_facts(budget, facts)
    }

    fn canonicalize_driver_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        if facts.drivers.end(budget)? != self.driver_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut candidates = CanonicalCandidates::new(budget)?;
        let result = (|| {
            for index in 0..facts.drivers.len {
                budget.work(1)?;
                candidates.push(
                    budget,
                    self.driver_facts.values[facts.drivers.start + index],
                )?;
            }
            candidates.sort_by(budget, |left, right| {
                self.owner_cmp(budget, left.owner, right.owner)
            })?;
            candidates.dedup_by(budget, |left, right| Ok(left.owner == right.owner))?;
            candidates.retirement_work(budget)
        })();
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return candidates.finish(budget, Err(error)),
        };
        if let Err(error) = budget.work(retirement).and_then(|()| budget.poll()) {
            return candidates.finish(budget, Err(error));
        }
        for index in 0..candidates.len() {
            self.driver_facts.values[facts.drivers.start + index] =
                candidates.get(index).expect("canonical driver fact");
        }
        self.driver_facts
            .values
            .truncate(facts.drivers.start + candidates.len());
        facts.drivers.len = candidates.len();
        drop(candidates);
        Ok(())
    }

    fn canonicalize_channel_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        if facts.channels.end(budget)? != self.channel_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut candidates = CanonicalCandidates::new(budget)?;
        let result = (|| {
            for index in 0..facts.channels.len {
                budget.work(1)?;
                candidates.push(
                    budget,
                    self.channel_facts.values[facts.channels.start + index],
                )?;
            }
            candidates.sort_by(budget, |left, right| {
                self.channel_fact_cmp(budget, left, right)
            })?;
            candidates.dedup_by(budget, |left, right| {
                Ok(self.channel_fact_cmp(budget, left, right)? == Ordering::Equal)
            })?;
            candidates.retirement_work(budget)
        })();
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return candidates.finish(budget, Err(error)),
        };
        if let Err(error) = budget.work(retirement).and_then(|()| budget.poll()) {
            return candidates.finish(budget, Err(error));
        }
        for index in 0..candidates.len() {
            self.channel_facts.values[facts.channels.start + index] =
                candidates.get(index).expect("canonical channel fact");
        }
        self.channel_facts
            .values
            .truncate(facts.channels.start + candidates.len());
        facts.channels.len = candidates.len();
        drop(candidates);
        Ok(())
    }

    fn canonicalize_unknown_facts(
        &mut self,
        budget: &dyn Budget,
        facts: &mut ScopeFacts,
    ) -> Result<(), CompilerError> {
        if facts.unknown.end(budget)? != self.unknown_facts.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut candidates = CanonicalCandidates::new(budget)?;
        let result = (|| {
            for index in 0..facts.unknown.len {
                budget.work(1)?;
                candidates.push(
                    budget,
                    self.unknown_facts.values[facts.unknown.start + index],
                )?;
            }
            candidates.sort_by(budget, |left, right| {
                budget.work(1)?;
                Ok((left.kind as u8, left.site).cmp(&(right.kind as u8, right.site)))
            })?;
            candidates.dedup_by(budget, |left, right| {
                budget.work(1)?;
                Ok(left.kind == right.kind && left.site == right.site)
            })?;
            candidates.retirement_work(budget)
        })();
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return candidates.finish(budget, Err(error)),
        };
        if let Err(error) = budget.work(retirement).and_then(|()| budget.poll()) {
            return candidates.finish(budget, Err(error));
        }
        for index in 0..candidates.len() {
            self.unknown_facts.values[facts.unknown.start + index] =
                candidates.get(index).expect("canonical unknown fact");
        }
        self.unknown_facts
            .values
            .truncate(facts.unknown.start + candidates.len());
        facts.unknown.len = candidates.len();
        drop(candidates);
        Ok(())
    }

    pub(super) fn driver_fact(&self, facts: ScopeFacts, index: usize) -> DriverFact {
        self.driver_facts.values[facts.drivers.start + index]
    }

    pub(super) fn channel_fact(&self, facts: ScopeFacts, index: usize) -> ChannelFact {
        self.channel_facts.values[facts.channels.start + index]
    }

    pub(super) fn retirement_fact(&self, facts: ScopeFacts, index: usize) -> RetirementFact {
        self.retirement_facts.values[facts.retirements.start + index]
    }

    pub(super) fn unknown_fact(&self, facts: ScopeFacts, index: usize) -> UnknownFact {
        self.unknown_facts.values[facts.unknown.start + index]
    }
}

impl retire::Retirement for Workspace<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(WORKSPACE_SHELL_RETIREMENT)?;
        let shallow = [
            self.paths.values.len(),
            self.contexts.values.len(),
            self.known_channels.values.len(),
            self.unknown_paths.values.len(),
            self.values.values.len(),
            self.callable_targets.values.len(),
            self.callables.values.len(),
            self.envs.values.len(),
            self.return_frames.values.len(),
            self.site_stacks.values.len(),
            self.fn_stacks.values.len(),
            self.type_stacks.values.len(),
            self.nominal_stacks.values.len(),
            self.formula_params.values.len(),
            self.formulas.values.len(),
            self.struct_shapes.values.len(),
            self.enum_shapes.values.len(),
            self.cleanup_leaves.values.len(),
            self.reaches.values.len(),
            self.reach_edges.values.len(),
            self.reach_pending.values.len(),
            self.map_entries.values.len(),
            self.driver_facts.values.len(),
            self.channel_facts.values.len(),
            self.retirement_facts.values.len(),
            self.unknown_facts.values.len(),
            self.diagnostic_log.values.len(),
        ]
        .into_iter()
        .try_fold(0usize, |total, count| total.checked_add(count))
        .ok_or_else(|| budget.overflow_error())?;
        let shallow = u64::try_from(shallow).map_err(|_| budget.overflow_error())?;
        budget.work(shallow)?;
        let mut work = retire::add(budget, WORKSPACE_SHELL_RETIREMENT, shallow)?;
        work = retire::add(budget, work, self.memberships.retirement_work_in(budget)?)?;
        work = retire::add(budget, work, self.bindings.retirement_work_in(budget)?)?;
        work = retire::add(budget, work, self.value_lists.retirement_work_in(budget)?)?;
        work = retire::add(
            budget,
            work,
            self.callable_lists.retirement_work_in(budget)?,
        )?;
        for ty in &self.types.values {
            work = retire::add(budget, work, ty.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}
