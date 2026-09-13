use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};
use std::sync::Arc;

use crate::compiler_control::materialize::{
    Budget, Prepaid, RetirementPermit, reserve_map, reserve_vec, text_eq,
};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};
use crate::lower::Lowered;
use crate::project::ModuleData;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

const MAX_PHASE_NODES: usize = 4;
const MAP_KEY_BYTES: u64 = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct SourceKey {
    pub(super) file: Arc<str>,
    pub(super) text: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ModuleKey {
    pub(super) name: Arc<str>,
    pub(super) original_path: Arc<str>,
    pub(super) source: SourceKey,
    pub(super) is_prelude: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ProgramKey {
    pub(super) modules: Arc<[ModuleKey]>,
    pub(super) entry: usize,
    pub(super) implicit_prelude: Option<ModuleKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum PhaseKey {
    Lex(SourceKey),
    Parse(SourceKey),
    Lower(SourceKey),
    Analyze(ModuleKey),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AnalysisPurpose {
    Check,
    ImportDiscovery,
    Speculation { selection: Arc<str> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AnalysisRole {
    pub(crate) root: Arc<str>,
    pub(crate) purpose: AnalysisPurpose,
}

#[derive(Clone)]
pub(super) enum PhaseValue {
    Lex(Arc<Lexed>),
    Parse(Arc<Parsed>),
    Lower(Arc<Lowered>),
    Analyze(Arc<ModuleData>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhaseKind {
    Lex,
    Parse,
    Lower,
    Analyze,
}

impl PhaseValue {
    fn kind(&self) -> PhaseKind {
        match self {
            Self::Lex(_) => PhaseKind::Lex,
            Self::Parse(_) => PhaseKind::Parse,
            Self::Lower(_) => PhaseKind::Lower,
            Self::Analyze(_) => PhaseKind::Analyze,
        }
    }
}

impl PhaseKey {
    fn kind(&self) -> PhaseKind {
        match self {
            Self::Lex(_) => PhaseKind::Lex,
            Self::Parse(_) => PhaseKind::Parse,
            Self::Lower(_) => PhaseKind::Lower,
            Self::Analyze(_) => PhaseKind::Analyze,
        }
    }
}

pub(super) struct CompletedPhase {
    pub(super) key: PhaseKey,
    pub(super) value: PhaseValue,
    pub(super) exclusive: CompilerUsage,
    pub(super) dependencies: PhaseDependencies,
}

pub(super) enum PhaseDependencies {
    Lex,
    Parse {
        lex: Arc<CompletedPhase>,
    },
    Lower {
        lex: Arc<CompletedPhase>,
        parse: Arc<CompletedPhase>,
    },
    Analyze {
        lower: Arc<CompletedPhase>,
    },
}

impl PhaseDependencies {
    fn kind(&self) -> PhaseKind {
        match self {
            Self::Lex => PhaseKind::Lex,
            Self::Parse { .. } => PhaseKind::Parse,
            Self::Lower { .. } => PhaseKind::Lower,
            Self::Analyze { .. } => PhaseKind::Analyze,
        }
    }
}

pub(super) struct Ledger {
    control: CompilerControl,
    indexes: RoleIndexes,
    entries: Vec<Entry>,
    entries_capacity: u64,
    brand: Arc<()>,
}

pub(super) struct PhaseAccount {
    brand: Arc<()>,
    index: usize,
}

#[derive(Default)]
struct RoleIndexes {
    buckets: HashMap<u64, RoleBucket>,
    capacity: u64,
}

#[derive(Default)]
struct RoleBucket {
    values: Vec<RoleEntry>,
    capacity: u64,
}

struct RoleEntry {
    role: AnalysisRole,
    phases: PhaseIndexes,
}

#[derive(Default)]
struct PhaseIndexes {
    buckets: HashMap<u64, PhaseBucket>,
    capacity: u64,
}

#[derive(Default)]
struct PhaseBucket {
    values: Vec<PhaseIndex>,
    capacity: u64,
}

struct PhaseIndex {
    key: PhaseKey,
    index: usize,
}

#[derive(Default)]
struct Entry {
    charged: CompilerUsage,
    completed: Option<Arc<CompletedPhase>>,
    begun: bool,
}

#[derive(Clone, Copy)]
struct RoleSearch {
    hash: u64,
    bucket_exists: bool,
    position: Option<usize>,
}

#[derive(Clone, Copy)]
struct PhaseSearch {
    hash: u64,
    bucket_exists: bool,
    index: Option<usize>,
}

struct Fingerprint<'a> {
    budget: &'a dyn Budget,
    state: DefaultHasher,
}

impl Fingerprint<'_> {
    fn number(&mut self, value: u64) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        self.state.write_u64(value);
        Ok(())
    }

    fn text(&mut self, value: &str) -> Result<(), CompilerError> {
        self.number(u64::try_from(value.len()).map_err(|_| self.budget.overflow_error())?)?;
        for bytes in value.as_bytes().chunks(64) {
            self.budget.work(bytes.len() as u64)?;
            self.state.write(bytes);
        }
        Ok(())
    }

    fn source(&mut self, source: &SourceKey) -> Result<(), CompilerError> {
        self.text(&source.file)?;
        self.text(&source.text)
    }

    fn module(&mut self, module: &ModuleKey) -> Result<(), CompilerError> {
        self.text(&module.name)?;
        self.text(&module.original_path)?;
        self.source(&module.source)?;
        self.number(u64::from(u8::from(module.is_prelude)))
    }

    fn finish(self) -> Result<u64, CompilerError> {
        self.budget.work(1)?;
        let value = self.state.finish();
        self.budget.poll()?;
        Ok(value)
    }
}

fn fingerprint_role(budget: &dyn Budget, role: &AnalysisRole) -> Result<u64, CompilerError> {
    budget.work(1)?;
    let mut hash = Fingerprint {
        budget,
        state: DefaultHasher::new(),
    };
    hash.text(&role.root)?;
    match &role.purpose {
        AnalysisPurpose::Check => hash.number(0)?,
        AnalysisPurpose::ImportDiscovery => hash.number(1)?,
        AnalysisPurpose::Speculation { selection } => {
            hash.number(2)?;
            hash.text(selection)?;
        }
    }
    hash.finish()
}

fn fingerprint_phase(budget: &dyn Budget, key: &PhaseKey) -> Result<u64, CompilerError> {
    budget.work(1)?;
    let mut hash = Fingerprint {
        budget,
        state: DefaultHasher::new(),
    };
    match key {
        PhaseKey::Lex(source) => {
            hash.number(0)?;
            hash.source(source)?;
        }
        PhaseKey::Parse(source) => {
            hash.number(1)?;
            hash.source(source)?;
        }
        PhaseKey::Lower(source) => {
            hash.number(2)?;
            hash.source(source)?;
        }
        PhaseKey::Analyze(module) => {
            hash.number(3)?;
            hash.module(module)?;
        }
    }
    hash.finish()
}

fn same_scalar<T: Eq>(budget: &dyn Budget, left: T, right: T) -> Result<bool, CompilerError> {
    budget.work(1)?;
    Ok(left == right)
}

fn same_source(
    budget: &dyn Budget,
    left: &SourceKey,
    right: &SourceKey,
) -> Result<bool, CompilerError> {
    Ok(text_eq(budget, &left.file, &right.file)? && text_eq(budget, &left.text, &right.text)?)
}

fn same_module(
    budget: &dyn Budget,
    left: &ModuleKey,
    right: &ModuleKey,
) -> Result<bool, CompilerError> {
    Ok(text_eq(budget, &left.name, &right.name)?
        && text_eq(budget, &left.original_path, &right.original_path)?
        && same_source(budget, &left.source, &right.source)?
        && same_scalar(budget, left.is_prelude, right.is_prelude)?)
}

fn same_phase_key(
    budget: &dyn Budget,
    left: &PhaseKey,
    right: &PhaseKey,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    match (left, right) {
        (PhaseKey::Lex(left), PhaseKey::Lex(right))
        | (PhaseKey::Parse(left), PhaseKey::Parse(right))
        | (PhaseKey::Lower(left), PhaseKey::Lower(right)) => same_source(budget, left, right),
        (PhaseKey::Analyze(left), PhaseKey::Analyze(right)) => same_module(budget, left, right),
        _ => Ok(false),
    }
}

fn same_role(
    budget: &dyn Budget,
    left: &AnalysisRole,
    right: &AnalysisRole,
) -> Result<bool, CompilerError> {
    if !text_eq(budget, &left.root, &right.root)? {
        return Ok(false);
    }
    budget.work(1)?;
    match (&left.purpose, &right.purpose) {
        (AnalysisPurpose::Check, AnalysisPurpose::Check)
        | (AnalysisPurpose::ImportDiscovery, AnalysisPurpose::ImportDiscovery) => Ok(true),
        (
            AnalysisPurpose::Speculation { selection: left },
            AnalysisPurpose::Speculation { selection: right },
        ) => text_eq(budget, left, right),
        _ => Ok(false),
    }
}

fn same_usage(
    budget: &dyn Budget,
    left: CompilerUsage,
    right: CompilerUsage,
) -> Result<bool, CompilerError> {
    budget.work(8)?;
    Ok(left == right)
}

fn invalid<T>(budget: &dyn Budget) -> Result<T, CompilerError> {
    Err(budget.stop_error(CompilerError::Invalidated))
}

fn validate_node(budget: &dyn Budget, node: &CompletedPhase) -> Result<(), CompilerError> {
    if !same_scalar(budget, node.key.kind(), node.value.kind())? {
        return invalid(budget);
    }
    if !same_scalar(budget, node.key.kind(), node.dependencies.kind())? {
        return invalid(budget);
    }
    match &node.key {
        PhaseKey::Lex(_) => {}
        PhaseKey::Parse(source) => {
            let PhaseDependencies::Parse { lex } = &node.dependencies else {
                unreachable!("validated parser dependency topology")
            };
            if !same_scalar(budget, lex.key.kind(), PhaseKind::Lex)? {
                return invalid(budget);
            }
            let PhaseKey::Lex(dependency) = &lex.key else {
                unreachable!("validated lexical dependency kind")
            };
            if !same_source(budget, source, dependency)? {
                return invalid(budget);
            }
        }
        PhaseKey::Lower(source) => {
            let PhaseDependencies::Lower { lex, parse } = &node.dependencies else {
                unreachable!("validated lowering dependency topology")
            };
            if !same_scalar(budget, lex.key.kind(), PhaseKind::Lex)?
                || !same_scalar(budget, parse.key.kind(), PhaseKind::Parse)?
            {
                return invalid(budget);
            }
            let (PhaseKey::Lex(lex), PhaseKey::Parse(parse)) = (&lex.key, &parse.key) else {
                unreachable!("validated lowering dependency kinds")
            };
            if !same_source(budget, source, lex)? || !same_source(budget, source, parse)? {
                return invalid(budget);
            }
        }
        PhaseKey::Analyze(module) => {
            let PhaseDependencies::Analyze { lower } = &node.dependencies else {
                unreachable!("validated analysis dependency topology")
            };
            if !same_scalar(budget, lower.key.kind(), PhaseKind::Lower)? {
                return invalid(budget);
            }
            let PhaseKey::Lower(source) = &lower.key else {
                unreachable!("validated lowering dependency kind")
            };
            if !same_source(budget, &module.source, source)? {
                return invalid(budget);
            }
        }
    }
    Ok(())
}

fn same_dependency(
    budget: &dyn Budget,
    left: &CompletedPhase,
    right: &CompletedPhase,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    same_phase_key(budget, &left.key, &right.key)
}

fn same_dependencies(
    budget: &dyn Budget,
    left: &PhaseDependencies,
    right: &PhaseDependencies,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, left.kind(), right.kind())? {
        return Ok(false);
    }
    match (left, right) {
        (PhaseDependencies::Lex, PhaseDependencies::Lex) => Ok(true),
        (PhaseDependencies::Parse { lex: left }, PhaseDependencies::Parse { lex: right })
        | (
            PhaseDependencies::Analyze { lower: left },
            PhaseDependencies::Analyze { lower: right },
        ) => same_dependency(budget, left, right),
        (
            PhaseDependencies::Lower {
                lex: left_lex,
                parse: left_parse,
            },
            PhaseDependencies::Lower {
                lex: right_lex,
                parse: right_parse,
            },
        ) => {
            if !same_dependency(budget, left_lex, right_lex)? {
                return Ok(false);
            }
            same_dependency(budget, left_parse, right_parse)
        }
        _ => Ok(false),
    }
}

fn same_summary(
    budget: &dyn Budget,
    left: &CompletedPhase,
    right: &CompletedPhase,
) -> Result<bool, CompilerError> {
    if !same_phase_key(budget, &left.key, &right.key)?
        || !same_scalar(budget, left.value.kind(), right.value.kind())?
        || !same_usage(budget, left.exclusive, right.exclusive)?
    {
        return Ok(false);
    }
    same_dependencies(budget, &left.dependencies, &right.dependencies)
}

impl RoleIndexes {
    fn search(
        &self,
        budget: &dyn Budget,
        role: &AnalysisRole,
    ) -> Result<RoleSearch, CompilerError> {
        let hash = fingerprint_role(budget, role)?;
        budget.lookup(MAP_KEY_BYTES)?;
        let Some(bucket) = self.buckets.get(&hash) else {
            budget.poll()?;
            return Ok(RoleSearch {
                hash,
                bucket_exists: false,
                position: None,
            });
        };
        for (position, entry) in bucket.values.iter().enumerate() {
            budget.work(1)?;
            if same_role(budget, &entry.role, role)? {
                budget.poll()?;
                return Ok(RoleSearch {
                    hash,
                    bucket_exists: true,
                    position: Some(position),
                });
            }
        }
        budget.poll()?;
        Ok(RoleSearch {
            hash,
            bucket_exists: true,
            position: None,
        })
    }
}

impl PhaseIndexes {
    fn search(&self, budget: &dyn Budget, key: &PhaseKey) -> Result<PhaseSearch, CompilerError> {
        let hash = fingerprint_phase(budget, key)?;
        self.search_hash(budget, key, hash)
    }

    fn search_hash(
        &self,
        budget: &dyn Budget,
        key: &PhaseKey,
        hash: u64,
    ) -> Result<PhaseSearch, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        let Some(bucket) = self.buckets.get(&hash) else {
            budget.poll()?;
            return Ok(PhaseSearch {
                hash,
                bucket_exists: false,
                index: None,
            });
        };
        for entry in &bucket.values {
            budget.work(1)?;
            if same_phase_key(budget, &entry.key, key)? {
                budget.poll()?;
                return Ok(PhaseSearch {
                    hash,
                    bucket_exists: true,
                    index: Some(entry.index),
                });
            }
        }
        budget.poll()?;
        Ok(PhaseSearch {
            hash,
            bucket_exists: true,
            index: None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlanState {
    Visiting,
    Finished,
}

#[derive(Clone, Copy)]
enum PlanTarget {
    New { bucket_exists: bool },
    Incomplete { index: usize },
    Complete { index: usize },
}

struct PlanNode<'a> {
    node: &'a Arc<CompletedPhase>,
    hash: u64,
    state: PlanState,
    target: PlanTarget,
    remaining: CompilerUsage,
}

#[derive(Clone, Copy)]
enum Visit<'a> {
    Enter(&'a Arc<CompletedPhase>),
    Finish(usize),
}

struct GraphPlan<'a> {
    nodes: [Option<PlanNode<'a>>; MAX_PHASE_NODES],
    node_len: usize,
    stack: [Option<Visit<'a>>; MAX_PHASE_NODES],
    stack_len: usize,
    commits: [Option<usize>; MAX_PHASE_NODES],
    commit_len: usize,
    remaining: CompilerUsage,
}

impl<'a> GraphPlan<'a> {
    fn new(root: &'a Arc<CompletedPhase>) -> Self {
        let mut plan = Self {
            nodes: std::array::from_fn(|_| None),
            node_len: 0,
            stack: std::array::from_fn(|_| None),
            stack_len: 0,
            commits: [None; MAX_PHASE_NODES],
            commit_len: 0,
            remaining: CompilerUsage::default(),
        };
        plan.stack[0] = Some(Visit::Enter(root));
        plan.stack_len = 1;
        plan
    }

    fn push(&mut self, budget: &dyn Budget, visit: Visit<'a>) -> Result<(), CompilerError> {
        if self.stack_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        self.stack[self.stack_len] = Some(visit);
        self.stack_len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<Visit<'a>> {
        self.stack_len = self.stack_len.checked_sub(1)?;
        self.stack[self.stack_len].take()
    }

    fn append_node(
        &mut self,
        budget: &dyn Budget,
        node: PlanNode<'a>,
    ) -> Result<usize, CompilerError> {
        if self.node_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        let index = self.node_len;
        self.nodes[index] = Some(node);
        self.node_len += 1;
        Ok(index)
    }

    fn append_commit(&mut self, budget: &dyn Budget, index: usize) -> Result<(), CompilerError> {
        if self.commit_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        self.commits[self.commit_len] = Some(index);
        self.commit_len += 1;
        self.remaining = self
            .remaining
            .checked_add(self.nodes[index].as_ref().unwrap().remaining)
            .ok_or_else(|| budget.overflow_error())?;
        Ok(())
    }
}

struct NewRecord<'a> {
    key: &'a PhaseKey,
    hash: u64,
    index: usize,
    bucket_exists: bool,
}

struct PendingGroup {
    hash: u64,
    bucket_exists: bool,
    records: [Option<Prepaid<PhaseIndex>>; MAX_PHASE_NODES],
    len: usize,
}

impl PendingGroup {
    fn new(hash: u64, bucket_exists: bool) -> Self {
        Self {
            hash,
            bucket_exists,
            records: std::array::from_fn(|_| None),
            len: 0,
        }
    }

    fn push(&mut self, record: Prepaid<PhaseIndex>) {
        self.records[self.len] = Some(record);
        self.len += 1;
    }
}

#[allow(
    clippy::large_enum_variant,
    reason = "variants retain one bounded, precharged publication plan"
)]
enum PreparedPhaseGroup {
    Existing {
        hash: u64,
        capacity: u64,
        records: [Option<Prepaid<PhaseIndex>>; MAX_PHASE_NODES],
        len: usize,
    },
    New {
        hash: u64,
        bucket: Prepaid<PhaseBucket>,
    },
}

#[allow(
    clippy::large_enum_variant,
    reason = "variants retain one bounded, precharged publication plan"
)]
enum PreparedIndexes {
    ExistingRole {
        role_hash: u64,
        role_position: usize,
        phase_capacity: u64,
        groups: [Option<PreparedPhaseGroup>; MAX_PHASE_NODES],
        group_len: usize,
    },
    ExistingRoleBucket {
        role_hash: u64,
        capacity: u64,
        entry: Prepaid<RoleEntry>,
    },
    NewRoleBucket {
        role_hash: u64,
        role_capacity: u64,
        bucket: Prepaid<RoleBucket>,
    },
}

impl PreparedIndexes {
    fn commit_map_operations(&self) -> usize {
        match self {
            Self::ExistingRole { group_len, .. } => 1 + group_len,
            Self::ExistingRoleBucket { .. } | Self::NewRoleBucket { .. } => 1,
        }
    }
}

enum PreparedEntry {
    Existing {
        index: usize,
        exclusive: CompilerUsage,
        completed: Prepaid<Arc<CompletedPhase>>,
    },
    New(Prepaid<Entry>),
}

enum PreparedResult {
    Incoming,
    Retained(Prepaid<Arc<CompletedPhase>>),
}

struct PreparedAdmission {
    entries: [Option<PreparedEntry>; MAX_PHASE_NODES],
    entry_len: usize,
    entries_capacity: u64,
    indexes: Option<PreparedIndexes>,
    result: PreparedResult,
}

#[allow(
    clippy::large_enum_variant,
    reason = "variants retain one bounded, precharged publication plan"
)]
enum PreparedBegin {
    Existing {
        account: PhaseAccount,
        index: usize,
    },
    New {
        account: PhaseAccount,
        entry: Prepaid<Entry>,
        entries_capacity: u64,
        indexes: PreparedIndexes,
    },
}

