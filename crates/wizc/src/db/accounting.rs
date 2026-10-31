use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::ThreadId;

use crate::compiler_control::materialize::{
    Budget, Prepaid, RetirementPermit, next_len, reserve_map, reserve_vec,
};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};
use crate::lower::Lowered;
use crate::project::ModuleData;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::arena::{Arena, Handle, Reserved};
use super::intern::{BucketSlot, Buckets, Interner, TextHandle};
use super::queries::CheckedProgram;
use super::root::{Owned, RootHandle, RootSet};

const MAX_PHASE_NODES: usize = 4;
const MAP_KEY_BYTES: u64 = 8;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum AnalysisPurpose {
    Check,
    ImportDiscovery,
    Speculation { selection: Arc<str> },
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct AnalysisRole {
    pub(crate) root: Arc<str>,
    pub(crate) purpose: AnalysisPurpose,
}

/// A record and the phase results published for it, which live and die with it.
pub(super) struct Stored<R, C> {
    record: R,
    cells: C,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct SourceRecord {
    file: TextHandle,
    text: TextHandle,
}

/// The lex, parse and lower results of one source version.
type SourceCells = [Option<Arc<CompletedPhase>>; 3];

pub(super) type SourceHandle = Handle<Stored<SourceRecord, SourceCells>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct ModuleRecord {
    name: TextHandle,
    original_path: TextHandle,
    source: SourceHandle,
    is_standard: bool,
}

/// The analysis of one module version.
type ModuleCells = [Option<Arc<CompletedPhase>>; 1];

pub(super) type ModuleHandle = Handle<Stored<ModuleRecord, ModuleCells>>;

pub(super) struct ProgramRecord {
    modules: Vec<ModuleHandle>,
    entry: usize,
    implicit_prelude: Option<ModuleHandle>,
    fingerprint: u64,
    position: u32,
    /// The whole-program check of this version.
    check: Option<Arc<CheckedProgram>>,
}

pub(super) type ProgramHandle = Handle<ProgramRecord>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum RolePurpose {
    Check,
    ImportDiscovery,
    Speculation(TextHandle),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct RoleRecord {
    root: TextHandle,
    purpose: RolePurpose,
}

pub(super) type RoleHandle = Handle<Stored<RoleRecord, ()>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum PhaseKey {
    Lex(SourceHandle),
    Parse(SourceHandle),
    Lower(SourceHandle),
    Analyze {
        module: ModuleHandle,
        source: SourceHandle,
    },
}

pub(super) struct ModuleTexts {
    pub(super) name: Arc<str>,
    pub(super) path: Arc<str>,
    pub(super) text: Arc<str>,
    pub(super) is_standard: bool,
    pub(super) source: SourceHandle,
}

/// A program record's fields: its modules in order, its entry and its
/// implicit prelude.
pub(super) struct ProgramParts {
    pub(super) modules: Vec<ModuleHandle>,
    pub(super) entry: usize,
    pub(super) implicit_prelude: Option<ModuleHandle>,
}

/// What one database's store holds: its live records, the published cells
/// they carry, its fingerprint buckets, the slots its free lists hold for
/// reuse, and every slot its arenas, free lists, indexes, buckets and root
/// sets have reserved.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[doc(hidden)]
pub struct ArenaCounts {
    pub texts: usize,
    pub sources: usize,
    pub modules: usize,
    pub programs: usize,
    pub roles: usize,
    pub roots: usize,
    pub cache_cells: usize,
    pub buckets: usize,
    pub free_slots: usize,
    pub logical_capacity: u64,
}

struct Keyed<R, C> {
    arena: Arena<Stored<R, C>>,
    index: HashMap<R, Handle<Stored<R, C>>>,
    index_capacity: u64,
}

impl<R, C> Default for Keyed<R, C> {
    fn default() -> Self {
        Self {
            arena: Arena::default(),
            index: HashMap::new(),
            index_capacity: 0,
        }
    }
}

impl<R: Copy + Eq + Hash, C: Default> Keyed<R, C> {
    fn find(
        &self,
        budget: &dyn Budget,
        record: R,
    ) -> Result<Option<Handle<Stored<R, C>>>, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(self.index.get(&record).copied())
    }

    fn insert(
        &mut self,
        budget: &dyn Budget,
        record: R,
    ) -> Result<Handle<Stored<R, C>>, CompilerError> {
        let reserved = self.arena.reserve(budget)?;
        let required = next_len(budget, self.index.len())?;
        reserve_map(budget, &mut self.index, &mut self.index_capacity, required)?;
        budget.lookup(MAP_KEY_BYTES)?;
        budget.poll()?;
        let handle = self.arena.insert(
            reserved,
            Stored {
                record,
                cells: C::default(),
            },
        );
        self.index.insert(record, handle);
        Ok(handle)
    }

    fn retain(
        &mut self,
        budget: &dyn Budget,
        handle: Handle<Stored<R, C>>,
    ) -> Result<(), CompilerError> {
        self.arena.retain(budget, handle)
    }

    fn resolve(
        &self,
        budget: &dyn Budget,
        handle: Handle<Stored<R, C>>,
    ) -> Result<&R, CompilerError> {
        Ok(&self.arena.resolve(budget, handle)?.record)
    }

    fn cells(&self, handle: Handle<Stored<R, C>>) -> Option<(&R, &C)> {
        self.arena
            .get(handle)
            .map(|entry| (&entry.record, &entry.cells))
    }

    fn cells_mut(&mut self, handle: Handle<Stored<R, C>>) -> Option<(&R, &mut C)> {
        self.arena
            .update(handle)
            .map(|entry| (&entry.record, &mut entry.cells))
    }

    fn release(&mut self, handle: Handle<Stored<R, C>>) -> Option<Stored<R, C>> {
        let entry = self.arena.release(handle)?;
        self.index.remove(&entry.record);
        Some(entry)
    }

    fn logical_capacity(&self) -> u64 {
        self.arena.logical_capacity() + self.index_capacity
    }
}

fn filled(cells: &[Option<Arc<CompletedPhase>>]) -> usize {
    cells.iter().filter(|cell| cell.is_some()).count()
}

fn source_cell(key: PhaseKey) -> usize {
    match key {
        PhaseKey::Lex(_) => 0,
        PhaseKey::Parse(_) => 1,
        PhaseKey::Lower(_) => 2,
        PhaseKey::Analyze { .. } => unreachable!("an analysis lives in its module's cell"),
    }
}

#[derive(Default)]
struct Programs<S = RandomState> {
    arena: Arena<ProgramRecord>,
    buckets: Buckets<ProgramHandle>,
    hasher: S,
}

impl<S: BuildHasher> Programs<S> {
    fn fingerprint(
        &self,
        budget: &dyn Budget,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
    ) -> Result<u64, CompilerError> {
        let mut state = self.hasher.build_hasher();
        budget.work(1)?;
        state.write_u64(u64::try_from(modules.len()).map_err(|_| budget.overflow_error())?);
        for module in modules {
            budget.work(1)?;
            module.hash(&mut state);
        }
        budget.work(1)?;
        entry.hash(&mut state);
        implicit_prelude.hash(&mut state);
        Ok(state.finish())
    }

    fn find(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
    ) -> Result<Option<ProgramHandle>, CompilerError> {
        for &candidate in self.buckets.candidates(budget, fingerprint)? {
            budget.work(1)?;
            let record = self.arena.resolve(budget, candidate)?;
            if same_program(budget, record, modules, entry, implicit_prelude)? {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }

    fn reserve(
        &mut self,
        budget: &dyn Budget,
        fingerprint: u64,
    ) -> Result<(Reserved, BucketSlot<ProgramHandle>), CompilerError> {
        let reserved = self.arena.reserve(budget)?;
        let slot = self.buckets.reserve(budget, fingerprint)?;
        budget.poll()?;
        Ok((reserved, slot))
    }

    fn insert(
        &mut self,
        (reserved, slot): (Reserved, BucketSlot<ProgramHandle>),
        record: ProgramRecord,
    ) -> ProgramHandle {
        let handle = self.arena.insert(reserved, record);
        let position = self.buckets.insert(slot, handle);
        self.arena
            .update(handle)
            .expect("inserted program is live")
            .position = position;
        handle
    }

    fn release(&mut self, handle: ProgramHandle) -> Option<ProgramRecord> {
        let freed = self.arena.release(handle)?;
        if let Some(moved) = self.buckets.remove(freed.fingerprint, freed.position)
            && let Some(record) = self.arena.update(moved)
        {
            record.position = freed.position;
        }
        Some(freed)
    }
}

fn same_program(
    budget: &dyn Budget,
    record: &ProgramRecord,
    modules: &[ModuleHandle],
    entry: usize,
    implicit_prelude: Option<ModuleHandle>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if record.entry != entry {
        return Ok(false);
    }
    budget.work(1)?;
    if record.modules.len() != modules.len() {
        return Ok(false);
    }
    for (left, right) in record.modules.iter().zip(modules) {
        budget.work(1)?;
        if left != right {
            return Ok(false);
        }
    }
    budget.work(1)?;
    Ok(record.implicit_prelude == implicit_prelude)
}

#[derive(Default)]
struct Arenas {
    texts: Interner,
    sources: Keyed<SourceRecord, SourceCells>,
    modules: Keyed<ModuleRecord, ModuleCells>,
    programs: Programs,
    roles: Keyed<RoleRecord, ()>,
    roots: RootSet,
    cells: usize,
}

#[derive(Clone, Copy)]
enum Taken {
    Text(TextHandle),
    Owned(Owned),
}

/// References an operation has taken and not yet handed on. Dropping it, on an
/// error return or an unwind, releases them.
struct Taking<'arenas> {
    arenas: &'arenas mut Arenas,
    held: [Option<Taken>; 3],
    modules: Vec<ModuleHandle>,
}

impl<'arenas> Taking<'arenas> {
    fn new(arenas: &'arenas mut Arenas) -> Self {
        Self {
            arenas,
            held: [None; 3],
            modules: Vec::new(),
        }
    }

    fn hold(&mut self, taken: Taken) {
        let free = self
            .held
            .iter_mut()
            .find(|slot| slot.is_none())
            .expect("an operation holds at most three references");
        *free = Some(taken);
    }

    fn claim_text(
        &mut self,
        budget: &dyn Budget,
        fingerprint: u64,
        text: &Arc<str>,
        found: Option<TextHandle>,
    ) -> Result<TextHandle, CompilerError> {
        let handle = self.arenas.texts.claim(budget, fingerprint, text, found)?;
        self.hold(Taken::Text(handle));
        Ok(handle)
    }

    /// Every reference now belongs to the record the operation built; a
    /// program's module list comes back for its record.
    fn hand_on(mut self) -> Vec<ModuleHandle> {
        self.held = [None; 3];
        std::mem::take(&mut self.modules)
    }
}

impl Drop for Taking<'_> {
    fn drop(&mut self) {
        for taken in self.held.iter_mut().filter_map(Option::take) {
            match taken {
                Taken::Text(text) => self.arenas.texts.release(text),
                Taken::Owned(owned) => release_with(owned, &mut |owned| self.arenas.free(owned)),
            }
        }
        for module in std::mem::take(&mut self.modules) {
            release_with(Owned::Module(module), &mut |owned| self.arenas.free(owned));
        }
    }
}

/// What a record held when its last owner let it go: its published results
/// and the references it owned, which are released in turn.
enum Freed {
    Source(SourceCells),
    Module(ModuleCells, SourceHandle),
    Program(ProgramRecord),
}

/// Releases `owned` and whatever only it kept alive, one record per call of
/// `free`. A freed record's results drop after `free` has returned, so a
/// `free` that leases the store frees them outside the lease.
fn release_with(owned: Owned, free: &mut impl FnMut(Owned) -> Option<Freed>) {
    match free(owned) {
        None => {}
        Some(Freed::Source(cells)) => drop(cells),
        Some(Freed::Module(cells, source)) => {
            drop(cells);
            release_with(Owned::Source(source), free);
        }
        Some(Freed::Program(record)) => {
            let ProgramRecord {
                modules,
                implicit_prelude,
                check,
                ..
            } = record;
            drop(check);
            for module in modules.into_iter().chain(implicit_prelude) {
                release_with(Owned::Module(module), free);
            }
        }
    }
}

impl Arenas {
    /// A second text of one record may have appeared when the first was
    /// inserted, when the two are equal, so a miss is looked up again.
    fn refind(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
        text: &str,
        found: Option<TextHandle>,
    ) -> Result<Option<TextHandle>, CompilerError> {
        match found {
            Some(handle) => Ok(Some(handle)),
            None => self.texts.find(budget, fingerprint, text),
        }
    }

    fn intern_source(
        &mut self,
        budget: &dyn Budget,
        file: &Arc<str>,
        text: &Arc<str>,
    ) -> Result<SourceHandle, CompilerError> {
        let file_fingerprint = self.texts.fingerprint(budget, file)?;
        let found_file = self.texts.find(budget, file_fingerprint, file)?;
        let text_fingerprint = self.texts.fingerprint(budget, text)?;
        let found_text = self.texts.find(budget, text_fingerprint, text)?;
        if let (Some(file), Some(text)) = (found_file, found_text)
            && let Some(source) = self.sources.find(budget, SourceRecord { file, text })?
        {
            self.sources.retain(budget, source)?;
            return Ok(source);
        }
        let mut taking = Taking::new(self);
        let file = taking.claim_text(budget, file_fingerprint, file, found_file)?;
        let found_text = taking
            .arenas
            .refind(budget, text_fingerprint, text, found_text)?;
        let text = taking.claim_text(budget, text_fingerprint, text, found_text)?;
        let source = taking
            .arenas
            .sources
            .insert(budget, SourceRecord { file, text })?;
        taking.hand_on();
        Ok(source)
    }

    fn intern_module(
        &mut self,
        budget: &dyn Budget,
        name: &Arc<str>,
        original_path: &Arc<str>,
        source: SourceHandle,
        is_standard: bool,
    ) -> Result<ModuleHandle, CompilerError> {
        let name_fingerprint = self.texts.fingerprint(budget, name)?;
        let found_name = self.texts.find(budget, name_fingerprint, name)?;
        let path_fingerprint = self.texts.fingerprint(budget, original_path)?;
        let found_path = self.texts.find(budget, path_fingerprint, original_path)?;
        if let (Some(name), Some(original_path)) = (found_name, found_path)
            && let Some(module) = self.modules.find(
                budget,
                ModuleRecord {
                    name,
                    original_path,
                    source,
                    is_standard,
                },
            )?
        {
            self.modules.retain(budget, module)?;
            return Ok(module);
        }
        let mut taking = Taking::new(self);
        let name = taking.claim_text(budget, name_fingerprint, name, found_name)?;
        let found_path =
            taking
                .arenas
                .refind(budget, path_fingerprint, original_path, found_path)?;
        let original_path =
            taking.claim_text(budget, path_fingerprint, original_path, found_path)?;
        taking.arenas.sources.retain(budget, source)?;
        taking.hold(Taken::Owned(Owned::Source(source)));
        let module = taking.arenas.modules.insert(
            budget,
            ModuleRecord {
                name,
                original_path,
                source,
                is_standard,
            },
        )?;
        taking.hand_on();
        Ok(module)
    }

    fn intern_program(
        &mut self,
        budget: &dyn Budget,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
    ) -> Result<ProgramHandle, CompilerError> {
        let fingerprint = self
            .programs
            .fingerprint(budget, modules, entry, implicit_prelude)?;
        if let Some(program) =
            self.programs
                .find(budget, fingerprint, modules, entry, implicit_prelude)?
        {
            self.programs.arena.retain(budget, program)?;
            return Ok(program);
        }
        let mut taking = Taking::new(self);
        let mut capacity = 0;
        reserve_vec(budget, &mut taking.modules, &mut capacity, modules.len())?;
        for &module in modules {
            budget.work(1)?;
            taking.arenas.modules.retain(budget, module)?;
            taking.modules.push(module);
        }
        if let Some(prelude) = implicit_prelude {
            taking.arenas.modules.retain(budget, prelude)?;
            taking.hold(Taken::Owned(Owned::Module(prelude)));
        }
        let prepared = taking.arenas.programs.reserve(budget, fingerprint)?;
        let owned = taking.hand_on();
        Ok(self.programs.insert(
            prepared,
            ProgramRecord {
                modules: owned,
                entry,
                implicit_prelude,
                fingerprint,
                position: 0,
                check: None,
            },
        ))
    }

    fn intern_role(
        &mut self,
        budget: &dyn Budget,
        role: &AnalysisRole,
    ) -> Result<RoleHandle, CompilerError> {
        let root_fingerprint = self.texts.fingerprint(budget, &role.root)?;
        let found_root = self.texts.find(budget, root_fingerprint, &role.root)?;
        let selection = match &role.purpose {
            AnalysisPurpose::Speculation { selection } => {
                let fingerprint = self.texts.fingerprint(budget, selection)?;
                let found = self.texts.find(budget, fingerprint, selection)?;
                Some((selection, fingerprint, found))
            }
            AnalysisPurpose::Check | AnalysisPurpose::ImportDiscovery => None,
        };
        budget.work(1)?;
        let known_purpose = match (&role.purpose, selection) {
            (AnalysisPurpose::Check, _) => Some(RolePurpose::Check),
            (AnalysisPurpose::ImportDiscovery, _) => Some(RolePurpose::ImportDiscovery),
            (AnalysisPurpose::Speculation { .. }, Some((_, _, Some(selection)))) => {
                Some(RolePurpose::Speculation(selection))
            }
            (AnalysisPurpose::Speculation { .. }, _) => None,
        };
        if let (Some(root), Some(purpose)) = (found_root, known_purpose)
            && let Some(handle) = self.roles.find(budget, RoleRecord { root, purpose })?
        {
            self.roles.retain(budget, handle)?;
            return Ok(handle);
        }
        let mut taking = Taking::new(self);
        let root = taking.claim_text(budget, root_fingerprint, &role.root, found_root)?;
        let purpose = match selection {
            None => known_purpose.expect("a role without a selection names its purpose"),
            Some((selection, fingerprint, found)) => {
                let found = taking
                    .arenas
                    .refind(budget, fingerprint, selection, found)?;
                RolePurpose::Speculation(taking.claim_text(
                    budget,
                    fingerprint,
                    selection,
                    found,
                )?)
            }
        };
        let handle = taking
            .arenas
            .roles
            .insert(budget, RoleRecord { root, purpose })?;
        taking.hand_on();
        Ok(handle)
    }

    /// Hands the caller's reference to the root; a reference the root already
    /// holds, or a refused adoption, releases it instead.
    fn adopt(
        &mut self,
        budget: &dyn Budget,
        root: RootHandle,
        owned: Owned,
    ) -> Result<(), CompilerError> {
        let mut taking = Taking::new(self);
        taking.hold(Taken::Owned(owned));
        if taking.arenas.roots.adopt(budget, root, owned)? {
            taking.hand_on();
        }
        Ok(())
    }

    /// Drops one owner of `owned`. When that was the last, the record and its
    /// texts go, and what it held comes back.
    fn free(&mut self, owned: Owned) -> Option<Freed> {
        match owned {
            Owned::Source(source) => {
                let entry = self.sources.release(source)?;
                self.cells -= filled(&entry.cells);
                self.texts.release(entry.record.text);
                self.texts.release(entry.record.file);
                Some(Freed::Source(entry.cells))
            }
            Owned::Module(module) => {
                let entry = self.modules.release(module)?;
                self.cells -= filled(&entry.cells);
                self.texts.release(entry.record.original_path);
                self.texts.release(entry.record.name);
                Some(Freed::Module(entry.cells, entry.record.source))
            }
            Owned::Program(program) => {
                let record = self.programs.release(program)?;
                self.cells -= usize::from(record.check.is_some());
                Some(Freed::Program(record))
            }
            Owned::Role(role) => {
                let entry = self.roles.release(role)?;
                if let RolePurpose::Speculation(selection) = entry.record.purpose {
                    self.texts.release(selection);
                }
                self.texts.release(entry.record.root);
                None
            }
        }
    }

    /// The cell `key` names while its record is live; an analysis key must
    /// name the module's own source.
    fn cell(&self, key: PhaseKey) -> Option<&Option<Arc<CompletedPhase>>> {
        match key {
            PhaseKey::Lex(source) | PhaseKey::Parse(source) | PhaseKey::Lower(source) => self
                .sources
                .cells(source)
                .map(|(_, cells)| &cells[source_cell(key)]),
            PhaseKey::Analyze { module, source } => {
                let (record, cells) = self.modules.cells(module)?;
                (record.source == source).then_some(&cells[0])
            }
        }
    }

    fn cell_mut(&mut self, key: PhaseKey) -> Option<&mut Option<Arc<CompletedPhase>>> {
        match key {
            PhaseKey::Lex(source) | PhaseKey::Parse(source) | PhaseKey::Lower(source) => self
                .sources
                .cells_mut(source)
                .map(|(_, cells)| &mut cells[source_cell(key)]),
            PhaseKey::Analyze { module, source } => {
                let (record, cells) = self.modules.cells_mut(module)?;
                (record.source == source).then_some(&mut cells[0])
            }
        }
    }

    fn resolve_module(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<ModuleTexts, CompilerError> {
        let record = *self.modules.resolve(budget, module)?;
        let name = Arc::clone(self.texts.resolve(budget, record.name)?);
        let path = Arc::clone(self.texts.resolve(budget, record.original_path)?);
        let source = *self.sources.resolve(budget, record.source)?;
        let text = Arc::clone(self.texts.resolve(budget, source.text)?);
        Ok(ModuleTexts {
            name,
            path,
            text,
            is_standard: record.is_standard,
            source: record.source,
        })
    }

    fn counts(&self) -> ArenaCounts {
        ArenaCounts {
            texts: self.texts.live(),
            sources: self.sources.arena.live(),
            modules: self.modules.arena.live(),
            programs: self.programs.arena.live(),
            roles: self.roles.arena.live(),
            roots: self.roots.live(),
            cache_cells: self.cells,
            buckets: self.texts.buckets() + self.programs.buckets.len(),
            free_slots: self.texts.free_slots()
                + self.sources.arena.free_slots()
                + self.modules.arena.free_slots()
                + self.programs.arena.free_slots()
                + self.roles.arena.free_slots()
                + self.roots.free_slots(),
            logical_capacity: self.texts.logical_capacity()
                + self.sources.logical_capacity()
                + self.modules.logical_capacity()
                + self.programs.arena.logical_capacity()
                + self.programs.buckets.logical_capacity()
                + self.roles.logical_capacity()
                + self.roots.logical_capacity(),
        }
    }
}

enum StoreArenas {
    Ready(Box<Arenas>),
    Leased(ThreadId),
}

struct StoreState {
    arenas: StoreArenas,
    counts: ArenaCounts,
}

pub(super) const RELEASE_ON_LEASING_THREAD: &str =
    "an arena release on the thread that holds the store's lease would wait for itself";

#[cfg(test)]
type ReturnObserver = Box<dyn FnMut(ArenaCounts)>;

#[cfg(test)]
thread_local! {
    static RETURN_OBSERVER: std::cell::RefCell<Option<ReturnObserver>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `observe` with a store's counts each time any store returns a lease
/// on this thread, until the returned guard drops.
#[cfg(test)]
pub(super) fn observe_returns(observe: impl FnMut(ArenaCounts) + 'static) -> ObservedReturns {
    RETURN_OBSERVER.with(|observer| *observer.borrow_mut() = Some(Box::new(observe)));
    ObservedReturns
}

#[cfg(test)]
#[must_use]
pub(super) struct ObservedReturns;

#[cfg(test)]
impl Drop for ObservedReturns {
    fn drop(&mut self) {
        RETURN_OBSERVER.with(|observer| observer.borrow_mut().take());
    }
}

#[cfg(test)]
fn observe_return(counts: ArenaCounts) {
    RETURN_OBSERVER.with(|observer| {
        if let Some(observe) = observer.borrow_mut().as_mut() {
            observe(counts);
        }
    });
}

/// One database's arenas. Metered work runs on a lease with the mutex
/// released; releases wait for the lease, and they charge nothing. A release
/// leases the store for one record at a time and drops the results a freed
/// record held after returning the lease. Every operation releases what it
/// took before it fails or unwinds, so a lease always returns the arenas whole.
pub(crate) struct ArenaStore {
    state: Mutex<StoreState>,
    returned: Condvar,
    #[cfg(test)]
    inside_next_lease: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl fmt::Debug for ArenaStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ArenaStore").finish_non_exhaustive()
    }
}

struct StoreLease<'store> {
    store: &'store ArenaStore,
    arenas: Option<Box<Arenas>>,
}

impl Deref for StoreLease<'_> {
    type Target = Arenas;

    fn deref(&self) -> &Arenas {
        self.arenas.as_ref().expect("store lease owns its arenas")
    }
}

impl DerefMut for StoreLease<'_> {
    fn deref_mut(&mut self) -> &mut Arenas {
        self.arenas.as_mut().expect("store lease owns its arenas")
    }
}

