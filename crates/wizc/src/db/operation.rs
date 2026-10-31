mod admission;
mod source;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::ops::{Deref, DerefMut};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::compiler_control::materialize::{
    Budget, RetirementPermit, next_len, reserve_map, reserve_set,
};
use crate::compiler_control::{
    CompilerAnswer, CompilerControl, CompilerError, CompilerProfile, CompilerUsage,
};

use super::accounting::{
    AnalysisPurpose, AnalysisRole, ArenaStore, Ledger, ModuleHandle, RoleHandle, SourceHandle,
};
use super::root::{RootHandle, ScopedRoot};
use super::{Db, ModuleFile, SourceFile};

pub(in crate::db) use admission::ProgramInputs;

const INPUT_KEY_BYTES: u64 = 8;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct Request {
    id: u64,
    control: CompilerControl,
    sources: Arc<Mutex<RequestState<source::SourceRegistry>>>,
    modules: Arc<Mutex<RequestState<admission::module::ModuleRegistry>>>,
    targets: Arc<Mutex<RequestState<admission::target::TargetRegistry>>>,
    bindings: Arc<Mutex<RequestState<Bindings>>>,
    operating: Arc<AtomicBool>,
}

impl fmt::Debug for Request {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Request").finish_non_exhaustive()
    }
}

/// The request's one running operation, released when dropped.
struct Claimed<'flag>(&'flag AtomicBool);

impl Drop for Claimed<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

enum RequestState<T> {
    Ready(T),
    Leased,
    Poisoned,
}

pub(super) struct RequestLease<'control, T> {
    control: &'control CompilerControl,
    state: &'control Mutex<RequestState<T>>,
    value: Option<T>,
}

impl<'control, T> RequestLease<'control, T> {
    fn take(
        control: &'control CompilerControl,
        state: &'control Mutex<RequestState<T>>,
    ) -> Result<Self, CompilerError> {
        let value = match state.lock() {
            Ok(mut stored) => {
                let current = std::mem::replace(&mut *stored, RequestState::Leased);
                let value = match current {
                    RequestState::Ready(value) => Some(value),
                    RequestState::Leased => None,
                    RequestState::Poisoned => {
                        *stored = RequestState::Poisoned;
                        None
                    }
                };
                drop(stored);
                value
            }
            Err(poisoned) => {
                let mut stored = poisoned.into_inner();
                let retired = std::mem::replace(&mut *stored, RequestState::Poisoned);
                drop(stored);
                control.stop(CompilerError::Invalidated);
                drop(retired);
                return Err(control.stop_reason().unwrap_or(CompilerError::Invalidated));
            }
        };
        let Some(value) = value else {
            control.stop(CompilerError::Invalidated);
            return Err(control.stop_reason().unwrap_or(CompilerError::Invalidated));
        };
        Ok(Self {
            control,
            state,
            value: Some(value),
        })
    }
}

impl<T> Deref for RequestLease<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value.as_ref().expect("request lease owns its value")
    }
}

impl<T> DerefMut for RequestLease<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value.as_mut().expect("request lease owns its value")
    }
}

impl<T> Drop for RequestLease<'_, T> {
    fn drop(&mut self) {
        let Some(value) = self.value.take() else {
            return;
        };
        let panicking = std::thread::panicking();
        let mut value = Some(value);
        let mut returned = false;
        let retired = match self.state.lock() {
            Ok(mut stored) => {
                if !panicking && matches!(*stored, RequestState::Leased) {
                    if let Some(value) = value.take() {
                        *stored = RequestState::Ready(value);
                        returned = true;
                        RequestState::Leased
                    } else {
                        std::mem::replace(&mut *stored, RequestState::Poisoned)
                    }
                } else {
                    std::mem::replace(&mut *stored, RequestState::Poisoned)
                }
            }
            Err(poisoned) => {
                let mut stored = poisoned.into_inner();
                std::mem::replace(&mut *stored, RequestState::Poisoned)
            }
        };
        if !returned {
            let stop = || self.control.stop(CompilerError::Invalidated);
            if panicking {
                let _ = std::panic::catch_unwind(AssertUnwindSafe(stop));
            } else {
                stop();
            }
        }
        drop(retired);
        drop(value);
    }
}

