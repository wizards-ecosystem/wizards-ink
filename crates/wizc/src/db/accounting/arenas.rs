use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{next_len, reserve_map, reserve_vec};
use crate::db::arena::{Arena, Handle, Reserved};
use crate::db::intern::{BucketSlot, Buckets, Interner, TextHandle};
use crate::db::root::{Owned, RootHandle, RootSet};
use crate::level::Level;
use crate::package::Packages;

use super::{
    AnalysisPurpose, AnalysisRole, ArenaCounts, CompletedPhase, MAP_KEY_BYTES, ModuleCells,
    ModuleHandle, ModuleRecord, ModuleTexts, PhaseKey, ProgramHandle, ProgramRecord, RoleHandle,
    RolePurpose, RoleRecord, SourceCells, SourceHandle, SourceRecord, Stored,
};

#[derive(Clone, Copy)]
struct TextProbe {
    fingerprint: u64,
    found: Option<TextHandle>,
}

#[derive(Clone, Copy)]
enum Taken {
    Text(TextHandle),
    Owned(Owned),
}

/// References an operation took and has not handed on; dropping it releases them.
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
        text: &Arc<str>,
        probe: TextProbe,
    ) -> Result<TextHandle, CompilerError> {
        let handle = self
            .arenas
            .texts
            .claim(budget, probe.fingerprint, text, probe.found)?;
        self.hold(Taken::Text(handle));
        Ok(handle)
    }

    /// An earlier claim of an equal text inserted it, so a miss is looked up again.
    fn claim_later_text(
        &mut self,
        budget: &dyn Budget,
        text: &Arc<str>,
        probe: TextProbe,
    ) -> Result<TextHandle, CompilerError> {
        let found = match probe.found {
            Some(handle) => Some(handle),
            None => self.arenas.texts.find(budget, probe.fingerprint, text)?,
        };
        self.claim_text(budget, text, TextProbe { found, ..probe })
    }

    /// Every reference now belongs to the built record; a program's module list comes back for it.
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

/// What a record held when its last owner let it go: results and references to release in turn.
pub(super) enum Freed {
    Source(SourceCells),
    Module(ModuleCells, SourceHandle),
    Program(ProgramRecord),
}

pub(super) struct Keyed<R, C> {
    arena: Arena<Stored<R, C>>,
    index: HashMap<R, Handle<Stored<R, C>>>,
    index_capacity: u64,
}

