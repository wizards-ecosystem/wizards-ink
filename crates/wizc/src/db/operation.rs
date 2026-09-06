mod admission;
mod source;

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile, CompilerUsage};

use super::Db;
use super::accounting::{AnalysisRole, Ledger};

#[derive(Clone)]
pub struct Request {
    control: CompilerControl,
    ledger: Arc<Mutex<Ledger>>,
    sources: Arc<Mutex<source::SourceRegistry>>,
    admissions: Arc<Mutex<admission::Admissions>>,
}

impl Request {
    pub fn new(profile: CompilerProfile) -> Self {
        let control = CompilerControl::new(profile);
        Self {
            ledger: Arc::new(Mutex::new(Ledger::new(control.clone()))),
            control,
            sources: Arc::new(Mutex::new(source::SourceRegistry::default())),
            admissions: Arc::new(Mutex::new(admission::Admissions::default())),
        }
    }

    pub(crate) fn control(&self) -> &CompilerControl {
        &self.control
    }

    pub(super) fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().expect("compiler ledger poisoned")
    }

    pub fn cancel_handle(&self) -> crate::compiler_control::CancellationHandle {
        self.control.cancel_handle()
    }

    pub fn poll(&self) -> Result<(), CompilerError> {
        self.control.charge(CompilerUsage::default())
    }

    pub fn try_publish(&self) -> Result<(), CompilerError> {
        self.control.try_publish()
    }

    pub fn reserve_vec<T>(
        &self,
        values: &mut Vec<T>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        self.control.reserve_vec(values, logical_capacity, required)
    }

    pub fn copy_text(&self, text: &str) -> Result<String, CompilerError> {
        self.control.copy_text(text)
    }

    pub fn prepare_json(&self, value: &serde_json::Value) -> Result<String, CompilerError> {
        crate::compiler_control::answer::prepare(&self.control, value)
    }

    pub(crate) fn admit_source(&self, path: &str, text: &str) -> Result<(), CompilerError> {
        self.source_key(path, text).map(|_| ())
    }

    fn stop(&self, error: CompilerError) -> CompilerError {
        self.control.stop(error.clone());
        self.control.stop_reason().unwrap_or(error)
    }
}

#[derive(Clone)]
struct Active {
    request: Request,
    role: AnalysisRole,
}

#[derive(Default)]
#[doc(hidden)]
pub struct OperationContext {
    active: RefCell<Option<Active>>,
}

struct Binding<'a> {
    context: &'a OperationContext,
}

impl OperationContext {
    fn enter(&self, request: &Request, role: &AnalysisRole) -> Result<Binding<'_>, CompilerError> {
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
            role: role.clone(),
        });
        Ok(Binding { context: self })
    }

    fn active(&self) -> Active {
        self.active
            .borrow()
            .as_ref()
            .expect("compiler query requires an active operation")
            .clone()
    }
}

impl Drop for Binding<'_> {
    fn drop(&mut self) {
        self.context.active.borrow_mut().take();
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
    work: impl FnOnce() -> T,
) -> Result<T, CompilerError> {
    require_detached(request)?;
    let control = request.control();
    salsa::attach(db, || {
        let binding = db.operation_context().enter(request, role)?;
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
        drop(binding);
        match result {
            Ok(value) => {
                control.poll()?;
                Ok(value)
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

pub(super) fn context(db: &dyn Db) -> (Request, AnalysisRole) {
    let active = db.operation_context().active();
    (active.request, active.role)
}

pub(super) fn outcome<T>(db: &dyn Db, result: Result<T, CompilerError>) -> T {
    match result {
        Ok(value) => {
            db.unwind_if_revision_cancelled();
            value
        }
        Err(error) => {
            let (request, _) = context(db);
            request.control.stop(error);
            db.cancellation_token().cancel();
            db.unwind_if_revision_cancelled();
            unreachable!("stopped compiler query did not unwind")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RootDatabase;
    use crate::compiler_control::{CompilerLimits, CompilerProfile};
    use crate::db::accounting::AnalysisPurpose;
    use salsa::Database;

    fn charge(db: &dyn Db, usage: CompilerUsage) {
        let (request, _) = context(db);
        outcome(db, request.control.charge(usage));
    }

    fn poll(db: &dyn Db) {
        charge(db, CompilerUsage::default());
    }

    fn role() -> AnalysisRole {
        AnalysisRole {
            root: "main.wzi".into(),
            purpose: AnalysisPurpose::Check,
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

    #[test]
    fn a_budget_stop_leaves_the_database_handle_ready_for_a_new_operation() {
        let db = RootDatabase::default();
        let limited = Request::new(
            CompilerLimits {
                work: 1,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        let input = OrdinaryInput::new(&db, 7);
        let first = run(&db, &limited, &role(), || ordinary_query(&db, input));
        assert_eq!(first, Err(limited.control().stop_reason().unwrap()));
        assert!(!db.cancellation_token().is_cancelled());

        let next = Request::new(CompilerProfile::default());
        assert_eq!(
            run(&db, &next, &role(), || ordinary_query(&db, input)),
            Ok(7)
        );
        assert_eq!(next.control().usage().work, 2);
    }

    #[test]
    fn a_retired_handle_cannot_cancel_the_next_operation_on_the_same_database() {
        let db = RootDatabase::default();
        let first = Request::new(CompilerProfile::default());
        let old_handle = first.control().cancel_handle();
        assert_eq!(run(&db, &first, &role(), || poll(&db)), Ok(()));

        let next = Request::new(CompilerProfile::default());
        assert_eq!(
            run(&db, &next, &role(), || {
                assert!(old_handle.cancel());
                poll(&db);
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
    fn a_database_clone_gets_an_independent_operation_binding() {
        let db = RootDatabase::default();
        let first = Request::new(CompilerProfile::default());
        let binding = db.operation_context().enter(&first, &role()).unwrap();
        let cloned = db.clone();
        let next = Request::new(CompilerProfile::default());
        assert_eq!(run(&cloned, &next, &role(), || poll(&cloned)), Ok(()));
        drop(binding);
    }

    #[test]
    fn an_external_attachment_cannot_own_the_operation_token_reset() {
        let db = RootDatabase::default();
        let cloned = db.clone();
        let first = Request::new(CompilerProfile::default());
        let second = Request::new(CompilerProfile::default());
        let called = std::cell::Cell::new(false);
        db.attach(|_| {
            for (database, control) in [(&db, &first), (&cloned, &second)] {
                assert_eq!(
                    run(database, control, &role(), || called.set(true)),
                    Err(CompilerError::Invalidated)
                );
                assert!(!database.cancellation_token().is_cancelled());
            }
        });
        assert!(!called.get());
        let next = Request::new(CompilerProfile::default());
        assert_eq!(run(&db, &next, &role(), || poll(&db)), Ok(()));
    }

    #[test]
    fn a_published_request_cannot_start_another_analysis() {
        let db = RootDatabase::default();
        let request = Request::new(CompilerProfile::default());
        request.control().try_publish().unwrap();
        let called = std::cell::Cell::new(false);
        assert_eq!(
            run(&db, &request, &role(), || called.set(true)),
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
            let db = RootDatabase::default();
            run(&db, &shared, &role(), || {
                entered.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(10)).unwrap();
                poll(&db);
            })
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let db = RootDatabase::default();
        let called = std::cell::Cell::new(false);
        let second = run(&db, &request, &role(), || called.set(true));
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