/// Requests' roots and ledgers in databases, held by a request for its
/// lifetime or by a use of one database for the use.
#[derive(Default)]
pub(in crate::db) struct Bindings {
    values: Vec<Binding>,
    capacity: u64,
}

struct Binding {
    request: u64,
    root: ScopedRoot,
    ledger: Arc<Mutex<RequestState<Box<Ledger>>>>,
}

impl Binding {
    fn bound(&self, control: &CompilerControl) -> Bound {
        Bound {
            control: control.clone(),
            store: Arc::clone(self.root.store()),
            root: self.root.root(),
            ledger: Arc::clone(&self.ledger),
        }
    }
}

impl Bindings {
    /// `request`'s root and ledger in `store`, created on first use.
    pub(in crate::db) fn bind(
        &mut self,
        request: &Request,
        store: &Arc<ArenaStore>,
    ) -> Result<Bound, CompilerError> {
        let control = &request.control;
        for binding in &self.values {
            control.work(1)?;
            if binding.request == request.id && Arc::ptr_eq(binding.root.store(), store) {
                return Ok(binding.bound(control));
            }
        }
        let required = next_len(control, self.values.len())?;
        control.reserve_vec(&mut self.values, &mut self.capacity, required)?;
        let root = ScopedRoot::new(Arc::clone(store), control)?;
        control.nodes(1)?;
        control.work(1)?;
        let payload =
            RetirementPermit::new(control, 1)?.create(|| Box::new(Ledger::new(control.clone())));
        let ledger = RetirementPermit::new(control, 1)?
            .create(|| Arc::new(Mutex::new(RequestState::Ready(payload.into_inner()))));
        control.poll()?;
        let binding = Binding {
            request: request.id,
            root,
            ledger: ledger.into_inner(),
        };
        let bound = binding.bound(control);
        self.values.push(binding);
        Ok(bound)
    }
}

/// One request's stake in one database: its root there and its phase ledger.
#[derive(Clone)]
pub(super) struct Bound {
    control: CompilerControl,
    store: Arc<ArenaStore>,
    root: RootHandle,
    ledger: Arc<Mutex<RequestState<Box<Ledger>>>>,
}

impl Bound {
    pub(super) fn store(&self) -> &Arc<ArenaStore> {
        &self.store
    }

    pub(super) fn root(&self) -> RootHandle {
        self.root
    }

    pub(super) fn ledger(&self) -> Result<RequestLease<'_, Box<Ledger>>, CompilerError> {
        self.control.poll()?;
        RequestLease::take(&self.control, &self.ledger)
    }
}