impl Drop for StoreLease<'_> {
    fn drop(&mut self) {
        let Some(arenas) = self.arenas.take() else {
            return;
        };
        let mut state = self
            .store
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let counts = arenas.counts();
        state.counts = counts;
        state.arenas = StoreArenas::Ready(arenas);
        drop(state);
        self.store.returned.notify_all();
        #[cfg(test)]
        observe_return(counts);
    }
}

impl Default for ArenaStore {
    fn default() -> Self {
        Self {
            state: Mutex::new(StoreState {
                arenas: StoreArenas::Ready(Box::default()),
                counts: ArenaCounts::default(),
            }),
            returned: Condvar::new(),
            #[cfg(test)]
            inside_next_lease: Mutex::new(None),
        }
    }
}

impl ArenaStore {
    pub(crate) fn counts(&self) -> ArenaCounts {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .counts
    }

    fn lease(&self, budget: &dyn Budget) -> Result<StoreLease<'_>, CompilerError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let leased = StoreArenas::Leased(std::thread::current().id());
        let arenas = match std::mem::replace(&mut state.arenas, leased) {
            StoreArenas::Ready(arenas) => arenas,
            holder @ StoreArenas::Leased(_) => {
                state.arenas = holder;
                drop(state);
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        };
        drop(state);
        let lease = StoreLease {
            store: self,
            arenas: Some(arenas),
        };
        #[cfg(test)]
        self.run_inside_lease();
        Ok(lease)
    }

