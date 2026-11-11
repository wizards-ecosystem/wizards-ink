use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::ThreadId;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_vec, text_eq};
use crate::db::queries::CheckedProgram;
use crate::db::root::{Owned, RootHandle};
use crate::package::Packages;

use super::arenas::release_with;
use super::{
    AnalysisRole, ArenaCounts, Arenas, CompletedPhase, ModuleHandle, ModuleTexts, PhaseKey,
    ProgramHandle, ProgramParts, RoleHandle, SourceHandle, invalid,
};

pub(in crate::db) const RELEASE_ON_LEASING_THREAD: &str =
    "an arena release on the thread that holds the store's lease would wait for itself";

#[cfg(test)]
thread_local! {
    static RETURN_OBSERVER: std::cell::RefCell<Option<ReturnObserver>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
type ReturnObserver = Box<dyn FnMut(ArenaCounts)>;

enum StoreArenas {
    Ready(Box<Arenas>),
    Leased(ThreadId),
}

struct StoreState {
    arenas: StoreArenas,
    counts: ArenaCounts,
}

#[cfg(test)]
#[must_use]
pub(in crate::db) struct ObservedReturns;

#[cfg(test)]
impl Drop for ObservedReturns {
    fn drop(&mut self) {
        RETURN_OBSERVER.with(|observer| observer.borrow_mut().take());
    }
}

/// One database's arenas: metered work runs on a lease outside the mutex; releases wait for it
/// and charge nothing.
/// Results drop after the lease returns, and failures release first, so it returns the arenas whole.
pub(crate) struct ArenaStore {
    state: Mutex<StoreState>,
    returned: Condvar,
    #[cfg(test)]
    inside_next_lease: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl ArenaStore {
    pub(crate) fn counts(&self) -> ArenaCounts {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .counts
    }

    pub(in crate::db) fn open_root(
        &self,
        budget: &dyn Budget,
    ) -> Result<RootHandle, CompilerError> {
        self.lease(budget)?.roots.create(budget)
    }

    /// Releases `root` and everything only it kept alive.
    pub(in crate::db) fn release_root(&self, root: RootHandle) {
        let Some(record) = self.lease_for_release().roots.release(root) else {
            return;
        };
        for owned in record.into_members() {
            release_with(owned, &mut |owned| self.lease_for_release().free(owned));
        }
    }

    pub(in crate::db) fn retain_source(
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

    pub(in crate::db) fn retain_module(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        name: &Arc<str>,
        original_path: &Arc<str>,
        source: SourceHandle,
        standard: bool,
    ) -> Result<ModuleHandle, CompilerError> {
        let mut arenas = self.lease(budget)?;
        let module = arenas.intern_module(budget, name, original_path, source, standard)?;
        arenas.adopt(budget, root, Owned::Module(module))?;
        Ok(module)
    }

    pub(in crate::db) fn retain_program(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
        modules: &[ModuleHandle],
        entry: usize,
        implicit_prelude: Option<ModuleHandle>,
        packages: Option<&Arc<Packages>>,
    ) -> Result<ProgramHandle, CompilerError> {
        let mut arenas = self.lease(budget)?;
        let program = arenas.intern_program(budget, modules, entry, implicit_prelude, packages)?;
        arenas.adopt(budget, root, Owned::Program(program))?;
        Ok(program)
    }

    pub(in crate::db) fn retain_role(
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

    pub(in crate::db) fn resolve_module(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<ModuleTexts, CompilerError> {
        self.lease(budget)?.resolve_module(budget, module)
    }

    pub(in crate::db) fn source_text(
        &self,
        budget: &dyn Budget,
        source: SourceHandle,
    ) -> Result<Arc<str>, CompilerError> {
        let arenas = self.lease(budget)?;
        let record = *arenas.sources.resolve(budget, source)?;
        Ok(Arc::clone(arenas.texts.resolve(budget, record.text)?))
    }

    /// The canonical file and the text of `source`.
    pub(in crate::db) fn resolve_source(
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

    /// Whether `module` is the prelude: the embedded standard source with the prelude's name.
    pub(in crate::db) fn is_prelude(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<bool, CompilerError> {
        let arenas = self.lease(budget)?;
        let record = *arenas.modules.resolve(budget, module)?;
        if !record.standard {
            return Ok(false);
        }
        let name = arenas.texts.resolve(budget, record.name)?;
        text_eq(budget, name, crate::project::PRELUDE)
    }

    pub(in crate::db) fn module_source(
        &self,
        budget: &dyn Budget,
        module: ModuleHandle,
    ) -> Result<SourceHandle, CompilerError> {
        Ok(self.lease(budget)?.modules.resolve(budget, module)?.source)
    }

    /// A copy of `program`'s fields, its module list in slots charged first.
    pub(in crate::db) fn resolve_program(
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
            packages: record.packages.clone(),
        })
    }

    /// The result published in `key`'s cell, retained for the caller.
    pub(in crate::db) fn published(
        &self,
        budget: &dyn Budget,
        key: PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        let arenas = self.lease(budget)?;
        budget.work(1)?;
        let Some(cell) = arenas.cell(key) else {
            return invalid(budget);
        };
        let Some(node) = cell else {
            budget.poll()?;
            return Ok(None);
        };
        let retained = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(node));
        Ok(Some(retained.into_inner()))
    }

    /// Leases the store to publish `key`'s result: record live, cell empty, operation running.
    pub(in crate::db) fn prepare_cell(
        &self,
        budget: &dyn Budget,
        key: PhaseKey,
    ) -> Result<PreparedCell<'_>, CompilerError> {
        let mut lease = self.lease(budget)?;
        let empty = matches!(lease.cell_mut(key), Some(None));
        if !empty {
            return invalid(budget);
        }
        budget.poll()?;
        Ok(PreparedCell { lease, key })
    }

    pub(in crate::db) fn published_root_check(
        &self,
        budget: &dyn Budget,
        root: RootHandle,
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

    /// The check published for `program`: a transient reference for the caller's prepaid handle.
    pub(in crate::db) fn published_check(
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

    /// Leases the store to publish `program`'s check: record live, cell empty, operation running.
    pub(in crate::db) fn prepare_check(
        &self,
        budget: &dyn Budget,
        program: ProgramHandle,
    ) -> Result<PreparedCheck<'_>, CompilerError> {
        let mut lease = self.lease(budget)?;
        let empty = matches!(
            lease.programs.arena.get_mut(program),
            Some(record) if record.check.is_none()
        );
        if !empty {
            return invalid(budget);
        }
        budget.poll()?;
        Ok(PreparedCheck { lease, program })
    }

    /// Makes `root` an owner of the live record `owned` names.
    pub(in crate::db) fn adopt(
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
    pub(in crate::db) fn mutex_is_available(&self) -> bool {
        self.state.try_lock().is_ok()
    }

    /// `work`, run on the leasing thread as soon as the next metered lease is out.
    #[cfg(test)]
    pub(in crate::db) fn inside_next_lease(&self, work: impl FnOnce() + Send + 'static) {
        *self.inside_next_lease.lock().unwrap() = Some(Box::new(work));
    }

    fn lease(&self, budget: &dyn Budget) -> Result<StoreLease<'_>, CompilerError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let leased = StoreArenas::Leased(std::thread::current().id());
        let arenas = match std::mem::replace(&mut state.arenas, leased) {
            StoreArenas::Ready(arenas) => arenas,
            holder @ StoreArenas::Leased(_) => {
                state.arenas = holder;
                drop(state);
                return invalid(budget);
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

    #[cfg(test)]
    fn run_inside_lease(&self) {
        let work = self.inside_next_lease.lock().unwrap().take();
        if let Some(work) = work {
            work();
        }
    }
}

impl fmt::Debug for ArenaStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ArenaStore").finish_non_exhaustive()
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

/// A cell and the store lease that will fill it.
pub(in crate::db) struct PreparedCell<'lease> {
    lease: StoreLease<'lease>,
    key: PhaseKey,
}

impl PreparedCell<'_> {
    pub(in crate::db) fn publish(mut self, node: Arc<CompletedPhase>) {
        *self
            .lease
            .cell_mut(self.key)
            .expect("a prepared cell stays live") = Some(node);
        self.lease.cells += 1;
    }
}

/// A program's check cell and the store lease that will fill it.
pub(in crate::db) struct PreparedCheck<'lease> {
    lease: StoreLease<'lease>,
    program: ProgramHandle,
}

impl PreparedCheck<'_> {
    pub(in crate::db) fn publish(mut self, checked: Arc<CheckedProgram>) {
        self.lease
            .programs
            .arena
            .get_mut(self.program)
            .expect("a prepared check stays live")
            .check = Some(checked);
        self.lease.cells += 1;
    }
}

/// A guard under which `observe` sees the counts each time a store returns a lease on this thread.
#[cfg(test)]
pub(in crate::db) fn observe_returns(
    observe: impl FnMut(ArenaCounts) + 'static,
) -> ObservedReturns {
    RETURN_OBSERVER.with(|observer| *observer.borrow_mut() = Some(Box::new(observe)));
    ObservedReturns
}

#[cfg(test)]
fn observe_return(counts: ArenaCounts) {
    RETURN_OBSERVER.with(|observer| {
        if let Some(observe) = observer.borrow_mut().as_mut() {
            observe(counts);
        }
    });
}