impl Request {
    pub fn new(profile: CompilerProfile) -> Self {
        let control = CompilerControl::new(profile);
        Self {
            id: NEXT_REQUEST.fetch_add(1, Ordering::Relaxed),
            control,
            sources: Arc::new(Mutex::new(RequestState::Ready(
                source::SourceRegistry::default(),
            ))),
            modules: Arc::new(Mutex::new(RequestState::Ready(
                admission::module::ModuleRegistry::default(),
            ))),
            targets: Arc::new(Mutex::new(RequestState::Ready(
                admission::target::TargetRegistry::default(),
            ))),
            bindings: Arc::new(Mutex::new(RequestState::Ready(Bindings::default()))),
            operating: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Claims the request for one operation; a second, overlapping one stops it.
    fn claim(&self) -> Result<Claimed<'_>, CompilerError> {
        if self.operating.swap(true, Ordering::AcqRel) {
            return Err(self.stop(CompilerError::Invalidated));
        }
        Ok(Claimed(&self.operating))
    }

    pub(crate) fn control(&self) -> &CompilerControl {
        &self.control
    }

    /// The request's root and ledger in `db`'s store, created on first use:
    /// private to the use open on `db`, or else the request's own.
    pub(super) fn bind(&self, db: &dyn Db) -> Result<Bound, CompilerError> {
        self.control.poll()?;
        let store = db.arena_store();
        if let Some(bound) = db.uses().bind(self, store)? {
            return Ok(bound);
        }
        RequestLease::take(&self.control, &self.bindings)?.bind(self, store)
    }

    pub fn cancel_handle(&self) -> crate::compiler_control::CancellationHandle {
        self.control.cancel_handle()
    }

    pub fn poll(&self) -> Result<(), CompilerError> {
        self.control.charge(CompilerUsage::default())
    }

    #[doc(hidden)]
    pub fn work(&self, amount: u64) -> Result<(), CompilerError> {
        self.control.work(amount)
    }

    #[doc(hidden)]
    pub fn lookup(&self, key_bytes: u64) -> Result<(), CompilerError> {
        self.control.lookup(key_bytes)
    }

    #[doc(hidden)]
    pub fn nodes(&self, amount: u64) -> Result<(), CompilerError> {
        self.control.nodes(amount)
    }

    #[doc(hidden)]
    pub fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.control.sort(items, key_bytes)
    }

    pub fn try_publish(&self) -> Result<(), CompilerError> {
        self.control.try_publish()
    }

    /// Logical resource accounting for deterministic stress and fuzz checks.
    #[doc(hidden)]
    pub fn usage(&self) -> CompilerUsage {
        self.control.usage()
    }

    pub fn reserve_vec<T>(
        &self,
        values: &mut Vec<T>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        self.control.reserve_vec(values, logical_capacity, required)
    }

    #[doc(hidden)]
    pub fn reserve_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        crate::compiler_control::materialize::reserve_map(
            &self.control,
            values,
            logical_capacity,
            required,
        )
    }

    #[doc(hidden)]
    pub fn reserve_set<T: Eq + Hash, S: BuildHasher>(
        &self,
        values: &mut HashSet<T, S>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        crate::compiler_control::materialize::reserve_set(
            &self.control,
            values,
            logical_capacity,
            required,
        )
    }

    #[doc(hidden)]
    pub fn push_vec<T>(
        &self,
        values: &mut Vec<T>,
        logical_capacity: &mut u64,
        value: T,
    ) -> Result<(), CompilerError> {
        self.control.charge_work(1)?;
        let required = values
            .len()
            .checked_add(1)
            .ok_or_else(|| self.control.stop_error(CompilerError::AllocationFailed))?;
        self.control
            .reserve_vec(values, logical_capacity, required)?;
        values.push(value);
        self.poll()
    }

    pub fn copy_text(&self, text: &str) -> Result<String, CompilerError> {
        self.control.copy_text(text)
    }

    #[doc(hidden)]
    pub fn copy_temporary_text(&self, text: &str) -> Result<String, CompilerError> {
        crate::compiler_control::materialize::copy_owned_text(&self.control, text)
    }

    #[doc(hidden)]
    pub fn text_eq(&self, left: &str, right: &str) -> Result<bool, CompilerError> {
        crate::compiler_control::materialize::text_eq(&self.control, left, right)
    }

    pub(crate) fn copy_shared_text(&self, text: &str) -> Result<Arc<str>, CompilerError> {
        source::record(&self.control, 0)?;
        source::retain_text(&self.control, text)
    }

    pub fn format_text(&self, arguments: std::fmt::Arguments<'_>) -> Result<String, CompilerError> {
        self.control.format_text(arguments)
    }

    #[doc(hidden)]
    pub fn format_temporary_text(
        &self,
        arguments: std::fmt::Arguments<'_>,
    ) -> Result<String, CompilerError> {
        crate::compiler_control::materialize::format_owned_text(&self.control, arguments)
    }

    #[doc(hidden)]
    pub fn run_external_callback<R>(&self, callback: impl FnOnce() -> R) -> R {
        crate::compiler_control::materialize::run_external_callback(&self.control, callback)
    }

    pub fn prepare_json(&self, value: &serde_json::Value) -> Result<String, CompilerError> {
        crate::compiler_control::prepare_answer_json(&self.control, value)
    }

    pub fn prepare_text(&self, text: &str) -> Result<String, CompilerError> {
        crate::compiler_control::prepare_answer_text(&self.control, text)
    }

    pub fn answer(&self) -> Result<CompilerAnswer<'_>, CompilerError> {
        CompilerAnswer::new(&self.control)
    }

    #[doc(hidden)]
    pub fn fail(&self, error: CompilerError) -> CompilerError {
        self.stop(error)
    }

    pub(crate) fn admit_source(&self, path: &str, text: &str) -> Result<(), CompilerError> {
        self.source_admission(path, text).map(|_| ())
    }

    fn stop(&self, error: CompilerError) -> CompilerError {
        self.control.stop(error.clone());
        self.control.stop_reason().unwrap_or(error)
    }
}

