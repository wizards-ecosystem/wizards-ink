use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::check::Checked;
use crate::compiler_control::{CompilerError, CompilerProfile};
use crate::lower::Lowered;
use crate::project::{self, ModuleData};
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::accounting::{CompletedPhase, ModuleHandle, ProgramOwner, SourceHandle};
use super::operation::{self, Request};
use super::{AnalysisPurpose, AnalysisRole, Db, ModuleFile, Program, SourceFile, frontend};

pub(crate) struct CheckedProgram {
    pub(crate) modules: Vec<ModuleData>,
    pub(crate) checked: Arc<Checked>,
}

/// A memoized check and the program record whose module cells it read, kept
/// alive while the memo is.
struct CheckMemo {
    program: Arc<CheckedProgram>,
    _owner: ProgramOwner,
}

fn role(root: Arc<str>) -> AnalysisRole {
    AnalysisRole {
        root,
        purpose: AnalysisPurpose::Check,
    }
}

type SourcePhase = fn(&dyn Db, SourceFile) -> Result<Arc<CompletedPhase>, CompilerError>;

/// Runs a source phase in an operation that already knows the admitted input.
fn source_phase(
    db: &dyn Db,
    file: SourceFile,
    source: SourceHandle,
    phase: SourcePhase,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    operation::seed_source(db, file, source)?;
    phase(db, file)
}

fn module_phase(
    db: &dyn Db,
    module: ModuleFile,
    handle: ModuleHandle,
    source: SourceHandle,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    operation::seed_module(db, module, handle, source)?;
    frontend::analyze(db, module)
}

fn with_result_handle<S, T>(
    request: &Request,
    operation: impl FnOnce() -> Result<S, CompilerError>,
    select: impl FnOnce(&S) -> &Arc<T>,
) -> Result<Arc<T>, CompilerError> {
    let output = super::check_output::ResultHandleProducer::prepare(request.control())?;
    let source = operation()?;
    Ok(output.create(select(&source)))
}

impl Request {
    pub(crate) fn lex(&self, db: &dyn Db, file: SourceFile) -> Result<Arc<Lexed>, CompilerError> {
        operation::require_detached(self)?;
        let (canonical, source) = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(canonical), || {
                    source_phase(db, file, source, frontend::lex)
                })
            },
            |phase| frontend::lexed(phase),
        )
    }

    pub(crate) fn lex_in(
        &self,
        db: &dyn Db,
        file: SourceFile,
        role: &AnalysisRole,
    ) -> Result<Arc<Lexed>, CompilerError> {
        operation::require_detached(self)?;
        let (_, source) = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, role, || {
                    source_phase(db, file, source, frontend::lex)
                })
            },
            |phase| frontend::lexed(phase),
        )
    }

    pub(crate) fn parse(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<Parsed>, CompilerError> {
        operation::require_detached(self)?;
        let (canonical, source) = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(canonical), || {
                    source_phase(db, file, source, frontend::parse)
                })
            },
            |phase| frontend::parsed(phase),
        )
    }

    pub(crate) fn lower_source(
        &self,
        db: &dyn Db,
        file: SourceFile,
    ) -> Result<Arc<Lowered>, CompilerError> {
        operation::require_detached(self)?;
        let (canonical, source) = self.admit_source_input(db, file)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(canonical), || {
                    source_phase(db, file, source, frontend::lower)
                })
            },
            |phase| frontend::lowered(phase),
        )
    }

    #[cfg(test)]
    pub(crate) fn analyze(
        &self,
        db: &dyn Db,
        module: ModuleFile,
    ) -> Result<Arc<ModuleData>, CompilerError> {
        operation::require_detached(self)?;
        let (admitted, handle, source) = self.admit_module_input(db, module)?;
        with_result_handle(
            self,
            || {
                operation::run(db, self, &role(admitted.source.file), || {
                    module_phase(db, module, handle, source)
                })
            },
            |phase| frontend::analyzed(phase),
        )
    }

    pub(crate) fn analyze_in(
        &self,
        db: &dyn Db,
        module: ModuleFile,
        role: &AnalysisRole,
    ) -> Result<Arc<ModuleData>, CompilerError> {
        operation::require_detached(self)?;
        let (_, handle, source) = self.admit_module_input(db, module)?;
        with_result_handle(
            self,
            || operation::run(db, self, role, || module_phase(db, module, handle, source)),
            |phase| frontend::analyzed(phase),
        )
    }

    pub(crate) fn check_program_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<Arc<Checked>, CompilerError> {
        with_result_handle(
            self,
            || self.checked_program_in(db, program, role),
            |program| &program.checked,
        )
    }

    pub(crate) fn checked_program_in(
        &self,
        db: &dyn Db,
        program: Program,
        role: &AnalysisRole,
    ) -> Result<Arc<CheckedProgram>, CompilerError> {
        operation::require_detached(self)?;
        let mut has_prelude = false;
        for module in program.files(db) {
            has_prelude |= super::input::module_view(self, db, *module)?.is_prelude;
        }
        let implicit_prelude = if has_prelude {
            None
        } else {
            Some(project::prelude_input(self, db)?)
        };
        let (handle, inputs) = self.admit_program_inputs(db, program, implicit_prelude)?;
        operation::run(db, self, role, || {
            for &(module, handle, source) in &inputs {
                operation::seed_module(db, module, handle, source)?;
            }
            operation::seed_program(db, program, handle)?;
            for module in program.files(db) {
                analyze_attached(db, *module)?;
            }
            if let Some(prelude) = implicit_prelude {
                analyze_attached(db, prelude)?;
            }
            check_memo(db, program, implicit_prelude)
        })
    }
}

