mod admission;
mod source;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash};
use std::ops::{Deref, DerefMut};
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::sync::{Arc, Mutex};

use crate::compiler_control::materialize::{Budget, RetirementPermit, next_len, reserve_map};
use crate::compiler_control::{
    CompilerAnswer, CompilerControl, CompilerError, CompilerProfile, CompilerUsage,
};

use super::accounting::{
    AnalysisRole, ArenaStore, Ledger, ModuleHandle, ProgramHandle, RoleHandle, SourceHandle,
};
use super::root::{RootHandle, ScopedRoot};
use super::{Db, ModuleFile, Program, SourceFile};

const INPUT_KEY_BYTES: u64 = 8;

#[derive(Clone)]
pub struct Request {
    control: CompilerControl,
    sources: Arc<Mutex<RequestState<source::SourceRegistry>>>,
    modules: Arc<Mutex<RequestState<admission::module::ModuleRegistry>>>,
    targets: Arc<Mutex<RequestState<admission::target::TargetRegistry>>>,
    bindings: Arc<Mutex<RequestState<Bindings>>>,
}

enum RequestState<T> {
    Ready(T),
    Leased,
    Poisoned,
}

pub(super) struct RequestLease<T> {
    control: CompilerControl,
    state: Arc<Mutex<RequestState<T>>>,
    value: Option<T>,
}

impl<T> RequestLease<T> {
    fn take(
        control: &CompilerControl,
        state: &Arc<Mutex<RequestState<T>>>,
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
            control: control.clone(),
            state: state.clone(),
            value: Some(value),
        })
    }
}

impl<T> Deref for RequestLease<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value.as_ref().expect("request lease owns its value")
    }
}

impl<T> DerefMut for RequestLease<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value.as_mut().expect("request lease owns its value")
    }
}

impl<T> Drop for RequestLease<T> {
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

#[derive(Default)]
struct Bindings {
    values: Vec<Binding>,
    capacity: u64,
}

struct Binding {
    root: ScopedRoot,
    ledger: Arc<Mutex<RequestState<Ledger>>>,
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

/// One request's stake in one database: its root there and its phase ledger.
#[derive(Clone)]
pub(super) struct Bound {
    control: CompilerControl,
    store: Arc<ArenaStore>,
    root: RootHandle,
    ledger: Arc<Mutex<RequestState<Ledger>>>,
}

impl Bound {
    pub(super) fn store(&self) -> &Arc<ArenaStore> {
        &self.store
    }

    pub(super) fn root(&self) -> RootHandle {
        self.root
    }

    pub(super) fn ledger(&self) -> Result<RequestLease<Ledger>, CompilerError> {
        self.control.poll()?;
        RequestLease::take(&self.control, &self.ledger)
    }
}

impl Request {
    pub fn new(profile: CompilerProfile) -> Self {
        let control = CompilerControl::new(profile);
        Self {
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
        }
    }

    pub(crate) fn control(&self) -> &CompilerControl {
        &self.control
    }