    fn lease_for_release(&self) -> StoreLease<'_> {
        let current = std::thread::current().id();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match std::mem::replace(&mut state.arenas, StoreArenas::Leased(current)) {
                StoreArenas::Ready(arenas) => {
                    return StoreLease {
                        store: self,
                        arenas: Some(arenas),
                    };
                }
                StoreArenas::Leased(holder) => {
                    state.arenas = StoreArenas::Leased(holder);
                    if holder == current {
                        drop(state);
                        panic!("{RELEASE_ON_LEASING_THREAD}");
                    }
                    state = self
                        .returned
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }

    pub(super) fn create_root(&self, budget: &dyn Budget) -> Result<RootHandle, CompilerError> {
        self.lease(budget)?.roots.create(budget)
    }

    /// Releases `root` and everything only it kept alive.
    pub(super) fn release_root(&self, root: RootHandle) {
        let Some(record) = self.lease_for_release().roots.release(root) else {
            return;
        };
        for owned in record.into_members() {
            release_with(owned, &mut |owned| self.lease_for_release().free(owned));
        }
    }

    pub(super) fn retain_source(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        file: &Arc<str>,
        text: &Arc<str>,
    ) -> Result<SourceHandle, CompilerError> {
        let mut arenas = self.lease(budget)?;
        let source = arenas.intern_source(budget, file, text)?;
        arenas.adopt(budget, root, Owned::Source(source))?;
        Ok(source)
    }

    pub(super) fn retain_module(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        name: &Arc<str>,
        original_path: &Arc<str>,
        source: SourceHandle,
        is_standard: bool,
    ) -> Result<ModuleHandle, CompilerError> {
        let mut arenas = self.lease(budget)?;
        let module = arenas.intern_module(budget, name, original_path, source, is_standard)?;
        arenas.adopt(budget, root, Owned::Module(module))?;
        Ok(module)
    }

    pub(super) fn retain_program(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
    ) -> Result<ProgramHandle, CompilerError> {
        let mut arenas = self.lease(budget)?;
        let program = arenas.intern_program(budget, modules, entry, implicit_prelude)?;
        arenas.adopt(budget, root, Owned::Program(program))?;
        Ok(program)
    }

    pub(super) fn retain_role(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        role: &AnalysisRole,
    ) -> Result<RoleHandle, CompilerError> {
        let mut arenas = self.lease(budget)?;
        let handle = arenas.intern_role(budget, role)?;
        arenas.adopt(budget, root, Owned::Role(handle))?;
        Ok(handle)
    }

    pub(super) fn resolve_module(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<ModuleTexts, CompilerError> {
        self.lease(budget)?.resolve_module(budget, module)
    }

    pub(super) fn source_text(
        &self,
        budget: &dyn Budget,
        source: SourceHandle,
    ) -> Result<Arc<str>, CompilerError> {
        let arenas = self.lease(budget)?;
        let record = *arenas.sources.resolve(budget, source)?;
        Ok(Arc::clone(arenas.texts.resolve(budget, record.text)?))
    }

    /// The canonical file and the text of `source`.
    pub(super) fn resolve_source(
        &self,
        budget: &dyn Budget,
        source: SourceHandle,
    ) -> Result<(Arc<str>, Arc<str>), CompilerError> {
        let arenas = self.lease(budget)?;
        let record = *arenas.sources.resolve(budget, source)?;
        let file = Arc::clone(arenas.texts.resolve(budget, record.file)?);
        let text = Arc::clone(arenas.texts.resolve(budget, record.text)?);
        Ok((file, text))
    }

    /// Whether `module` is the prelude: the embedded standard source with
    /// the prelude's name.
    pub(super) fn is_prelude(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<bool, CompilerError> {
        let arenas = self.lease(budget)?;
        let record = *arenas.modules.resolve(budget, module)?;
        if !record.is_standard {
            return Ok(false);
        }
        let name = arenas.texts.resolve(budget, record.name)?;
        crate::compiler_control::materialize::text_eq(budget, name, crate::project::PRELUDE)
    }

    pub(super) fn module_source(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<SourceHandle, CompilerError> {
        Ok(self.lease(budget)?.modules.resolve(budget, module)?.source)
    }

    /// A copy of `program`'s fields, its module list in slots charged first.
    pub(super) fn resolve_program(
        &self,
        budget: &dyn Budget,
        program: ProgramHandle,
    ) -> Result<ProgramParts, CompilerError> {
        let arenas = self.lease(budget)?;
        let record = arenas.programs.arena.resolve(budget, program)?;
        let mut modules = Vec::new();
        let mut capacity = 0;
        reserve_vec(budget, &mut modules, &mut capacity, record.modules.len())?;
        for &module in &record.modules {
            budget.work(1)?;
            modules.push(module);
        }
        Ok(ProgramParts {
            modules,
            entry: record.entry,
            implicit_prelude: record.implicit_prelude,
        })
    }

    /// The result published in `key`'s cell, retained for the caller.
    pub(super) fn published(
        &self,
        budget: &dyn Budget,
        key: PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        let arenas = self.lease(budget)?;
        budget.work(1)?;
        let Some(cell) = arenas.cell(key) else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        let Some(node) = cell else {
            budget.poll()?;
            return Ok(None);
        };
        let retained = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(node));
        Ok(Some(retained.into_inner()))
    }

    /// Leases the store to publish `key`'s result: its record must still be
    /// live, its cell empty, and the operation not stopped.
    pub(super) fn prepare_cell(
        &self,
        budget: &dyn Budget,
        key: PhaseKey,
    ) -> Result<PreparedCell<'_>, CompilerError> {
        let mut lease = self.lease(budget)?;
        let empty = matches!(lease.cell_mut(key), Some(None));
        if !empty {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()?;
        Ok(PreparedCell { lease, key })
    }

    pub(super) fn published_root_check(
        &self,
        budget: &dyn Budget,
        root: super::root::RootHandle,
    ) -> Result<Option<Arc<CheckedProgram>>, CompilerError> {
        let program = {
            let arenas = self.lease(budget)?;
            arenas.roots.program(budget, root)?
        };
        match program {
            Some(program) => self.published_check(budget, program),
            None => Ok(None),
        }
    }

    /// The check published for `program`: a transient reference, from which
    /// the caller makes the handle it prepaid.
    pub(super) fn published_check(
        &self,
        budget: &dyn Budget,
        program: ProgramHandle,
    ) -> Result<Option<Arc<CheckedProgram>>, CompilerError> {
        let arenas = self.lease(budget)?;
        let published = arenas
            .programs
            .arena
            .resolve(budget, program)?
            .check
            .clone();
        budget.poll()?;
        Ok(published)
    }

    /// Leases the store to publish `program`'s check: its record must still be
    /// live, its cell empty, and the operation not stopped.
    pub(super) fn prepare_check(
        &self,
        budget: &dyn Budget,
        program: ProgramHandle,
    ) -> Result<PreparedCheck<'_>, CompilerError> {
        let mut lease = self.lease(budget)?;
        let empty = matches!(
            lease.programs.arena.update(program),
            Some(record) if record.check.is_none()
        );
        if !empty {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()?;
        Ok(PreparedCheck { lease, program })
    }

    /// Makes `root` an owner of the live record `owned` names.
    pub(super) fn adopt(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        owned: Owned,
    ) -> Result<(), CompilerError> {
        let mut arenas = self.lease(budget)?;
        match owned {
            Owned::Source(source) => arenas.sources.retain(budget, source)?,
            Owned::Module(module) => arenas.modules.retain(budget, module)?,
            Owned::Program(program) => arenas.programs.arena.retain(budget, program)?,
            Owned::Role(role) => arenas.roles.retain(budget, role)?,
        }
        arenas.adopt(budget, root, owned)
    }

    #[cfg(test)]
    pub(super) fn mutex_is_available(&self) -> bool {
        self.state.try_lock().is_ok()
    }

    /// Runs `work` on the leasing thread as soon as the next metered lease is out.
    #[cfg(test)]
    pub(super) fn inside_next_lease(&self, work: impl FnOnce() + Send + 'static) {
        *self.inside_next_lease.lock().unwrap() = Some(Box::new(work));
    }

    #[cfg(test)]
    fn run_inside_lease(&self) {
        let work = self.inside_next_lease.lock().unwrap().take();
        if let Some(work) = work {
            work();
        }
    }
}

#[derive(Clone)]
pub(super) enum PhaseValue {
    Lex(Arc<Lexed>),
    Parse(Arc<Parsed>),
    Lower(Arc<Lowered>),
    Analyze(Arc<ModuleData>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
            Self::Analyze { .. } => PhaseKind::Analyze,
        }
    }
}

/// A cell and the store lease that will fill it.
pub(super) struct PreparedCell<'lease> {
    lease: StoreLease<'lease>,
    key: PhaseKey,
}

impl PreparedCell<'_> {
    pub(super) fn publish(mut self, node: Arc<CompletedPhase>) {
        *self
            .lease
            .cell_mut(self.key)
            .expect("a prepared cell stays live") = Some(node);
        self.lease.cells += 1;
    }
}