fn phase_index_retirement_work(key: &PhaseKey) -> u64 {
    match key {
        PhaseKey::Lex(_) | PhaseKey::Parse(_) | PhaseKey::Lower(_) => 3,
        PhaseKey::Analyze(_) => 5,
    }
}

fn role_entry_retirement_work(role: &AnalysisRole) -> u64 {
    match &role.purpose {
        AnalysisPurpose::Check | AnalysisPurpose::ImportDiscovery => 2,
        AnalysisPurpose::Speculation { .. } => 3,
    }
}

impl Ledger {
    pub(super) fn new(control: CompilerControl) -> Self {
        Self {
            control,
            indexes: RoleIndexes::default(),
            entries: Vec::new(),
            entries_capacity: 0,
            brand: Arc::new(()),
        }
    }

    pub(super) fn lookup(
        &self,
        role: &AnalysisRole,
        key: &PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        let control = self.control.clone();
        self.lookup_with(&control, role, key)
    }

    fn lookup_with(
        &self,
        budget: &dyn Budget,
        role: &AnalysisRole,
        key: &PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        budget.poll()?;
        let role = self.indexes.search(budget, role)?;
        let Some(position) = role.position else {
            budget.poll()?;
            return Ok(None);
        };
        budget.lookup(MAP_KEY_BYTES)?;
        let role = &self
            .indexes
            .buckets
            .get(&role.hash)
            .expect("prepared role bucket exists")
            .values[position];
        let phase = role.phases.search(budget, key)?;
        let Some(index) = phase.index else {
            budget.poll()?;
            return Ok(None);
        };
        budget.work(1)?;
        let Some(completed) = self.entries[index].completed.as_ref() else {
            budget.poll()?;
            return Ok(None);
        };
        let retained = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(completed));
        budget.poll()?;
        Ok(Some(retained.into_inner()))
    }

    fn existing_role<'a>(
        &'a self,
        budget: &dyn Budget,
        search: RoleSearch,
    ) -> Result<Option<&'a RoleEntry>, CompilerError> {
        let Some(position) = search.position else {
            return Ok(None);
        };
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(Some(
            &self
                .indexes
                .buckets
                .get(&search.hash)
                .expect("searched role bucket exists")
                .values[position],
        ))
    }

    fn prepare_graph<'a>(
        &self,
        budget: &dyn Budget,
        role: RoleSearch,
        root: &'a Arc<CompletedPhase>,
    ) -> Result<GraphPlan<'a>, CompilerError> {
        let role_entry = self.existing_role(budget, role)?;
        let mut plan = GraphPlan::new(root);
        while let Some(visit) = plan.pop() {
            budget.poll()?;
            match visit {
                Visit::Enter(node) => {
                    validate_node(budget, node)?;
                    let hash = fingerprint_phase(budget, &node.key)?;
                    let mut repeated = None;
                    for (index, previous) in plan.nodes.iter().take(plan.node_len).enumerate() {
                        let previous = previous.as_ref().unwrap();
                        budget.work(1)?;
                        if previous.hash == hash
                            && same_phase_key(budget, &previous.node.key, &node.key)?
                        {
                            repeated = Some(index);
                            break;
                        }
                    }
                    if let Some(index) = repeated {
                        let previous = plan.nodes[index].as_ref().unwrap();
                        if previous.state == PlanState::Visiting {
                            return invalid(budget);
                        }
                        if !Arc::ptr_eq(previous.node, node)
                            && !same_summary(budget, previous.node, node)?
                        {
                            return invalid(budget);
                        }
                        continue;
                    }

                    let search = match role_entry {
                        Some(role) => role.phases.search_hash(budget, &node.key, hash)?,
                        None => PhaseSearch {
                            hash,
                            bucket_exists: false,
                            index: None,
                        },
                    };
                    let (target, remaining, recurse) = if let Some(index) = search.index {
                        budget.work(1)?;
                        let entry = self
                            .entries
                            .get(index)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        if let Some(completed) = &entry.completed {
                            if Arc::ptr_eq(completed, node) {
                                (
                                    PlanTarget::Complete { index },
                                    CompilerUsage::default(),
                                    false,
                                )
                            } else if same_summary(budget, completed, node)? {
                                (
                                    PlanTarget::Complete { index },
                                    CompilerUsage::default(),
                                    true,
                                )
                            } else {
                                return invalid(budget);
                            }
                        } else {
                            let Some(remaining) = node.exclusive.checked_sub(entry.charged) else {
                                return invalid(budget);
                            };
                            (PlanTarget::Incomplete { index }, remaining, true)
                        }
                    } else {
                        (
                            PlanTarget::New {
                                bucket_exists: search.bucket_exists,
                            },
                            node.exclusive,
                            true,
                        )
                    };
                    let index = plan.append_node(
                        budget,
                        PlanNode {
                            node,
                            hash,
                            state: if recurse {
                                PlanState::Visiting
                            } else {
                                PlanState::Finished
                            },
                            target,
                            remaining,
                        },
                    )?;
                    if !recurse {
                        continue;
                    }
                    plan.push(budget, Visit::Finish(index))?;
                    match &node.dependencies {
                        PhaseDependencies::Lex => {}
                        PhaseDependencies::Parse { lex } => {
                            plan.push(budget, Visit::Enter(lex))?;
                        }
                        PhaseDependencies::Lower { lex, parse } => {
                            plan.push(budget, Visit::Enter(parse))?;
                            plan.push(budget, Visit::Enter(lex))?;
                        }
                        PhaseDependencies::Analyze { lower } => {
                            plan.push(budget, Visit::Enter(lower))?;
                        }
                    }
                }
                Visit::Finish(index) => {
                    let target = plan.nodes[index].as_ref().unwrap().target;
                    plan.nodes[index].as_mut().unwrap().state = PlanState::Finished;
                    if matches!(
                        target,
                        PlanTarget::New { .. } | PlanTarget::Incomplete { .. }
                    ) {
                        plan.append_commit(budget, index)?;
                    }
                }
            }
        }
        budget.poll()?;
        Ok(plan)
    }

    fn prepare_indexes(
        &mut self,
        budget: &dyn Budget,
        role: &AnalysisRole,
        role_search: RoleSearch,
        records: &[Option<NewRecord<'_>>; MAX_PHASE_NODES],
        record_len: usize,
    ) -> Result<Option<PreparedIndexes>, CompilerError> {
        if record_len == 0 {
            return Ok(None);
        }
        let mut groups: [Option<PendingGroup>; MAX_PHASE_NODES] = std::array::from_fn(|_| None);
        let mut group_len = 0;
        for record in records.iter().take(record_len) {
            let record = record.as_ref().unwrap();
            let owner = RetirementPermit::new(budget, phase_index_retirement_work(record.key))?
                .create(|| PhaseIndex {
                    key: record.key.clone(),
                    index: record.index,
                });
            let mut group = None;
            for (index, candidate) in groups.iter().take(group_len).enumerate() {
                budget.work(1)?;
                if candidate.as_ref().unwrap().hash == record.hash {
                    group = Some(index);
                    break;
                }
            }
            let group = group.unwrap_or_else(|| {
                let index = group_len;
                groups[index] = Some(PendingGroup::new(record.hash, record.bucket_exists));
                group_len += 1;
                index
            });
            groups[group].as_mut().unwrap().push(owner);
        }

        if let Some(role_position) = role_search.position {
            budget.lookup(MAP_KEY_BYTES)?;
            let role_entry = &mut self
                .indexes
                .buckets
                .get_mut(&role_search.hash)
                .expect("searched role bucket exists")
                .values[role_position];
            let missing = groups
                .iter()
                .take(group_len)
                .filter(|group| !group.as_ref().unwrap().bucket_exists)
                .count();
            let required = role_entry
                .phases
                .buckets
                .len()
                .checked_add(missing)
                .ok_or_else(|| budget.overflow_error())?;
            let mut phase_capacity = role_entry.phases.capacity;
            reserve_map(
                budget,
                &mut role_entry.phases.buckets,
                &mut phase_capacity,
                required,
            )?;
            let mut prepared: [Option<PreparedPhaseGroup>; MAX_PHASE_NODES] =
                std::array::from_fn(|_| None);
            for (prepared, group) in prepared.iter_mut().zip(groups.iter_mut()).take(group_len) {
                let mut group = group.take().unwrap();
                *prepared = Some(if group.bucket_exists {
                    budget.lookup(MAP_KEY_BYTES)?;
                    let bucket = role_entry
                        .phases
                        .buckets
                        .get_mut(&group.hash)
                        .expect("searched phase bucket exists");
                    let required = bucket
                        .values
                        .len()
                        .checked_add(group.len)
                        .ok_or_else(|| budget.overflow_error())?;
                    let mut capacity = bucket.capacity;
                    reserve_vec(budget, &mut bucket.values, &mut capacity, required)?;
                    PreparedPhaseGroup::Existing {
                        hash: group.hash,
                        capacity,
                        records: group.records,
                        len: group.len,
                    }
                } else {
                    let mut bucket = RetirementPermit::new(budget, 1)?.create(PhaseBucket::default);
                    let mut capacity = bucket.as_mut().capacity;
                    reserve_vec(
                        budget,
                        &mut bucket.as_mut().values,
                        &mut capacity,
                        group.len,
                    )?;
                    bucket.as_mut().capacity = capacity;
                    for record in group.records.iter_mut().take(group.len) {
                        bucket
                            .as_mut()
                            .values
                            .push(record.take().unwrap().into_inner());
                    }
                    PreparedPhaseGroup::New {
                        hash: group.hash,
                        bucket,
                    }
                });
            }
            return Ok(Some(PreparedIndexes::ExistingRole {
                role_hash: role_search.hash,
                role_position,
                phase_capacity,
                groups: prepared,
                group_len,
            }));
        }

        let mut phases = PhaseIndexes::default();
        let mut phase_capacity = phases.capacity;
        reserve_map(budget, &mut phases.buckets, &mut phase_capacity, group_len)?;
        phases.capacity = phase_capacity;
        for group in groups.iter_mut().take(group_len) {
            let mut group = group.take().unwrap();
            let mut bucket = RetirementPermit::new(budget, 1)?.create(PhaseBucket::default);
            let mut capacity = bucket.as_mut().capacity;
            reserve_vec(
                budget,
                &mut bucket.as_mut().values,
                &mut capacity,
                group.len,
            )?;
            bucket.as_mut().capacity = capacity;
            for record in group.records.iter_mut().take(group.len) {
                bucket
                    .as_mut()
                    .values
                    .push(record.take().unwrap().into_inner());
            }
            budget.lookup(MAP_KEY_BYTES)?;
            phases.buckets.insert(group.hash, bucket.into_inner());
        }
        let entry =
            RetirementPermit::new(budget, role_entry_retirement_work(role))?.create(|| RoleEntry {
                role: role.clone(),
                phases,
            });
        if role_search.bucket_exists {
            budget.lookup(MAP_KEY_BYTES)?;
            let bucket = self
                .indexes
                .buckets
                .get_mut(&role_search.hash)
                .expect("searched role bucket exists");
            let required = bucket
                .values
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            let mut capacity = bucket.capacity;
            reserve_vec(budget, &mut bucket.values, &mut capacity, required)?;
            Ok(Some(PreparedIndexes::ExistingRoleBucket {
                role_hash: role_search.hash,
                capacity,
                entry,
            }))
        } else {
            let required = self
                .indexes
                .buckets
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            let mut role_capacity = self.indexes.capacity;
            reserve_map(
                budget,
                &mut self.indexes.buckets,
                &mut role_capacity,
                required,
            )?;
            let mut bucket = RetirementPermit::new(budget, 1)?.create(RoleBucket::default);
            let mut capacity = bucket.as_mut().capacity;
            reserve_vec(budget, &mut bucket.as_mut().values, &mut capacity, 1)?;
            bucket.as_mut().capacity = capacity;
            bucket.as_mut().values.push(entry.into_inner());
            Ok(Some(PreparedIndexes::NewRoleBucket {
                role_hash: role_search.hash,
                role_capacity,
                bucket,
            }))
        }
    }

    fn prepay_commit_maps(
        budget: &dyn Budget,
        indexes: Option<&PreparedIndexes>,
    ) -> Result<(), CompilerError> {
        if let Some(indexes) = indexes {
            for _ in 0..indexes.commit_map_operations() {
                budget.lookup(MAP_KEY_BYTES)?;
            }
        }
        Ok(())
    }

    fn prepare_admission(
        &mut self,
        budget: &dyn Budget,
        role: &AnalysisRole,
        root: &Arc<CompletedPhase>,
    ) -> Result<PreparedAdmission, CompilerError> {
        budget.poll()?;
        let role_search = self.indexes.search(budget, role)?;
        let plan = self.prepare_graph(budget, role_search, root)?;
        let new_count = plan
            .commits
            .iter()
            .take(plan.commit_len)
            .filter(|index| {
                let index = *index.as_ref().unwrap();
                matches!(
                    plan.nodes[index].as_ref().unwrap().target,
                    PlanTarget::New { .. }
                )
            })
            .count();
        let required = self
            .entries
            .len()
            .checked_add(new_count)
            .ok_or_else(|| budget.overflow_error())?;
        let mut entries_capacity = self.entries_capacity;
        reserve_vec(budget, &mut self.entries, &mut entries_capacity, required)?;

        let mut entries: [Option<PreparedEntry>; MAX_PHASE_NODES] = std::array::from_fn(|_| None);
        let mut records: [Option<NewRecord<'_>>; MAX_PHASE_NODES] = std::array::from_fn(|_| None);
        let mut record_len = 0;
        let mut next_index = self.entries.len();
        for (prepared_index, plan_index) in plan.commits.iter().take(plan.commit_len).enumerate() {
            let node = plan.nodes[plan_index.unwrap()].as_ref().unwrap();
            let completed = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(node.node));
            entries[prepared_index] = Some(match node.target {
                PlanTarget::Incomplete { index } => PreparedEntry::Existing {
                    index,
                    exclusive: node.node.exclusive,
                    completed,
                },
                PlanTarget::New { bucket_exists } => {
                    let index = next_index;
                    next_index = next_index
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    records[record_len] = Some(NewRecord {
                        key: &node.node.key,
                        hash: node.hash,
                        index,
                        bucket_exists,
                    });
                    record_len += 1;
                    PreparedEntry::New(RetirementPermit::new(budget, 1)?.create(|| Entry {
                        charged: node.node.exclusive,
                        completed: Some(completed.into_inner()),
                        begun: false,
                    }))
                }
                PlanTarget::Complete { .. } => unreachable!("complete entries do not commit"),
            });
        }
        let indexes = self.prepare_indexes(budget, role, role_search, &records, record_len)?;
        let result = match plan.nodes[0].as_ref().unwrap().target {
            PlanTarget::Complete { index } => {
                budget.work(1)?;
                let completed = self.entries[index]
                    .completed
                    .as_ref()
                    .expect("complete planned entry remains complete");
                PreparedResult::Retained(
                    RetirementPermit::new(budget, 1)?.create(|| Arc::clone(completed)),
                )
            }
            PlanTarget::New { .. } | PlanTarget::Incomplete { .. } => PreparedResult::Incoming,
        };
        Self::prepay_commit_maps(budget, indexes.as_ref())?;
        budget.charge(plan.remaining)?;
        budget.poll()?;
        Ok(PreparedAdmission {
            entries,
            entry_len: plan.commit_len,
            entries_capacity,
            indexes,
            result,
        })
    }

    fn commit_indexes(&mut self, indexes: PreparedIndexes) {
        match indexes {
            PreparedIndexes::ExistingRole {
                role_hash,
                role_position,
                phase_capacity,
                mut groups,
                group_len,
            } => {
                let role = &mut self
                    .indexes
                    .buckets
                    .get_mut(&role_hash)
                    .expect("prepared role bucket remains present")
                    .values[role_position];
                role.phases.capacity = phase_capacity;
                for group in groups.iter_mut().take(group_len) {
                    match group.take().unwrap() {
                        PreparedPhaseGroup::Existing {
                            hash,
                            capacity,
                            mut records,
                            len,
                        } => {
                            let bucket = role
                                .phases
                                .buckets
                                .get_mut(&hash)
                                .expect("prepared phase bucket remains present");
                            bucket.capacity = capacity;
                            for record in records.iter_mut().take(len) {
                                bucket.values.push(record.take().unwrap().into_inner());
                            }
                        }
                        PreparedPhaseGroup::New { hash, bucket } => {
                            role.phases.buckets.insert(hash, bucket.into_inner());
                        }
                    }
                }
            }
            PreparedIndexes::ExistingRoleBucket {
                role_hash,
                capacity,
                entry,
            } => {
                let bucket = self
                    .indexes
                    .buckets
                    .get_mut(&role_hash)
                    .expect("prepared role bucket remains present");
                bucket.capacity = capacity;
                bucket.values.push(entry.into_inner());
            }
            PreparedIndexes::NewRoleBucket {
                role_hash,
                role_capacity,
                bucket,
            } => {
                self.indexes.capacity = role_capacity;
                self.indexes.buckets.insert(role_hash, bucket.into_inner());
            }
        }
    }

    fn commit_admission(&mut self, mut prepared: PreparedAdmission) -> Option<Arc<CompletedPhase>> {
        for entry in prepared.entries.iter_mut().take(prepared.entry_len) {
            match entry.take().unwrap() {
                PreparedEntry::Existing {
                    index,
                    exclusive,
                    completed,
                } => {
                    let entry = &mut self.entries[index];
                    entry.charged = exclusive;
                    entry.completed = Some(completed.into_inner());
                    entry.begun = false;
                }
                PreparedEntry::New(entry) => self.entries.push(entry.into_inner()),
            }
        }
        self.entries_capacity = prepared.entries_capacity;
        if let Some(indexes) = prepared.indexes {
            self.commit_indexes(indexes);
        }
        match prepared.result {
            PreparedResult::Incoming => None,
            PreparedResult::Retained(retained) => Some(retained.into_inner()),
        }
    }

    pub(super) fn begin(
        &mut self,
        role: &AnalysisRole,
        key: &PhaseKey,
    ) -> Result<PhaseAccount, CompilerError> {
        let control = self.control.clone();
        let prepared = self.prepare_begin(&control, role, key)?;
        Ok(self.commit_begin(prepared))
    }

    fn prepare_begin(
        &mut self,
        budget: &dyn Budget,
        role: &AnalysisRole,
        key: &PhaseKey,
    ) -> Result<PreparedBegin, CompilerError> {
        budget.poll()?;
        let role_search = self.indexes.search(budget, role)?;
        let phase = match self.existing_role(budget, role_search)? {
            Some(role) => role.phases.search(budget, key)?,
            None => PhaseSearch {
                hash: fingerprint_phase(budget, key)?,
                bucket_exists: false,
                index: None,
            },
        };
        let account = PhaseAccount {
            brand: Arc::clone(&self.brand),
            index: phase.index.unwrap_or(self.entries.len()),
        };
        if let Some(index) = phase.index {
            budget.work(1)?;
            let Some(entry) = self.entries.get(index) else {
                return invalid(budget);
            };
            if entry.begun || entry.completed.is_some() {
                return invalid(budget);
            }
            budget.poll()?;
            return Ok(PreparedBegin::Existing { account, index });
        }

        let required = self
            .entries
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut entries_capacity = self.entries_capacity;
        reserve_vec(budget, &mut self.entries, &mut entries_capacity, required)?;
        let entry = RetirementPermit::new(budget, 1)?.create(|| Entry {
            begun: true,
            ..Entry::default()
        });
        let records = [
            Some(NewRecord {
                key,
                hash: phase.hash,
                index: self.entries.len(),
                bucket_exists: phase.bucket_exists,
            }),
            None,
            None,
            None,
        ];
        let indexes = self
            .prepare_indexes(budget, role, role_search, &records, 1)?
            .expect("one new record prepares indexes");
        Self::prepay_commit_maps(budget, Some(&indexes))?;
        budget.poll()?;
        Ok(PreparedBegin::New {
            account,
            entry,
            entries_capacity,
            indexes,
        })
    }

    fn commit_begin(&mut self, prepared: PreparedBegin) -> PhaseAccount {
        match prepared {
            PreparedBegin::Existing { account, index } => {
                self.entries[index].begun = true;
                account
            }
            PreparedBegin::New {
                account,
                entry,
                entries_capacity,
                indexes,
            } => {
                self.entries.push(entry.into_inner());
                self.entries_capacity = entries_capacity;
                self.commit_indexes(indexes);
                account
            }
        }
    }

    #[cfg(test)]
    pub(super) fn precharge(
        &mut self,
        account: &PhaseAccount,
        usage: CompilerUsage,
    ) -> Result<CompilerUsage, CompilerError> {
        let control = self.control.clone();
        self.precharge_with(&control, account, usage)
    }

    pub(super) fn precharge_with(
        &mut self,
        budget: &dyn Budget,
        account: &PhaseAccount,
        usage: CompilerUsage,
    ) -> Result<CompilerUsage, CompilerError> {
        budget.poll()?;
        if !Arc::ptr_eq(&self.brand, &account.brand) {
            return invalid(budget);
        }
        let Some(entry) = self.entries.get_mut(account.index) else {
            return invalid(budget);
        };
        if !entry.begun || entry.completed.is_some() {
            return invalid(budget);
        }
        let Some(next) = entry.charged.checked_add(usage) else {
            return Err(budget.overflow_error());
        };
        budget.charge(usage)?;
        entry.charged = next;
        Ok(next)
    }

    pub(super) fn admit(
        &mut self,
        role: &AnalysisRole,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let control = self.control.clone();
        self.admit_with(&control, role, root)
    }

    fn admit_with(
        &mut self,
        budget: &dyn Budget,
        role: &AnalysisRole,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let prepared = self.prepare_admission(budget, role, &root)?;
        Ok(self.commit_admission(prepared).unwrap_or(root))
    }
}

#[cfg(test)]
mod tests;