    /// The request's root and ledger in `db`'s store, created on first use.
    pub(super) fn bind(&self, db: &dyn Db) -> Result<Bound, CompilerError> {
        self.control.poll()?;
        let store = db.arena_store();
        let mut lease = RequestLease::take(&self.control, &self.bindings)?;
        let bindings = &mut *lease;
        for binding in &bindings.values {
            self.control.work(1)?;
            if Arc::ptr_eq(binding.root.store(), store) {
                return Ok(binding.bound(&self.control));
            }
        }
        let required = next_len(&self.control, bindings.values.len())?;
        self.control
            .reserve_vec(&mut bindings.values, &mut bindings.capacity, required)?;
        let root = ScopedRoot::new(Arc::clone(store), &self.control)?;
        let ledger = RetirementPermit::new(&self.control, 1)?.create(|| {
            Arc::new(Mutex::new(RequestState::Ready(Ledger::new(
                self.control.clone(),
            ))))
        });
        self.control.poll()?;
        let binding = Binding {
            root,
            ledger: ledger.into_inner(),
        };
        let bound = binding.bound(&self.control);
        bindings.values.push(binding);
        Ok(bound)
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
}

#[derive(Default)]
#[doc(hidden)]
pub struct OperationContext {
    active: RefCell<Option<Active>>,
    inputs: RefCell<Inputs>,
}

/// The arena handles of the inputs an operation is seeded with when its
/// request admits them. No input changes while an operation holds the
/// database, so a seeded input needs no further validation.
#[derive(Default)]
struct Inputs {
    sources: HashMap<SourceFile, SourceHandle>,
    sources_capacity: u64,
    modules: HashMap<ModuleFile, (ModuleHandle, SourceHandle)>,
    modules_capacity: u64,
    program: Option<(Program, ProgramHandle)>,
}

struct Entered<'a> {
    context: &'a OperationContext,
}

impl OperationContext {
    fn enter(
        &self,
        request: &Request,
        bound: Bound,
        role: RoleHandle,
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

pub(crate) fn require_detached(request: &Request) -> Result<(), CompilerError> {
    let control = request.control();
    request.poll()?;
    if salsa::with_attached_database(|_| ()).is_some() {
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
    let control = request.control();
    let bound = request.bind(db)?;
    let role = bound.store().retain_role(control, bound.root(), role)?;
    salsa::attach(db, || {
        let entered = db.operation_context().enter(request, bound, role)?;
        let token = db.cancellation_token();
        let registration = match control.register_signal(move || token.cancel()) {
            Ok(registration) => registration,
            Err(error) => {
                control.stop(error.clone());
                return Err(control.stop_reason().unwrap_or(error));
            }
        };
        control.poll()?;
        let result = salsa::Cancelled::catch(AssertUnwindSafe(|| {
            let value = work();
            db.unwind_if_revision_cancelled();
            value
        }));
        // Retire the lease before Salsa clears this handle's cancellation flag.
        drop(registration);
        drop(entered);
        match result {
            Ok(Ok(value)) => finish_success(control, value),
            Ok(Err(error)) => {
                control.stop(error.clone());
                Err(control.stop_reason().unwrap_or(error))
            }
            Err(salsa::Cancelled::Local) => match control.stop_reason() {
                Some(error) => Err(error),
                None => resume_unwind(Box::new(salsa::Cancelled::Local)),
            },
            Err(salsa::Cancelled::PendingWrite) => {
                control.stop(CompilerError::Invalidated);
                Err(control.stop_reason().unwrap_or(CompilerError::Invalidated))
            }
            Err(other) => resume_unwind(Box::new(other)),
        }
    })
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
        .get(&file)
        .copied();
    seeded.ok_or_else(|| control.stop_error(CompilerError::Invalidated))
}

/// The handles of a module input this operation was seeded with; any other
/// input is refused.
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
    seeded.ok_or_else(|| control.stop_error(CompilerError::Invalidated))
}

pub(super) fn seed_source(
    db: &dyn Db,
    file: SourceFile,
    source: SourceHandle,
) -> Result<(), CompilerError> {
    let control = context(db).request.control;
    let mut inputs = db.operation_context().inputs.borrow_mut();
    let Inputs {
        sources,
        sources_capacity,
        ..
    } = &mut *inputs;
    remember(&control, sources, sources_capacity, file, source)
}

/// Seeds a module and the source file it reads.
pub(super) fn seed_module(
    db: &dyn Db,
    module: ModuleFile,
    handle: ModuleHandle,
    source: SourceHandle,
) -> Result<(), CompilerError> {
    let control = context(db).request.control;
    let file = module.source(db);
    let mut inputs = db.operation_context().inputs.borrow_mut();
    let Inputs {
        sources,
        sources_capacity,
        modules,
        modules_capacity,
        ..
    } = &mut *inputs;
    remember(
        &control,
        modules,
        modules_capacity,
        module,
        (handle, source),
    )?;
    remember(&control, sources, sources_capacity, file, source)
}

/// Seeds the program an operation checks; an operation checks one.
pub(super) fn seed_program(
    db: &dyn Db,
    program: Program,
    handle: ProgramHandle,
) -> Result<(), CompilerError> {
    let control = context(db).request.control;
    control.work(1)?;
    let mut inputs = db.operation_context().inputs.borrow_mut();
    match inputs.program {
        None => {
            inputs.program = Some((program, handle));
            Ok(())
        }
        Some(seeded) if seeded == (program, handle) => Ok(()),
        Some(_) => Err(control.stop_error(CompilerError::Invalidated)),
    }
}

pub(super) fn seeded_program(
    db: &dyn Db,
    program: Program,
) -> Result<ProgramHandle, CompilerError> {
    let control = context(db).request.control;
    control.work(1)?;
    match db.operation_context().inputs.borrow().program {
        Some((seeded, handle)) if seeded == program => Ok(handle),
        _ => Err(control.stop_error(CompilerError::Invalidated)),
    }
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

pub(super) fn outcome<T>(db: &dyn Db, result: Result<T, CompilerError>) -> T {
    match result {
        Ok(value) => {
            db.unwind_if_revision_cancelled();
            value
        }
        Err(error) => {
            let active = context(db);
            active.request.control.stop(error);
            db.cancellation_token().cancel();
            db.unwind_if_revision_cancelled();
            unreachable!("stopped compiler query did not unwind")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerLimits, CompilerProfile};
    use crate::db::SalsaDatabase;
    use crate::db::accounting::{AnalysisPurpose, PhaseKey};
    use salsa::Database;

    fn charge(db: &dyn Db, usage: CompilerUsage) {
        let active = context(db);
        outcome(db, active.request.control.charge(usage));
    }

    fn poll(db: &dyn Db) -> Result<(), CompilerError> {
        context(db).request.control.poll()
    }

    fn role() -> AnalysisRole {
        AnalysisRole {
            root: "main.wzi".into(),
            purpose: AnalysisPurpose::Check,
        }
    }

    fn role_handle(request: &Request, bound: &Bound) -> RoleHandle {
        bound
            .store()
            .retain_role(request.control(), bound.root(), &role())
            .unwrap()
    }

    fn lex_key(request: &Request, bound: &Bound) -> PhaseKey {
        PhaseKey::Lex(
            bound
                .store()
                .retain_source(
                    request.control(),
                    bound.root(),
                    &Arc::from("main.wzi"),
                    &Arc::from(""),
                )
                .unwrap(),
        )
    }

    #[test]
    fn ledger_leases_return_state_after_success_refusal_and_cancellation() {
        let db = SalsaDatabase::default();
        let exact = Request::new(CompilerProfile::default());
        let bound = exact.bind(&db).unwrap();
        let role = role_handle(&exact, &bound);
        let key = lex_key(&exact, &bound);
        for _ in 0..2 {
            assert!(bound.ledger().unwrap().lookup(role, key).unwrap().is_none());
        }

        let refused = Request::new(
            CompilerLimits {
                modules: 0,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        let bound = refused.bind(&db).unwrap();
        let role = role_handle(&refused, &bound);
        let key = lex_key(&refused, &bound);
        let account = bound.ledger().unwrap().begin(role, key).unwrap();
        let error = bound
            .ledger()
            .unwrap()
            .precharge(
                &account,
                CompilerUsage {
                    modules: 1,
                    ..CompilerUsage::default()
                },
            )
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.control.usage().modules, 0);
        assert_eq!(bound.ledger().err(), Some(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));

        let cancelled = Request::new(CompilerProfile::default());
        let bound = cancelled.bind(&db).unwrap();
        let role = role_handle(&cancelled, &bound);
        let key = lex_key(&cancelled, &bound);
        let handle = cancelled.cancel_handle();
        let lease = bound.ledger().unwrap();
        assert!(handle.cancel());
        let error = lease
            .lookup(role, key)
            .err()
            .expect("a cancelled ledger lookup");
        drop(lease);
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(bound.ledger().err(), Some(error.clone()));
        assert_eq!(cancelled.try_publish(), Err(error));
    }

    #[test]
    fn reentrant_ledger_lease_invalidates_the_request() {
        let db = SalsaDatabase::default();
        let request = Request::new(CompilerProfile::default());
        let bound = request.bind(&db).unwrap();
        let lease = bound.ledger().unwrap();
        assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
        drop(lease);
        assert_eq!(request.poll(), Err(CompilerError::Invalidated));
        assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
    }

    #[test]
    fn concurrent_ledger_lease_invalidates_the_request() {
        use std::sync::mpsc;
        use std::time::Duration;

        let db = SalsaDatabase::default();
        let request = Request::new(CompilerProfile::default());
        let bound = request.bind(&db).unwrap();
        let shared = bound.clone();
        let (entered, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let lease = shared.ledger().unwrap();
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
            drop(lease);
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
        release.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(request.poll(), Err(CompilerError::Invalidated));
        assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
    }

    #[test]
    fn a_request_binds_each_database_once_and_releases_its_roots_when_dropped() {
        let first = SalsaDatabase::default();
        let second = SalsaDatabase::default();
        let request = Request::new(CompilerProfile::default());
        let clone = request.clone();
        let bound = request.bind(&first).unwrap();
        let again = clone.bind(&first).unwrap();
        assert_eq!(bound.root(), again.root());
        assert!(Arc::ptr_eq(&bound.ledger, &again.ledger));
        let other = request.bind(&second).unwrap();
        assert!(!Arc::ptr_eq(&other.ledger, &bound.ledger));
        assert_eq!(first.arena_store().counts().roots, 1);
        assert_eq!(second.arena_store().counts().roots, 1);
        lex_key(&request, &bound);
        assert_eq!(first.arena_store().counts().sources, 1);
        drop((bound, again, other));
        drop(request);
        assert_eq!(first.arena_store().counts().roots, 1);
        drop(clone);
        let counts = first.arena_store().counts();
        assert_eq!((counts.roots, counts.sources, counts.texts), (0, 0, 0));
        assert_eq!(second.arena_store().counts().roots, 0);
    }

    #[test]
    fn a_stopped_request_cannot_bind_and_binding_charges_its_root() {
        let db = SalsaDatabase::default();
        let warm = Request::new(CompilerProfile::default());
        warm.bind(&db).unwrap();
        let measured = Request::new(CompilerProfile::default());
        measured.bind(&db).unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0 && usage.storage > 0);
        assert!(warm.usage().storage > usage.storage);
        let exact = Request::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        exact.bind(&db).unwrap();
        assert_eq!(exact.usage(), usage);
        let one_under = Request::new(
            CompilerLimits {
                storage: usage.storage - 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            one_under.bind(&db).err(),
            Some(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(db.arena_store().counts().roots, 3);
        let cancelled = Request::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(cancelled.bind(&db).err(), Some(CompilerError::Cancelled));
        assert_eq!(db.arena_store().counts().roots, 3);
    }

    struct LeaseDropProbe {
        state: Arc<Mutex<Option<std::sync::Weak<ProbeState>>>>,
        dropped_unlocked: Arc<std::sync::atomic::AtomicBool>,
    }

    type ProbeState = Mutex<RequestState<LeaseDropProbe>>;

    impl Drop for LeaseDropProbe {
        fn drop(&mut self) {
            use std::sync::atomic::Ordering;

            let state = self
                .state
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|state| state.upgrade());
            if let Some(state) = state {
                self.dropped_unlocked
                    .store(state.try_lock().is_ok(), Ordering::SeqCst);
            }
        }
    }

    #[test]
    fn a_panicking_lease_poisons_state_and_drops_its_value_unlocked() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let control = CompilerControl::new(CompilerProfile::default());
        let state_link = Arc::new(Mutex::new(None));
        let dropped_unlocked = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(RequestState::Ready(LeaseDropProbe {
            state: state_link.clone(),
            dropped_unlocked: dropped_unlocked.clone(),
        })));
        *state_link.lock().unwrap() = Some(Arc::downgrade(&state));

        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _lease = RequestLease::take(&control, &state).unwrap();
            panic!("lease panic");
        }));
        assert!(result.is_err());
        assert!(dropped_unlocked.load(Ordering::SeqCst));
        assert!(matches!(*state.lock().unwrap(), RequestState::Poisoned));
        assert_eq!(control.poll(), Err(CompilerError::Invalidated));
        assert_eq!(
            RequestLease::take(&control, &state).err(),
            Some(CompilerError::Invalidated)
        );
    }

    #[test]
    fn request_vec_push_has_exact_success_and_sticky_refusal_boundaries() {
        let exact = Request::new(
            CompilerLimits {
                work: 1,
                storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut values = Vec::new();
        let mut capacity = 0;
        exact.push_vec(&mut values, &mut capacity, 7).unwrap();
        assert_eq!(values, vec![7]);
        assert_eq!(capacity, 4);
        assert_eq!(exact.usage().work, 1);
        assert_eq!(
            exact.usage().storage,
            4 * crate::compiler_control::LOGICAL_SLOT_BYTES
        );
        exact.try_publish().unwrap();

        for limits in [
            CompilerLimits {
                work: 0,
                storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES,
                ..CompilerLimits::V1
            },
            CompilerLimits {
                work: 1,
                storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES - 1,
                ..CompilerLimits::V1
            },
        ] {
            let refused = Request::new(limits.validate().unwrap());
            let mut values = Vec::new();
            let mut capacity = 0;
            let error = refused.push_vec(&mut values, &mut capacity, 7).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert!(values.is_empty());
            assert_eq!(capacity, 0);
            assert_eq!(refused.poll(), Err(error.clone()));
            assert_eq!(refused.try_publish(), Err(error));
            assert!(refused.usage().work <= limits.work);
            assert!(refused.usage().storage <= limits.storage);
        }
    }

    #[test]
    fn public_materialization_helpers_preserve_exact_request_limits() {
        let exact = Request::new(
            CompilerLimits {
                work: 17,
                storage: 4,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        exact.lookup(3).unwrap();
        exact.sort(2, 3).unwrap();
        assert_eq!(exact.format_text(format_args!("abc")).unwrap(), "abc");
        assert_eq!(exact.usage().work, 17);
        assert_eq!(exact.usage().storage, 4);
        exact.try_publish().unwrap();

        for limits in [
            CompilerLimits {
                work: 16,
                storage: 4,
                ..CompilerLimits::V1
            },
            CompilerLimits {
                work: 17,
                storage: 3,
                ..CompilerLimits::V1
            },
        ] {
            let refused = Request::new(limits.validate().unwrap());
            let result = (|| {
                refused.lookup(3)?;
                refused.sort(2, 3)?;
                refused.format_text(format_args!("abc"))
            })();
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(refused.poll(), Err(error.clone()));
            assert_eq!(refused.try_publish(), Err(error));
            assert!(refused.usage().work <= limits.work);
            assert!(refused.usage().storage <= limits.storage);
        }
    }

    #[test]
    fn public_format_text_has_exact_success_and_native_failure_boundaries() {
        struct Writes;

        impl std::fmt::Display for Writes {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("x")
            }
        }

        struct RefusesAfterWrite;

        impl std::fmt::Display for RefusesAfterWrite {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("x")?;
                Err(std::fmt::Error)
            }
        }

        struct PanicsAfterWrite;

        impl std::fmt::Display for PanicsAfterWrite {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("x")?;
                panic!("formatter panicked after writing")
            }
        }

        let limits = CompilerLimits {
            work: 1,
            storage: 4,
            ..CompilerLimits::V1
        };
        let exact = Request::new(limits.validate().unwrap());
        assert_eq!(exact.format_text(format_args!("{Writes}")), Ok("x".into()));
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 1,
                storage: 4,
                ..CompilerUsage::default()
            }
        );
        exact.try_publish().unwrap();

        let invalid = Request::new(limits.validate().unwrap());
        assert_eq!(
            invalid.format_text(format_args!("{RefusesAfterWrite}")),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(
            invalid.usage(),
            CompilerUsage {
                work: 1,
                storage: 4,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(invalid.poll(), Err(CompilerError::Invalidated));
        assert_eq!(invalid.try_publish(), Err(CompilerError::Invalidated));

        let panicking = Request::new(limits.validate().unwrap());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = panicking.format_text(format_args!("{PanicsAfterWrite}"));
        }));
        assert!(result.is_err());
        assert_eq!(
            panicking.usage(),
            CompilerUsage {
                work: 1,
                storage: 4,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(panicking.poll(), Err(CompilerError::Invalidated));
        assert_eq!(panicking.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn public_container_and_failure_helpers_share_the_sticky_request_boundary() {
        let exact = Request::new(
            CompilerLimits {
                storage: 2 * 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
                    + crate::compiler_control::LOGICAL_NODE_BYTES,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut map = HashMap::<u8, u8>::new();
        let mut map_capacity = 0;
        exact.reserve_map(&mut map, &mut map_capacity, 1).unwrap();
        let mut set = HashSet::<u8>::new();
        let mut set_capacity = 0;
        exact.reserve_set(&mut set, &mut set_capacity, 1).unwrap();
        exact.nodes(1).unwrap();
        assert_eq!((map_capacity, set_capacity), (4, 4));
        assert_eq!(
            exact.usage().storage,
            2 * 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
                + crate::compiler_control::LOGICAL_NODE_BYTES
        );
        exact.try_publish().unwrap();

        let refused = Request::new(
            CompilerLimits {
                storage: 2 * 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
                    + crate::compiler_control::LOGICAL_NODE_BYTES
                    - 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut map = HashMap::<u8, u8>::new();
        let mut map_capacity = 0;
        refused.reserve_map(&mut map, &mut map_capacity, 1).unwrap();
        let mut set = HashSet::<u8>::new();
        let mut set_capacity = 0;
        refused.reserve_set(&mut set, &mut set_capacity, 1).unwrap();
        let error = refused.nodes(1).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));

        let failed = Request::new(CompilerProfile::default());
        assert_eq!(
            failed.fail(CompilerError::Invalidated),
            CompilerError::Invalidated
        );
        assert_eq!(failed.poll(), Err(CompilerError::Invalidated));
        assert_eq!(failed.try_publish(), Err(CompilerError::Invalidated));
    }

    fn limited(work: u64, storage: u64) -> CompilerControl {
        CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    #[test]
    fn a_remembered_input_grows_the_cache_exactly_and_refuses_one_unit_short() {
        use crate::compiler_control::LOGICAL_SLOT_BYTES;

        let exact = limited(8 + 1, 4 * LOGICAL_SLOT_BYTES);
        let mut known = HashMap::new();
        let mut capacity = 0;
        remember(&exact, &mut known, &mut capacity, 1_u32, 7_u32).unwrap();
        assert_eq!((known.len(), capacity), (1, 4));
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 8 + 1,
                storage: 4 * LOGICAL_SLOT_BYTES,
                ..CompilerUsage::default()
            }
        );
        let again = limited(8 + 1, 0);
        remember(&again, &mut known, &mut capacity, 1, 7).unwrap();
        assert_eq!((known.len(), capacity), (1, 4));

        for (work, storage) in [
            (8, 4 * LOGICAL_SLOT_BYTES),
            (8 + 1, 4 * LOGICAL_SLOT_BYTES - 1),
        ] {
            let short = limited(work, storage);
            let mut known = HashMap::<u32, u32>::new();
            let mut capacity = 0;
            let error = remember(&short, &mut known, &mut capacity, 1, 7).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!((known.len(), capacity), (0, 0));
            assert_eq!(short.poll(), Err(error));
        }
    }

    #[test]
    fn a_conflicting_input_handle_invalidates_and_keeps_the_first() {
        let control = CompilerControl::new(CompilerProfile::default());
        let mut known = HashMap::new();
        let mut capacity = 0;
        remember(&control, &mut known, &mut capacity, 1_u32, 7_u32).unwrap();
        assert_eq!(
            remember(&control, &mut known, &mut capacity, 1, 8),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(known.get(&1), Some(&7));
        assert_eq!(control.poll(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn cancellation_or_a_panic_at_each_input_cache_boundary_leaves_no_entry() {
        use crate::db::arena::tests::{Fault, ProbeBudget};

        let generous = || CompilerControl::new(CompilerProfile::default());
        let probe = ProbeBudget::new(generous(), Fault::None);
        remember(&probe, &mut HashMap::new(), &mut 0, 1_u32, 7_u32).unwrap();
        let (charges, polls) = (probe.charges.get(), probe.polls.get());
        let faults =
            ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
        for fault in faults {
            let probe = ProbeBudget::new(generous(), fault);
            let mut known = HashMap::<u32, u32>::new();
            let mut capacity = 0;
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                remember(&probe, &mut known, &mut capacity, 1, 7)
            }));
            match fault {
                Fault::PanicAfterCharge(_) => assert!(result.is_err()),
                _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
            }
            assert!(known.is_empty());
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Exit {
        Success,
        Error,
        Cancellation,
        Panic,
    }

    #[test]
    fn an_operation_forgets_the_inputs_it_was_seeded_with_however_it_ends() {
        for exit in [Exit::Success, Exit::Error, Exit::Cancellation, Exit::Panic] {
            let db = SalsaDatabase::default();
            let setup = Request::new(CompilerProfile::default());
            let file =
                crate::db::SourceFile::new(&setup, &db, "main.wzi".into(), String::new()).unwrap();
            let first = Request::new(CompilerProfile::default());
            let (_, source) = first.admit_source_input(&db, file).unwrap();
            let ended = std::panic::catch_unwind(AssertUnwindSafe(|| {
                run(&db, &first, &role(), || {
                    seed_source(&db, file, source)?;
                    assert_eq!(seeded_source(&db, file)?, source);
                    match exit {
                        Exit::Success => Ok(()),
                        Exit::Error => Err(CompilerError::Invalidated),
                        Exit::Cancellation => {
                            assert!(first.cancel_handle().cancel());
                            first.poll()
                        }
                        Exit::Panic => panic!("the operation panics"),
                    }
                })
            }));
            match exit {
                Exit::Success => assert_eq!(ended.unwrap(), Ok(())),
                Exit::Error => assert_eq!(ended.unwrap(), Err(CompilerError::Invalidated)),
                Exit::Cancellation => assert_eq!(ended.unwrap(), Err(CompilerError::Cancelled)),
                Exit::Panic => assert!(ended.is_err()),
            }
            let next = Request::new(CompilerProfile::default());
            let inputs = run(&db, &next, &role(), || {
                let inputs = db.operation_context().inputs.borrow();
                Ok((
                    inputs.sources.len(),
                    inputs.sources_capacity,
                    inputs.modules.len(),
                    inputs.modules_capacity,
                ))
            });
            assert_eq!(inputs, Ok((0, 0, 0, 0)), "{exit:?}");
        }
    }

    #[salsa::input]
    struct OrdinaryInput {
        #[returns(copy)]
        value: u32,
    }

    #[salsa::tracked(returns(copy))]
    fn ordinary_query(db: &dyn Db, input: OrdinaryInput) -> u32 {
        charge(
            db,
            CompilerUsage {
                work: 2,
                ..CompilerUsage::default()
            },
        );
        input.value(db)
    }

    /// The warm-up request stays alive so every later request finds its role
    /// and root capacity in place and pays the same bill.
    #[test]
    fn a_budget_stop_leaves_the_database_handle_ready_for_a_new_operation() {
        let db = SalsaDatabase::default();
        let input = OrdinaryInput::new(&db, 7);
        let warm = Request::new(CompilerProfile::default());
        assert_eq!(
            run(&db, &warm, &role(), || Ok(ordinary_query(&db, input))),
            Ok(7)
        );
        let measured = Request::new(CompilerProfile::default());
        assert_eq!(
            run(&db, &measured, &role(), || Ok(ordinary_query(&db, input))),
            Ok(7)
        );
        let full = measured.control().usage().work;
        let limited = Request::new(
            CompilerLimits {
                work: full - 1,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        let first = run(&db, &limited, &role(), || Ok(ordinary_query(&db, input)));
        assert_eq!(first, Err(limited.control().stop_reason().unwrap()));
        assert!(!db.cancellation_token().is_cancelled());

        let next = Request::new(CompilerProfile::default());
        assert_eq!(
            run(&db, &next, &role(), || Ok(ordinary_query(&db, input))),
            Ok(7)
        );
        assert_eq!(next.control().usage().work, full);
    }

    #[test]
    fn a_retired_handle_cannot_cancel_the_next_operation_on_the_same_database() {
        let db = SalsaDatabase::default();
        let first = Request::new(CompilerProfile::default());
        let old_handle = first.control().cancel_handle();
        assert_eq!(run(&db, &first, &role(), || poll(&db)), Ok(()));

        let next = Request::new(CompilerProfile::default());
        assert_eq!(
            run(&db, &next, &role(), || {
                assert!(old_handle.cancel());
                poll(&db)
            }),
            Ok(())
        );
        assert!(!db.cancellation_token().is_cancelled());
        assert_eq!(
            first.control().stop_reason(),
            Some(CompilerError::Cancelled)
        );
        assert_eq!(next.control().stop_reason(), None);
    }

    #[test]
    fn an_active_database_binding_rejects_a_second_operation() {
        let db = SalsaDatabase::default();
        let first = Request::new(CompilerProfile::default());
        let bound = first.bind(&db).unwrap();
        let role_handle = role_handle(&first, &bound);
        let entered = db
            .operation_context()
            .enter(&first, bound, role_handle)
            .unwrap();
        let next = Request::new(CompilerProfile::default());
        let called = std::cell::Cell::new(false);
        assert_eq!(
            run(&db, &next, &role(), || {
                called.set(true);
                Ok(())
            }),
            Err(CompilerError::Invalidated)
        );
        assert!(!called.get());
        drop(entered);
    }

    #[test]
    fn an_external_attachment_cannot_own_the_operation_token_reset() {
        let db = SalsaDatabase::default();
        let first = Request::new(CompilerProfile::default());
        let called = std::cell::Cell::new(false);
        db.attach(|_| {
            assert_eq!(
                run(&db, &first, &role(), || {
                    called.set(true);
                    Ok(())
                }),
                Err(CompilerError::Invalidated)
            );
            assert!(!db.cancellation_token().is_cancelled());
        });
        assert!(!called.get());
        let next = Request::new(CompilerProfile::default());
        assert_eq!(run(&db, &next, &role(), || poll(&db)), Ok(()));
    }

    #[test]
    fn a_published_request_cannot_start_another_analysis() {
        let db = SalsaDatabase::default();
        let request = Request::new(CompilerProfile::default());
        request.control().try_publish().unwrap();
        let called = std::cell::Cell::new(false);
        assert_eq!(
            run(&db, &request, &role(), || {
                called.set(true);
                Ok(())
            }),
            Err(CompilerError::Invalidated)
        );
        assert!(!called.get());
        assert!(!db.cancellation_token().is_cancelled());
        let next = Request::new(CompilerProfile::default());
        assert_eq!(run(&db, &next, &role(), || poll(&db)), Ok(()));
    }

    #[test]
    fn overlapping_bindings_stop_the_shared_request_before_publication() {
        use std::sync::mpsc;
        use std::time::Duration;

        let request = Request::new(CompilerProfile::default());
        let shared = request.clone();
        let (entered, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let db = SalsaDatabase::default();
            run(&db, &shared, &role(), || {
                entered.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(10)).unwrap();
                poll(&db)
            })
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let db = SalsaDatabase::default();
        let called = std::cell::Cell::new(false);
        let second = run(&db, &request, &role(), || {
            called.set(true);
            Ok(())
        });
        release.send(()).unwrap();
        let first = worker.join().unwrap();
        assert_eq!(second, Err(CompilerError::Invalidated));
        assert_eq!(first, Err(CompilerError::Invalidated));
        assert!(!called.get());
        assert_eq!(
            request.control().try_publish(),
            Err(CompilerError::Invalidated)
        );
        assert!(!db.cancellation_token().is_cancelled());
    }
}