/// A program's check cell and the store lease that will fill it.
pub(super) struct PreparedCheck<'lease> {
    lease: StoreLease<'lease>,
    program: ProgramHandle,
}

impl PreparedCheck<'_> {
    pub(super) fn publish(mut self, checked: Arc<CheckedProgram>) {
        self.lease
            .programs
            .arena
            .update(self.program)
            .expect("a prepared check stays live")
            .check = Some(checked);
        self.lease.cells += 1;
    }
}

/// A phase result. It owns no record: the record whose cell holds it owns it.
pub(super) struct CompletedPhase {
    pub(super) value: PhaseValue,
    pub(super) exclusive: CompilerUsage,
    pub(super) dependencies: PhaseDependencies,
    key: PhaseKey,
}

impl CompletedPhase {
    pub(super) fn new(
        key: PhaseKey,
        value: PhaseValue,
        exclusive: CompilerUsage,
        dependencies: PhaseDependencies,
    ) -> Arc<Self> {
        Arc::new(Self {
            value,
            exclusive,
            dependencies,
            key,
        })
    }

    pub(super) fn key(&self) -> PhaseKey {
        self.key
    }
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
    roles: HashMap<RoleHandle, RoleEntry>,
    roles_capacity: u64,
    entries: Vec<Entry>,
    entries_capacity: u64,
    brand: Arc<()>,
}