fn single<T>(work: impl FnOnce(&Request) -> Result<T, CompilerError>) -> Result<T, CompilerError> {
    let request = Request::new(CompilerProfile::default());
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

pub(crate) fn single_source<T>(
    source: &str,
    work: impl FnOnce(&Request, &super::SalsaDatabase, SourceFile) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    single(|request| single_source_with_request(request, source, work))
}

pub(crate) fn single_source_with_request<T>(
    request: &Request,
    source: &str,
    work: impl FnOnce(&Request, &super::SalsaDatabase, SourceFile) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    operation::require_detached(request)?;
    request.admit_source("<source>", source)?;
    let db = super::SalsaDatabase::default();
    let file = SourceFile::new(
        request,
        &db,
        request.copy_text("<source>")?,
        request.copy_text(source)?,
    )?;
    work(request, &db, file)
}

fn analyze_attached(db: &dyn Db, module: ModuleFile) -> Result<Arc<ModuleData>, CompilerError> {
    let phase = frontend::analyze(db, module)?;
    Ok(Arc::clone(frontend::analyzed(&phase)))
}

fn check_memo(
    db: &dyn Db,
    program: Program,
    implicit_prelude: Option<ModuleFile>,
) -> Result<Arc<CheckedProgram>, CompilerError> {
    let cached = check_cache(db, program, implicit_prelude);
    let active = operation::context(db);
    let result = super::check_output::ResultHandleProducer::prepare(active.request.control())?;
    Ok(result.create(&cached.program))
}

#[salsa::tracked(no_eq)]
fn check_cache(
    db: &dyn Db,
    program: Program,
    implicit_prelude: Option<ModuleFile>,
) -> Arc<CheckMemo> {
    db.query_counters().check.fetch_add(1, Ordering::Relaxed);
    let files = program.files(db);
    let entry = program.entry(db);
    let active = operation::context(db);
    let request = active.request;
    let handle = operation::outcome(db, operation::seeded_program(db, program));
    let owner = operation::outcome(
        db,
        active.bound.store().own_program(request.control(), handle),
    );
    let output = operation::outcome(
        db,
        super::check_output::CheckedProgramProducer::prepare(request.control()),
    );
    let mut sources = operation::outcome(
        db,
        super::check_output::ModuleSources::prepare(
            request.control(),
            files.len(),
            implicit_prelude.is_some(),
        ),
    );
    for module in files {
        operation::outcome(
            db,
            sources.push(request.control(), || {
                operation::outcome(db, analyze_attached(db, *module))
            }),
        );
    }
    if let Some(prelude) = implicit_prelude {
        operation::outcome(
            db,
            sources.push(request.control(), || {
                operation::outcome(db, analyze_attached(db, prelude))
            }),
        );
    }
    let modules = operation::outcome(db, super::check_output::copy_modules(&request, &sources));
    let checked_result =
        project::check_modules_inner(request.control(), &modules, entry, sources.fallback());
    let checked = match sources.finish_checked(request.control(), checked_result) {
        Ok(checked) => checked,
        Err(error) => operation::outcome(db, Err(error)),
    };
    db.unwind_if_revision_cancelled();
    let ready = match checked.prepare_publish(request.control(), request.control().poll()) {
        Ok(ready) => ready,
        Err(error) => operation::outcome(db, Err(error)),
    };
    Arc::new(CheckMemo {
        program: output.publish(modules, ready),
        _owner: owner,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::panic::AssertUnwindSafe;

    use super::*;
    use crate::compiler_control::materialize::Budget;
    use crate::compiler_control::{CompilerLimits, CompilerUsage, LOGICAL_SLOT_BYTES};

    struct ResultOwner<T> {
        value: Arc<T>,
    }

    #[derive(Clone, Copy)]
    enum InjectedFinalPoll {
        Error,
        Cancellation,
        Panic,
    }

    impl Budget for InjectedFinalPoll {
        fn charge(&self, _usage: CompilerUsage) -> Result<(), CompilerError> {
            Ok(())
        }

        fn poll(&self) -> Result<(), CompilerError> {
            match self {
                Self::Error => Err(CompilerError::Invalidated),
                Self::Cancellation => Err(CompilerError::Cancelled),
                Self::Panic => panic!("final operation poll panic"),
            }
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            error
        }

        fn overflow_error(&self) -> CompilerError {
            CompilerError::Invalidated
        }
    }

    fn request(work: u64, storage: u64) -> Request {
        Request::new(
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
    fn result_handoff_has_an_exact_boundary_and_admits_before_the_operation() {
        let exact = request(1, LOGICAL_SLOT_BYTES);
        let value = Arc::new(());
        let owner = ResultOwner {
            value: Arc::clone(&value),
        };
        let called = Cell::new(false);
        let result = with_result_handle(
            &exact,
            || {
                called.set(true);
                Ok(owner)
            },
            |owner| {
                assert!(called.get());
                &owner.value
            },
        )
        .unwrap();
        assert!(called.get());
        assert!(Arc::ptr_eq(&result, &value));
        assert_eq!(Arc::strong_count(&value), 2);
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 1,
                storage: LOGICAL_SLOT_BYTES,
                ..CompilerUsage::default()
            }
        );
        drop(result);
        exact.try_publish().unwrap();

        for one_under in [
            request(0, LOGICAL_SLOT_BYTES),
            request(1, LOGICAL_SLOT_BYTES - 1),
        ] {
            let called = Cell::new(false);
            let result = with_result_handle::<ResultOwner<()>, ()>(
                &one_under,
                || {
                    called.set(true);
                    Ok(ResultOwner {
                        value: Arc::new(()),
                    })
                },
                |owner| &owner.value,
            );
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(!called.get());
        }
    }

    #[test]
    fn final_operation_poll_error_does_not_select_or_clone_the_payload() {
        assert_final_poll_stop(InjectedFinalPoll::Error, Err(CompilerError::Invalidated));
    }

    #[test]
    fn final_operation_poll_cancellation_does_not_select_or_clone_the_payload() {
        assert_final_poll_stop(
            InjectedFinalPoll::Cancellation,
            Err(CompilerError::Cancelled),
        );
    }

    fn assert_final_poll_stop(poll: InjectedFinalPoll, expected: Result<Arc<()>, CompilerError>) {
        let request = Request::new(CompilerLimits::V1.validate().unwrap());
        let value = Arc::new(());
        let selected = Cell::new(false);
        let result = with_result_handle(
            &request,
            || {
                operation::finish_success(
                    &poll,
                    ResultOwner {
                        value: Arc::clone(&value),
                    },
                )
            },
            |owner| {
                selected.set(true);
                &owner.value
            },
        );
        assert_eq!(result, expected);
        assert!(!selected.get());
        assert_eq!(Arc::strong_count(&value), 1);
    }

    #[test]
    fn final_operation_poll_panic_does_not_select_or_clone_the_payload() {
        let request = Request::new(CompilerLimits::V1.validate().unwrap());
        let value = Arc::new(());
        let selected = Cell::new(false);
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            with_result_handle(
                &request,
                || {
                    operation::finish_success(
                        &InjectedFinalPoll::Panic,
                        ResultOwner {
                            value: Arc::clone(&value),
                        },
                    )
                },
                |owner| {
                    selected.set(true);
                    &owner.value
                },
            )
        }));
        assert!(result.is_err());
        assert!(!selected.get());
        assert_eq!(Arc::strong_count(&value), 1);
    }

    #[test]
    fn a_warm_program_check_costs_the_same_beyond_admission_for_any_source_length() {
        use crate::db::frontend::tests::{KNOWN_PHASE_WORK, warm_role_work};

        let long = "w".repeat(4_096);
        for text in ["", long.as_str()] {
            let db = crate::db::SalsaDatabase::default();
            let setup = Request::new(CompilerProfile::default());
            let file = SourceFile::new(&setup, &db, "main.wzi".into(), text.into()).unwrap();
            let module = ModuleFile::new(&setup, &db, file, "main".into()).unwrap();
            let program = Program::new(&setup, &db, vec![module], 0).unwrap();
            setup.try_publish().unwrap();
            let role = role(Arc::from(project::file_key("main.wzi")));
            let warm = Request::new(CompilerProfile::default());
            warm.check_program_in(&db, program, &role).unwrap();
            let before = warm.usage();
            warm.check_program_in(&db, program, &role).unwrap();
            let called = warm.usage().checked_sub(before).unwrap();
            let before = warm.usage();
            let prelude = project::prelude_input(&warm, &db).unwrap();
            warm.admit_program_inputs(&db, program, Some(prelude))
                .unwrap();
            let admission = warm.usage().checked_sub(before).unwrap();
            // Beyond admission: the result handle's slot and retirement, the
            // binding visit, the role over "p\0main.wzi", the seeds of the module
            // and the implicit prelude (a lookup each in the module and source
            // maps, and each map's first four slots), the program's seed, the
            // two known analyses, and the check result's handle.
            assert_eq!(
                called.checked_sub(admission).unwrap(),
                CompilerUsage {
                    work: 1
                        + 1
                        + warm_role_work("p\0main.wzi".len() as u64)
                        + 4 * 9
                        + 1
                        + 2 * KNOWN_PHASE_WORK
                        + 1,
                    storage: LOGICAL_SLOT_BYTES + 2 * 4 * LOGICAL_SLOT_BYTES + LOGICAL_SLOT_BYTES,
                    ..CompilerUsage::default()
                },
                "{} bytes",
                text.len()
            );
        }
    }
}
