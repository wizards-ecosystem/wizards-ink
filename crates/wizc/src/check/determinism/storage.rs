mod callables;
mod canonical;
mod contexts;
mod environments;
mod facts;
mod lists;
mod maps;
mod paths;
mod reach;
mod shapes;
mod stacks;
mod trie;
mod types;
mod values;

pub(super) use crate::check::arena::{Arena, Segment};
pub(super) use paths::{index_keys_overlap, text_cmp};

use crate::ast::{ExprId, PatId};
use crate::check::transaction::retire;
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{self, RetirementPermit};

use super::driver::LoopTurn;
use super::{Site, TaskOwner};
use canonical::CanonicalCandidates;
use trie::{Trie, TrieRoot};

const WORKSPACE_ARENAS: u64 = 32;
const WORKSPACE_SHELL_RETIREMENT: u64 = 1 + 2 * WORKSPACE_ARENAS;
const TRIE_CARRIERS: u64 = 10;
pub(super) const EMPTY_WORKSPACE_RETIREMENT: u64 = WORKSPACE_SHELL_RETIREMENT + 20;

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

pub(super) type LocalUpdates = Stack<LocalUpdate>;

pub(super) type BindingBatch = Stack<(u32, Binding)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ValueListEntry(ValueId);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ValueListId {
    root: TrieRoot<ValueListEntry>,
    len: u32,
}

impl ValueListId {
    pub(super) const EMPTY: Self = Self {
        root: TrieRoot::EMPTY,
        len: 0,
    };

    pub(super) const fn len(self) -> usize {
        self.len as usize
    }
}