pub(super) struct PhaseAccount {
    brand: Arc<()>,
    index: usize,
}

struct RoleEntry {
    phases: HashMap<PhaseKey, usize>,
    capacity: u64,
}

#[derive(Default)]
struct Entry {
    charged: CompilerUsage,
    completed: Option<Arc<CompletedPhase>>,
    begun: bool,
}

fn same_scalar<T: Eq>(budget: &dyn Budget, left: T, right: T) -> Result<bool, CompilerError> {
    budget.work(1)?;
    Ok(left == right)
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
    if !same_scalar(budget, node.key().kind(), node.value.kind())? {
        return invalid(budget);
    }
    if !same_scalar(budget, node.key().kind(), node.dependencies.kind())? {
        return invalid(budget);
    }
    match node.key() {
        PhaseKey::Lex(_) => {}
        PhaseKey::Parse(source) => {
            let PhaseDependencies::Parse { lex } = &node.dependencies else {
                unreachable!("validated parser dependency topology")
            };
            if !same_scalar(budget, lex.key(), PhaseKey::Lex(source))? {
                return invalid(budget);
            }
        }
        PhaseKey::Lower(source) => {
            let PhaseDependencies::Lower { lex, parse } = &node.dependencies else {
                unreachable!("validated lowering dependency topology")
            };
            if !same_scalar(budget, lex.key(), PhaseKey::Lex(source))?
                || !same_scalar(budget, parse.key(), PhaseKey::Parse(source))?
            {
                return invalid(budget);
            }
        }
        PhaseKey::Analyze { source, .. } => {
            let PhaseDependencies::Analyze { lower } = &node.dependencies else {
                unreachable!("validated analysis dependency topology")
            };
            if !same_scalar(budget, lower.key(), PhaseKey::Lower(source))? {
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
    same_scalar(budget, left.key(), right.key())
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
    if !same_scalar(budget, left.key(), right.key())?
        || !same_scalar(budget, left.value.kind(), right.value.kind())?
        || !same_usage(budget, left.exclusive, right.exclusive)?
    {
        return Ok(false);
    }
    same_dependencies(budget, &left.dependencies, &right.dependencies)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlanState {
    Visiting,
    Finished,
}

#[derive(Clone, Copy)]
enum PlanTarget {
    New,
    Incomplete { index: usize },
    Complete { index: usize },
}

struct PlanNode<'node> {
    node: &'node Arc<CompletedPhase>,
    state: PlanState,
    target: PlanTarget,
    remaining: CompilerUsage,
}

#[derive(Clone, Copy)]
enum Visit<'phase> {
    Enter(&'phase Arc<CompletedPhase>),
    Finish(usize),
}

struct GraphPlan<'nodes> {
    nodes: [Option<PlanNode<'nodes>>; MAX_PHASE_NODES],
    node_len: usize,
    stack: [Option<Visit<'nodes>>; MAX_PHASE_NODES],
    stack_len: usize,
    commits: [Option<usize>; MAX_PHASE_NODES],
    commit_len: usize,
    remaining: CompilerUsage,
}

impl<'nodes> GraphPlan<'nodes> {
    fn new(root: &'nodes Arc<CompletedPhase>) -> Self {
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

    fn push(&mut self, budget: &dyn Budget, visit: Visit<'nodes>) -> Result<(), CompilerError> {
        if self.stack_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        self.stack[self.stack_len] = Some(visit);
        self.stack_len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<Visit<'nodes>> {
        self.stack_len = self.stack_len.checked_sub(1)?;
        self.stack[self.stack_len].take()
    }

    fn append_node(
        &mut self,
        budget: &dyn Budget,
        node: PlanNode<'nodes>,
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
            .checked_add(
                self.nodes[index]
                    .as_ref()
                    .expect("a planned node for every commit")
                    .remaining,
            )
            .ok_or_else(|| budget.overflow_error())?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct NewRecord {
    key: PhaseKey,
    index: usize,
}

enum PreparedIndexes {
    ExistingRole {
        role: RoleHandle,
        capacity: u64,
        records: [Option<Prepaid<NewRecord>>; MAX_PHASE_NODES],
        len: usize,
    },
    NewRole {
        role: RoleHandle,
        roles_capacity: u64,
        entry: Prepaid<RoleEntry>,
    },
}

impl PreparedIndexes {
    fn commit_map_operations(&self) -> usize {
        match self {
            Self::ExistingRole { len, .. } => 1 + len,
            Self::NewRole { .. } => 1,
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

#[expect(clippy::allow_attributes)]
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

impl Ledger {
    pub(super) fn new(control: CompilerControl) -> Self {
        Self {
            control,
            roles: HashMap::new(),
            roles_capacity: 0,
            entries: Vec::new(),
            entries_capacity: 0,
            brand: Arc::new(()),
        }
    }

    pub(super) fn lookup(
        &self,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        let control = self.control.clone();
        self.lookup_with(&control, role, key)
    }

    fn lookup_with(
        &self,
        budget: &dyn Budget,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        budget.poll()?;
        let Some(entry) = self.role_entry(budget, role)? else {
            budget.poll()?;
            return Ok(None);
        };
        let Some(index) = Self::phase_index(budget, entry, key)? else {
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

    fn role_entry(
        &self,
        budget: &dyn Budget,
        role: RoleHandle,
    ) -> Result<Option<&RoleEntry>, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(self.roles.get(&role))
    }

    fn phase_index(
        budget: &dyn Budget,
        entry: &RoleEntry,
        key: PhaseKey,
    ) -> Result<Option<usize>, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(entry.phases.get(&key).copied())
    }

    fn prepare_graph<'root>(
        &self,
        budget: &dyn Budget,
        role: Option<&RoleEntry>,
        root: &'root Arc<CompletedPhase>,
    ) -> Result<GraphPlan<'root>, CompilerError> {
        let mut plan = GraphPlan::new(root);
        while let Some(visit) = plan.pop() {
            budget.poll()?;
            match visit {
                Visit::Enter(node) => {
                    validate_node(budget, node)?;
                    let mut repeated = None;
                    for (index, previous) in plan.nodes.iter().take(plan.node_len).enumerate() {
                        let previous = previous
                            .as_ref()
                            .expect("a planned node below the node count");
                        if same_scalar(budget, previous.node.key(), node.key())? {
                            repeated = Some(index);
                            break;
                        }
                    }
                    if let Some(index) = repeated {
                        let previous = plan.nodes[index]
                            .as_ref()
                            .expect("a planned node at the repeated index");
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

                    let existing = match role {
                        Some(role) => Self::phase_index(budget, role, node.key())?,
                        None => None,
                    };
                    let (target, remaining, recurse) = if let Some(index) = existing {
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
                        (PlanTarget::New, node.exclusive, true)
                    };
                    let index = plan.append_node(
                        budget,
                        PlanNode {
                            node,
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
                    let target = plan.nodes[index]
                        .as_ref()
                        .expect("a planned node for the finished visit")
                        .target;
                    plan.nodes[index]
                        .as_mut()
                        .expect("a planned node for the finished visit")
                        .state = PlanState::Finished;
                    if matches!(target, PlanTarget::New | PlanTarget::Incomplete { .. }) {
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
        role: RoleHandle,
        records: &[Option<NewRecord>; MAX_PHASE_NODES],
        record_len: usize,
    ) -> Result<Option<PreparedIndexes>, CompilerError> {
        if record_len == 0 {
            return Ok(None);
        }
        let mut prepaid: [Option<Prepaid<NewRecord>>; MAX_PHASE_NODES] =
            std::array::from_fn(|_| None);
        for (prepaid, record) in prepaid.iter_mut().zip(records).take(record_len) {
            let record = record.expect("a prepared record below the record count");
            *prepaid = Some(RetirementPermit::new(budget, 1)?.create(|| record));
        }
        budget.lookup(MAP_KEY_BYTES)?;
        if let Some(entry) = self.roles.get_mut(&role) {
            let required = entry
                .phases
                .len()
                .checked_add(record_len)
                .ok_or_else(|| budget.overflow_error())?;
            let mut capacity = entry.capacity;
            reserve_map(budget, &mut entry.phases, &mut capacity, required)?;
            return Ok(Some(PreparedIndexes::ExistingRole {
                role,
                capacity,
                records: prepaid,
                len: record_len,
            }));
        }
        let mut entry = RetirementPermit::new(budget, 1)?.create(|| RoleEntry {
            phases: HashMap::new(),
            capacity: 0,
        });
        let mut capacity = 0;
        reserve_map(
            budget,
            &mut entry.as_mut().phases,
            &mut capacity,
            record_len,
        )?;
        entry.as_mut().capacity = capacity;
        for record in prepaid.iter_mut().take(record_len) {
            budget.lookup(MAP_KEY_BYTES)?;
            let record = record
                .take()
                .expect("a prepaid record below the record count")
                .into_inner();
            entry.as_mut().phases.insert(record.key, record.index);
        }
        let required = next_len(budget, self.roles.len())?;
        let mut roles_capacity = self.roles_capacity;
        reserve_map(budget, &mut self.roles, &mut roles_capacity, required)?;
        Ok(Some(PreparedIndexes::NewRole {
            role,
            roles_capacity,
            entry,
        }))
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
        role: RoleHandle,
        root: &Arc<CompletedPhase>,
    ) -> Result<PreparedAdmission, CompilerError> {
        budget.poll()?;
        let plan = self.prepare_graph(budget, self.role_entry(budget, role)?, root)?;
        let new_count = plan
            .commits
            .iter()
            .take(plan.commit_len)
            .filter(|index| {
                let index = *index.as_ref().expect("a commit below the commit count");
                matches!(
                    plan.nodes[index]
                        .as_ref()
                        .expect("a planned node for every commit")
                        .target,
                    PlanTarget::New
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
        let mut records: [Option<NewRecord>; MAX_PHASE_NODES] = [None; MAX_PHASE_NODES];
        let mut record_len = 0;
        let mut next_index = self.entries.len();
        for (prepared_index, plan_index) in plan.commits.iter().take(plan.commit_len).enumerate() {
            let node = plan.nodes[plan_index.expect("a commit below the commit count")]
                .as_ref()
                .expect("a planned node for every commit");
            let completed = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(node.node));
            entries[prepared_index] = Some(match node.target {
                PlanTarget::Incomplete { index } => PreparedEntry::Existing {
                    index,
                    exclusive: node.node.exclusive,
                    completed,
                },
                PlanTarget::New => {
                    let index = next_index;
                    next_index = next_index
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    records[record_len] = Some(NewRecord {
                        key: node.node.key(),
                        index,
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
        let indexes = self.prepare_indexes(budget, role, &records, record_len)?;
        let result = match plan.nodes[0].as_ref().expect("a planned root node").target {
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
            PlanTarget::New | PlanTarget::Incomplete { .. } => PreparedResult::Incoming,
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
                role,
                capacity,
                mut records,
                len,
            } => {
                let entry = self
                    .roles
                    .get_mut(&role)
                    .expect("prepared role entry remains present");
                entry.capacity = capacity;
                for record in records.iter_mut().take(len) {
                    let record = record
                        .take()
                        .expect("a prepaid record below the record count")
                        .into_inner();
                    entry.phases.insert(record.key, record.index);
                }
            }
            PreparedIndexes::NewRole {
                role,
                roles_capacity,
                entry,
            } => {
                self.roles_capacity = roles_capacity;
                self.roles.insert(role, entry.into_inner());
            }
        }
    }

    fn commit_admission(&mut self, mut prepared: PreparedAdmission) -> Option<Arc<CompletedPhase>> {
        for entry in prepared.entries.iter_mut().take(prepared.entry_len) {
            match entry
                .take()
                .expect("a prepared entry below the entry count")
            {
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
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<PhaseAccount, CompilerError> {
        let control = self.control.clone();
        let prepared = self.prepare_begin(&control, role, key)?;
        Ok(self.commit_begin(prepared))
    }

    fn prepare_begin(
        &mut self,
        budget: &dyn Budget,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<PreparedBegin, CompilerError> {
        budget.poll()?;
        let existing = match self.role_entry(budget, role)? {
            Some(entry) => Self::phase_index(budget, entry, key)?,
            None => None,
        };
        let account = PhaseAccount {
            brand: Arc::clone(&self.brand),
            index: existing.unwrap_or(self.entries.len()),
        };
        if let Some(index) = existing {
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

        let required = next_len(budget, self.entries.len())?;
        let mut entries_capacity = self.entries_capacity;
        reserve_vec(budget, &mut self.entries, &mut entries_capacity, required)?;
        let entry = RetirementPermit::new(budget, 1)?.create(|| Entry {
            begun: true,
            ..Entry::default()
        });
        let records = [
            Some(NewRecord {
                key,
                index: self.entries.len(),
            }),
            None,
            None,
            None,
        ];
        let indexes = self
            .prepare_indexes(budget, role, &records, 1)?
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
    ) -> Result<(), CompilerError> {
        let control = self.control.clone();
        self.precharge_with(&control, account, usage)
    }

    #[inline]
    pub(super) fn precharge_with(
        &mut self,
        budget: &impl Budget,
        account: &PhaseAccount,
        usage: CompilerUsage,
    ) -> Result<(), CompilerError> {
        self.precharge_update_with(
            budget,
            account,
            |current| current.checked_add(usage),
            || budget.charge(usage),
        )
    }

    pub(super) fn precharge_work_with(
        &mut self,
        budget: &impl Budget,
        account: &PhaseAccount,
        work: u64,
    ) -> Result<(), CompilerError> {
        self.precharge_update_with(
            budget,
            account,
            |mut current| {
                current.work = current.work.checked_add(work)?;
                Some(current)
            },
            || budget.work(work),
        )
    }

    pub(super) fn precharge_storage_with(
        &mut self,
        budget: &impl Budget,
        account: &PhaseAccount,
        storage: u64,
    ) -> Result<(), CompilerError> {
        self.precharge_update_with(
            budget,
            account,
            |mut current| {
                current.storage = current.storage.checked_add(storage)?;
                Some(current)
            },
            || budget.storage(storage),
        )
    }

    fn precharge_update_with(
        &mut self,
        budget: &impl Budget,
        account: &PhaseAccount,
        update: impl FnOnce(CompilerUsage) -> Option<CompilerUsage>,
        admit: impl FnOnce() -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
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
        let Some(next) = update(entry.charged) else {
            return Err(budget.overflow_error());
        };
        admit()?;
        entry.charged = next;
        Ok(())
    }

    pub(super) fn charged_with(
        &self,
        budget: &impl Budget,
        account: &PhaseAccount,
    ) -> Result<CompilerUsage, CompilerError> {
        budget.poll()?;
        if !Arc::ptr_eq(&self.brand, &account.brand) {
            return invalid(budget);
        }
        let Some(entry) = self.entries.get(account.index) else {
            return invalid(budget);
        };
        if !entry.begun || entry.completed.is_some() {
            return invalid(budget);
        }
        Ok(entry.charged)
    }

    pub(super) fn admit(
        &mut self,
        role: RoleHandle,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let control = self.control.clone();
        self.admit_with(&control, role, root)
    }

    fn admit_with(
        &mut self,
        budget: &dyn Budget,
        role: RoleHandle,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let prepared = self.prepare_admission(budget, role, &root)?;
        Ok(self.commit_admission(prepared).unwrap_or(root))
    }
}

#[cfg(test)]
mod tests;