/// The request, database stake and role of the operation attached to a database.
#[derive(Clone)]
pub(super) struct Active {
    pub(super) request: Request,
    pub(super) bound: Bound,
    pub(super) role: RoleHandle,
    pub(super) speculative: bool,
}

#[derive(Default)]
#[doc(hidden)]
pub(crate) struct OperationContext {
    active: RefCell<Option<Active>>,
    inputs: RefCell<Inputs>,
}

/// The inputs an operation admitted. Its request's root owns their records
/// until the request or its use ends, so a seeded handle stays live for the
/// whole operation and needs no further validation.
#[derive(Default)]
struct Inputs {
    sources: HashSet<SourceFile>,
    sources_capacity: u64,
    modules: HashMap<ModuleFile, SourceFile>,
    modules_capacity: u64,
}

struct Entered<'context> {
    context: &'context OperationContext,
}

impl OperationContext {
    fn enter(
        &self,
        request: &Request,
        bound: Bound,
        role: RoleHandle,
        speculative: bool,
    ) -> Result<Entered<'_>, CompilerError> {
        let mut active = self.active.borrow_mut();
        if active.is_some() {
            request.control.stop(CompilerError::Invalidated);
            return Err(request
                .control
                .stop_reason()
                .unwrap_or(CompilerError::Invalidated));
        }
        *active = Some(Active {
            request: request.clone(),
            bound,
            role,
            speculative,
        });
        Ok(Entered { context: self })
    }

    fn active(&self) -> Active {
        self.active
            .borrow()
            .as_ref()
            .expect("compiler query requires an active operation")
            .clone()
    }
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        self.context.active.borrow_mut().take();
        self.context.inputs.take();
    }
}

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static OPERATING: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as inside an operation until dropped.
struct Operating;

impl Operating {
    fn enter() -> Self {
        OPERATING.with(|operating| operating.set(true));
        Self
    }
}

impl Drop for Operating {
    fn drop(&mut self) {
        OPERATING.with(|operating| operating.set(false));
    }
}

/// Refuses to start an operation on a thread that is already inside one.
pub(crate) fn require_detached(request: &Request) -> Result<(), CompilerError> {
    let control = request.control();
    request.poll()?;
    if OPERATING.with(Cell::get) {
        control.stop(CompilerError::Invalidated);
        return Err(control.stop_reason().unwrap_or(CompilerError::Invalidated));
    }
    Ok(())
}