impl<R: Copy + Eq + Hash, C: Default> Keyed<R, C> {
    pub(super) fn find(
        &self,
        budget: &dyn Budget,
        record: R,
    ) -> Result<Option<Handle<Stored<R, C>>>, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(self.index.get(&record).copied())
    }

    pub(super) fn insert(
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

    pub(super) fn retain(
        &mut self,
        budget: &dyn Budget,
        handle: Handle<Stored<R, C>>,
    ) -> Result<(), CompilerError> {
        self.arena.retain(budget, handle)
    }

    pub(super) fn resolve(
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
            .get_mut(handle)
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

impl<R, C> Default for Keyed<R, C> {
    fn default() -> Self {
        Self {
            arena: Arena::default(),
            index: HashMap::new(),
            index_capacity: 0,
        }
    }
}

#[derive(Default)]
pub(super) struct Programs<S = RandomState> {
    pub(super) arena: Arena<ProgramRecord>,
    pub(super) buckets: Buckets<ProgramHandle>,
    hasher: S,
}

impl<S: BuildHasher> Programs<S> {
    pub(super) fn fingerprint(
        &self,
        budget: &dyn Budget,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
        packages: Option<&Arc<Packages>>,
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
        packages.hash(&mut state);
        Ok(state.finish())
    }

    pub(super) fn find(
        &self,
        budget: &dyn Budget,
        fingerprint: u64,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
        packages: Option<&Arc<Packages>>,
    ) -> Result<Option<ProgramHandle>, CompilerError> {
        for &candidate in self.buckets.candidates(budget, fingerprint)? {
            budget.work(1)?;
            let record = self.arena.resolve(budget, candidate)?;
            if same_program(budget, record, modules, entry, implicit_prelude, packages)? {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }

    pub(super) fn reserve(
        &mut self,
        budget: &dyn Budget,
        fingerprint: u64,
    ) -> Result<(Reserved, BucketSlot<ProgramHandle>), CompilerError> {
        let reserved = self.arena.reserve(budget)?;
        let slot = self.buckets.reserve(budget, fingerprint)?;
        budget.poll()?;
        Ok((reserved, slot))
    }

    pub(super) fn insert(
        &mut self,
        (reserved, slot): (Reserved, BucketSlot<ProgramHandle>),
        record: ProgramRecord,
    ) -> ProgramHandle {
        let handle = self.arena.insert(reserved, record);
        let position = self.buckets.insert(slot, handle);
        self.arena
            .get_mut(handle)
            .expect("inserted program is live")
            .position = position;
        handle
    }

    pub(super) fn release(&mut self, handle: ProgramHandle) -> Option<ProgramRecord> {
        let freed = self.arena.release(handle)?;
        if let Some(moved) = self.buckets.remove(freed.fingerprint, freed.position)
            && let Some(record) = self.arena.get_mut(moved)
        {
            record.position = freed.position;
        }
        Some(freed)
    }
}

#[derive(Default)]
pub(super) struct Arenas {
    pub(super) texts: Interner,
    pub(super) sources: Keyed<SourceRecord, SourceCells>,
    pub(super) modules: Keyed<ModuleRecord, ModuleCells>,
    pub(super) programs: Programs,
    pub(super) roles: Keyed<RoleRecord, ()>,
    pub(super) roots: RootSet,
    pub(super) cells: usize,
}

impl Arenas {
    pub(super) fn intern_source(
        &mut self,
        budget: &dyn Budget,
        file: &Arc<str>,
        text: &Arc<str>,
        level: Level,
    ) -> Result<SourceHandle, CompilerError> {
        let file_probe = self.probe(budget, file)?;
        let text_probe = self.probe(budget, text)?;
        if let (Some(file), Some(text)) = (file_probe.found, text_probe.found)
            && let Some(source) = self
                .sources
                .find(budget, SourceRecord { file, text, level })?
        {
            self.sources.retain(budget, source)?;
            return Ok(source);
        }
        let mut taking = Taking::new(self);
        let file = taking.claim_text(budget, file, file_probe)?;
        let text = taking.claim_later_text(budget, text, text_probe)?;
        let source = taking
            .arenas
            .sources
            .insert(budget, SourceRecord { file, text, level })?;
        taking.hand_on();
        Ok(source)
    }

    pub(super) fn intern_module(
        &mut self,
        budget: &dyn Budget,
        name: &Arc<str>,
        original_path: &Arc<str>,
        source: SourceHandle,
        standard: bool,
    ) -> Result<ModuleHandle, CompilerError> {
        let name_probe = self.probe(budget, name)?;
        let path_probe = self.probe(budget, original_path)?;
        if let (Some(name), Some(original_path)) = (name_probe.found, path_probe.found)
            && let Some(module) = self.modules.find(
                budget,
                ModuleRecord {
                    name,
                    original_path,
                    source,
                    standard,
                },
            )?
        {
            self.modules.retain(budget, module)?;
            return Ok(module);
        }
        let mut taking = Taking::new(self);
        let name = taking.claim_text(budget, name, name_probe)?;
        let original_path = taking.claim_later_text(budget, original_path, path_probe)?;
        taking.arenas.sources.retain(budget, source)?;
        taking.hold(Taken::Owned(Owned::Source(source)));
        let module = taking.arenas.modules.insert(
            budget,
            ModuleRecord {
                name,
                original_path,
                source,
                standard,
            },
        )?;
        taking.hand_on();
        Ok(module)
    }

    pub(super) fn intern_program(
        &mut self,
        budget: &dyn Budget,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
        packages: Option<&Arc<Packages>>,
    ) -> Result<ProgramHandle, CompilerError> {
        let fingerprint =
            self.programs
                .fingerprint(budget, modules, entry, implicit_prelude, packages)?;
        if let Some(program) = self.programs.find(
            budget,
            fingerprint,
            modules,
            entry,
            implicit_prelude,
            packages,
        )? {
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
                packages: packages.cloned(),
                fingerprint,
                position: 0,
                check: None,
            },
        ))
    }

    pub(super) fn intern_role(
        &mut self,
        budget: &dyn Budget,
        role: &AnalysisRole,
    ) -> Result<RoleHandle, CompilerError> {
        let root_probe = self.probe(budget, &role.root)?;
        let selection = match &role.purpose {
            AnalysisPurpose::Speculation { selection } => {
                Some((selection, self.probe(budget, selection)?))
            }
            AnalysisPurpose::Check | AnalysisPurpose::ImportDiscovery => None,
        };
        budget.work(1)?;
        let known_purpose = match &role.purpose {
            AnalysisPurpose::Check => Some(RolePurpose::Check),
            AnalysisPurpose::ImportDiscovery => Some(RolePurpose::ImportDiscovery),
            AnalysisPurpose::Speculation { .. } => selection
                .as_ref()
                .and_then(|(_, probe)| probe.found)
                .map(RolePurpose::Speculation),
        };
        if let (Some(root), Some(purpose)) = (root_probe.found, known_purpose)
            && let Some(handle) = self.roles.find(budget, RoleRecord { root, purpose })?
        {
            self.roles.retain(budget, handle)?;
            return Ok(handle);
        }
        let mut taking = Taking::new(self);
        let root = taking.claim_text(budget, &role.root, root_probe)?;
        let purpose = match selection {
            None => known_purpose.expect("a role without a selection names its purpose"),
            Some((selection, probe)) => {
                RolePurpose::Speculation(taking.claim_later_text(budget, selection, probe)?)
            }
        };
        let handle = taking
            .arenas
            .roles
            .insert(budget, RoleRecord { root, purpose })?;
        taking.hand_on();
        Ok(handle)
    }

    /// Hands the caller's reference to the root; a held one or a refused adoption releases it.
    pub(super) fn adopt(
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

    /// Drops one owner of `owned`; the last frees the record and its texts and returns its holdings.
    pub(super) fn free(&mut self, owned: Owned) -> Option<Freed> {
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

    /// `key`'s cell while its record is live; an analysis key must name its module's own source.
    pub(super) fn cell(&self, key: PhaseKey) -> Option<&Option<Arc<CompletedPhase>>> {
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

    pub(super) fn cell_mut(&mut self, key: PhaseKey) -> Option<&mut Option<Arc<CompletedPhase>>> {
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

    pub(super) fn resolve_module(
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
            standard: record.standard,
            source: record.source,
        })
    }

    pub(super) fn counts(&self) -> ArenaCounts {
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

    fn probe(&self, budget: &dyn Budget, text: &str) -> Result<TextProbe, CompilerError> {
        let fingerprint = self.texts.fingerprint(budget, text)?;
        let found = self.texts.find(budget, fingerprint, text)?;
        Ok(TextProbe { fingerprint, found })
    }
}

/// Releases `owned` and what only it kept alive; results drop after `free` has returned, so a
/// `free` that leases the store frees them outside the lease.
pub(super) fn release_with(owned: Owned, free: &mut impl FnMut(Owned) -> Option<Freed>) {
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

fn same_program(
    budget: &dyn Budget,
    record: &ProgramRecord,
    modules: &[ModuleHandle],
    entry: usize,
    implicit_prelude: Option<ModuleHandle>,
    packages: Option<&Arc<Packages>>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if record.entry != entry || record.packages.as_ref() != packages {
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