impl Default for ValueListId {
    fn default() -> Self {
        Self::EMPTY
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct CallableListEntry(CallableValueId);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

pub(super) struct Stack<T: Copy> {
    values: Vec<T>,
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

#[derive(Clone, Copy)]
pub(super) struct LocalUpdate {
    slot: u32,
    value: ValueId,
    born: u64,
    order: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum IndexKey<'text> {
    Any,
    Int(crate::numeric::Exact),
    Bool(bool),
    Str(&'text str),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Projection<'index_key> {
    Field(u32),
    Variant(u32),
    Element(IndexKey<'index_key>),
    MapKey(IndexKey<'index_key>),
    TaskResult,
}

impl Projection<'_> {
    pub(super) const ANY_ELEMENT: Self = Self::Element(IndexKey::Any);
}

#[derive(Clone, Copy)]
pub(super) enum AggregateKind {
    Fields,
    Elements,
}

#[derive(Clone, Copy, Debug)]
struct PathNode<'head> {
    head: Projection<'head>,
    tail: PathId,
}

#[derive(Clone, Copy, Debug)]
struct ContextNode {
    parent: ContextId,
    site: Site,
    len: usize,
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
pub(super) struct Binding {
    value: ValueId,
    callable: CallableValueId,
    born: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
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

struct EnvMergeBuild {
    values: [Vec<(u32, Binding)>; 6],
    capacities: [u64; 6],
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

#[derive(Clone, Copy)]
struct ReturnFrame {
    values: ValueListId,
    env: EnvId,
    parent: ReturnStackId,
}

/// The state a non-escaping closure left its captures in, waiting for the call that was given it.
#[derive(Clone, Copy)]
struct CaptureWrite {
    module: ModuleId,
    closure: ExprId,
    env: EnvId,
}

#[derive(Clone, Copy)]
struct SiteStackNode {
    site: Site,
    context: ContextId,
    owner: TaskOwner,
    entry: EnvId,
    /// The first slot this loop's body binds, in the frame the loop runs in. Slots are declared
    /// in source order, so a later one is out of scope when the loop is entered.
    first_bound: Option<u32>,
    in_header: bool,
    broke: bool,
    breaks: EnvId,
    continues: EnvId,
    returns: ReturnStackId,
    element: Option<LoopElement>,
    parent: SiteStackId,
}

/// What a `for inout` writes back: its binding, its iterable place and that place's value.
#[derive(Clone, Copy)]
pub(super) struct LoopElement {
    pub(super) pat: PatId,
    pub(super) iterable: ExprId,
    pub(super) value: ValueId,
}

/// What a `return` needs of a loop it leaves.
#[derive(Clone, Copy)]
pub(super) struct LoopExit {
    pub(super) returns: ReturnStackId,
    pub(super) element: Option<LoopElement>,
    pub(super) parent: SiteStackId,
}

#[derive(Clone, Copy)]
struct FnStackNode {
    function: FnId,
    walk: NamedWalk,
    reentered: bool,
    through_covered: bool,
    repeat: bool,
    parent: FnStackId,
    members: TrieRoot<()>,
}

/// What a walk of one function depends on besides the function.
#[derive(Clone, Copy)]
pub(super) struct Activation {
    pub(super) owner: TaskOwner,
    pub(super) innermost_loop: Option<Site>,
    pub(super) actuals: ValueListId,
    pub(super) callables: CallableListId,
    pub(super) type_args: Segment,
}

/// A finished walk of one function on one activation. `memo` lets an equal call skip the walk;
/// `seed` lets a repeat of the walk start from its summary.
#[derive(Clone, Copy)]
pub(super) struct FinishedWalk {
    pub(super) function: FnId,
    pub(super) activation: Activation,
    pub(super) result: CallSummary,
    pub(super) summary: CallSummary,
    pub(super) plural: bool,
    pub(super) crossings: u64,
    pub(super) memo: bool,
    pub(super) seed: bool,
    pub(super) previous: Option<usize>,
}

/// One walk of a named function, with the state it replaced and may need to walk again.
#[derive(Clone, Copy)]
pub(super) struct NamedWalk {
    pub(super) context: ContextId,
    pub(super) activation: Activation,
    pub(super) suspensions: u64,
    pub(super) summary: CallSummary,
    pub(super) plural: bool,
    pub(super) spawns: u64,
    pub(super) recursive: ContextId,
    pub(super) turn: LoopTurn,
}

/// What a recursive call of a walk still in progress is taken to yield, from the turn before.
#[derive(Clone, Copy)]
pub(super) struct CallSummary {
    pub(super) returned: ValueId,
    pub(super) inout: ValueListId,
}

impl CallSummary {
    pub(super) const EMPTY: Self = Self {
        returned: None,
        inout: ValueListId::EMPTY,
    };
}

#[derive(Clone, Copy)]
pub(super) enum Recursion {
    Covered(CallSummary),
    New,
    Exhausted,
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
pub(super) struct CleanupLeaf<'ty> {
    pub(super) close: FnId,
    pub(super) path: PathId,
    pub(super) ty: TypeRef<'ty>,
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
struct MapEntry<'key> {
    key: IndexKey<'key>,
    ty: Option<TypeRef<'key>>,
    value: ValueId,
    parent: MapListId,
}

#[derive(Clone, Copy)]
pub(super) struct DriverFact {
    pub(super) owner: TaskOwner,
    pub(super) operation: Site,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ChannelRole {
    Send,
    Receive,
}

#[derive(Clone, Copy)]
pub(super) struct ChannelFact {
    pub(super) channel: ChannelId,
    pub(super) owner: TaskOwner,
    pub(super) operation: Site,
    pub(super) role: ChannelRole,
}

/// A channel sent a value whose cleanup exercises authority, or one drained to `None`.
#[derive(Clone, Copy)]
pub(super) enum RetirementFact {
    Sent {
        channel: ChannelId,
        close: FnId,
        operation: Site,
    },
    Drained(ChannelId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UnknownKind {
    Channel,
    Call,
    Cleanup,
}

/// A channel a binding from outside the loop still holds at the end of a turn.
#[derive(Clone, Copy)]
struct CarriedFact {
    channel: ChannelId,
    body: Site,
}

#[derive(Clone, Copy)]
pub(super) struct UnknownFact {
    pub(super) kind: UnknownKind,
    pub(super) site: Site,
}

#[derive(Clone, Copy)]
pub(super) enum TypeRef<'ty> {
    Borrowed(&'ty Ty),
    Stored(usize),
}

pub(super) struct Workspace<'paths> {
    paths: Arena<PathNode<'paths>>,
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
    capture_writes: Arena<CaptureWrite>,
    finished_walks: Arena<FinishedWalk>,
    finished_log: Arena<usize>,
    finished_heads: Trie<usize>,
    finished_root: TrieRoot<usize>,
    callable_lists: Trie<CallableListEntry>,
    site_stacks: Arena<SiteStackNode>,
    fn_stacks: Arena<FnStackNode>,
    memberships: Trie<()>,
    type_stacks: Arena<TypeStackNode>,
    nominal_stacks: Arena<NominalStackNode>,
    types: Arena<Ty>,
    formula_params: Arena<u32>,
    formulas: Arena<ChannelFormula>,
    struct_shapes: Arena<usize>,
    enum_shapes: Arena<usize>,
    cleanup_leaves: Arena<CleanupLeaf<'paths>>,
    reaches: Arena<bool>,
    reach_edges: Arena<ReachEdge>,
    reach_pending: Arena<ReachStep>,
    map_entries: Arena<MapEntry<'paths>>,
    driver_facts: Arena<DriverFact>,
    channel_facts: Arena<ChannelFact>,
    retirement_facts: Arena<RetirementFact>,
    unknown_facts: Arena<UnknownFact>,
    carried_facts: Arena<CarriedFact>,
    diagnostic_log: Arena<ModuleId>,
    unknown_value: ValueId,
    unknown_callable: CallableValueId,
}

impl Workspace<'_> {
    #[cfg(test)]
    pub(super) fn stored_types(&self) -> &[Ty] {
        &self.types.values
    }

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
            capture_writes: Arena::new(),
            finished_walks: Arena::new(),
            finished_log: Arena::new(),
            finished_heads: Trie::new(),
            finished_root: TrieRoot::EMPTY,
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
            carried_facts: Arena::new(),
            diagnostic_log: Arena::new(),
            unknown_value: None,
            unknown_callable: None,
        })
    }

    #[cfg(test)]
    fn value_list_entry_count(&self) -> usize {
        self.value_lists.leaf_count()
    }

    #[cfg(test)]
    fn callable_list_entry_count(&self) -> usize {
        self.callable_lists.leaf_count()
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
            self.capture_writes.values.len(),
            self.finished_walks.values.len(),
            self.finished_log.values.len(),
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
            self.carried_facts.values.len(),
            self.diagnostic_log.values.len(),
        ]
        .into_iter()
        .try_fold(0usize, usize::checked_add)
        .ok_or_else(|| budget.overflow_error())?;
        let shallow = u64::try_from(shallow).map_err(|_| budget.overflow_error())?;
        budget.work(shallow)?;
        let mut work = retire::add(budget, WORKSPACE_SHELL_RETIREMENT, shallow)?;
        work = retire::add(budget, work, self.memberships.retirement_work_in(budget)?)?;
        work = retire::add(
            budget,
            work,
            self.finished_heads.retirement_work_in(budget)?,
        )?;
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

impl LocalUpdates {
    pub(super) fn push_update(
        &mut self,
        budget: &dyn Budget,
        slot: u32,
        value: ValueId,
        born: u64,
    ) -> Result<(), CompilerError> {
        let order = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        self.push(
            budget,
            LocalUpdate {
                slot,
                value,
                born,
                order,
            },
        )
    }

    fn canonicalize(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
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
}

impl BindingBatch {
    pub(super) fn push_capture(
        &mut self,
        budget: &dyn Budget,
        value: ValueId,
        callable: CallableValueId,
    ) -> Result<(), CompilerError> {
        let key = u32::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        self.push(
            budget,
            (
                key,
                Binding {
                    value,
                    callable,
                    born: None,
                },
            ),
        )
    }
}