pub(super) fn run<T>(
    db: &dyn Db,
    request: &Request,
    role: &AnalysisRole,
    work: impl FnOnce() -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    require_detached(request)?;
    let claimed = request.claim()?;
    let control = request.control();
    let bound = request.bind(db)?;
    let speculative = matches!(role.purpose, AnalysisPurpose::Speculation { .. });
    let role = bound.store().retain_role(control, bound.root(), role)?;
    let operating = Operating::enter();
    let entered = db
        .operation_context()
        .enter(request, bound, role, speculative)?;
    control.poll()?;
    let result = work();
    drop(entered);
    drop(operating);
    drop(claimed);
    match result {
        Ok(value) => finish_success(control, value),
        Err(error) => {
            control.stop(error.clone());
            Err(control.stop_reason().unwrap_or(error))
        }
    }
}

pub(super) fn finish_success<T>(
    budget: &(impl Budget + ?Sized),
    value: T,
) -> Result<T, CompilerError> {
    budget.poll()?;
    Ok(value)
}

pub(super) fn context(db: &dyn Db) -> Active {
    db.operation_context().active()
}

/// The handle of a source input this operation was seeded with; any other
/// input is refused.
pub(super) fn seeded_source(db: &dyn Db, file: SourceFile) -> Result<SourceHandle, CompilerError> {
    let control = context(db).request.control;
    control.lookup(INPUT_KEY_BYTES)?;
    let seeded = db
        .operation_context()
        .inputs
        .borrow()
        .sources
        .contains(&file);
    match seeded {
        true => Ok(file.0),
        false => Err(control.stop_error(CompilerError::Invalidated)),
    }
}

/// The handles of a module input this operation was seeded with and of its
/// source; any other input is refused.
pub(super) fn seeded_module(
    db: &dyn Db,
    module: ModuleFile,
) -> Result<(ModuleHandle, SourceHandle), CompilerError> {
    let control = context(db).request.control;
    control.lookup(INPUT_KEY_BYTES)?;
    let seeded = db
        .operation_context()
        .inputs
        .borrow()
        .modules
        .get(&module)
        .copied();
    match seeded {
        Some(source) => Ok((module.0, source.0)),
        None => Err(control.stop_error(CompilerError::Invalidated)),
    }
}

pub(super) fn seed_source(db: &dyn Db, file: SourceFile) -> Result<(), CompilerError> {
    let control = context(db).request.control;
    let mut inputs = db.operation_context().inputs.borrow_mut();
    let Inputs {
        sources,
        sources_capacity,
        ..
    } = &mut *inputs;
    remember_source(&control, sources, sources_capacity, file)
}

/// Seeds a module and the source it reads.
pub(super) fn seed_module(
    db: &dyn Db,
    module: ModuleFile,
    source: SourceFile,
) -> Result<(), CompilerError> {
    let control = context(db).request.control;
    let mut inputs = db.operation_context().inputs.borrow_mut();
    let Inputs {
        sources,
        sources_capacity,
        modules,
        modules_capacity,
        ..
    } = &mut *inputs;
    remember(&control, modules, modules_capacity, module, source)?;
    remember_source(&control, sources, sources_capacity, source)
}

fn remember<K: Copy + Eq + Hash, V: Copy + Eq>(
    budget: &dyn Budget,
    known: &mut HashMap<K, V>,
    capacity: &mut u64,
    key: K,
    value: V,
) -> Result<(), CompilerError> {
    budget.lookup(INPUT_KEY_BYTES)?;
    match known.get(&key) {
        Some(existing) if *existing == value => return Ok(()),
        Some(_) => return Err(budget.stop_error(CompilerError::Invalidated)),
        None => {}
    }
    let required = next_len(budget, known.len())?;
    reserve_map(budget, known, capacity, required)?;
    known.insert(key, value);
    Ok(())
}

fn remember_source(
    budget: &dyn Budget,
    known: &mut HashSet<SourceFile>,
    capacity: &mut u64,
    source: SourceFile,
) -> Result<(), CompilerError> {
    budget.lookup(INPUT_KEY_BYTES)?;
    if known.contains(&source) {
        return Ok(());
    }
    let required = next_len(budget, known.len())?;
    reserve_set(budget, known, capacity, required)?;
    known.insert(source);
    Ok(())
}

#[cfg(test)]
mod tests;
