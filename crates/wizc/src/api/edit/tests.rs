use super::*;

use crate::compiler_control::CompilerUsage;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::materialize::doubles::InjectedStop;

const MAIN: &str = "import values\nfn main() { let _: Int = values.answer() }\n";
const VALUES: &str = "pub fn answer() -> Int { 41 }\n";
const CHANGED: &str = "pub fn answer() -> Str { \"changed\" }\n";

struct OwnerObservationBudget {
    control: crate::compiler_control::CompilerControl,
    polls: std::cell::Cell<usize>,
    admissions: std::cell::Cell<usize>,
    target: Option<(bool, usize, InjectedStop)>,
    stopped: std::cell::Cell<Option<CompilerUsage>>,
}

impl OwnerObservationBudget {
    fn new(target: Option<(bool, usize, InjectedStop)>) -> Self {
        Self {
            control: crate::compiler_control::CompilerControl::new(CompilerProfile::default()),
            polls: std::cell::Cell::new(0),
            admissions: std::cell::Cell::new(0),
            target,
            stopped: std::cell::Cell::new(None),
        }
    }
    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((wanted_admission, wanted_index, kind)) = self.target else {
            return Ok(());
        };
        if admission != wanted_admission || index != wanted_index {
            return Ok(());
        }
        self.stopped.set(Some(self.control.usage()));
        match kind {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("owner observation stop"),
        }
    }
}

impl Budget for OwnerObservationBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        let index = self.polls.get() + 1;
        self.polls.set(index);
        self.stop(false, index)?;
        self.control.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        let index = self.admissions.get() + 1;
        self.admissions.set(index);
        self.stop(true, index)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn analyze_source(name: &str, path: &str, source: String) -> ModuleData {
    crate::project::analyze_source(name, path, source).unwrap()
}

fn session() -> Session {
    Session::from_modules(
        vec![
            analyze_source("main", "main.wzi", MAIN.to_string()),
            analyze_source("values", "values.wzi", VALUES.to_string()),
        ],
        0,
    )
    .unwrap()
}

fn answers(session: &Session) -> serde_json::Value {
    serde_json::json!({
        "files": session.files().unwrap(),
        "diagnostics": session.diagnostics().unwrap(),
        "effects": session.effects().unwrap(),
        "holes": session.holes().unwrap(),
    })
}

fn assert_view_binding(view: ProgramView<'_>) {
    let binding = view.checked().execution_modules().expect("bound check");
    assert_eq!(binding.len(), view.modules().len());
    for (checked, module) in binding.iter().zip(view.modules()) {
        assert_eq!(checked.name, module.name);
        assert_eq!(checked.path, module.path);
        assert_eq!(checked.source, module.source);
        assert_eq!(checked.ast.0, std::ptr::from_ref(module.ast()) as usize);
        assert!(Arc::ptr_eq(
            &checked.assembly.upgrade().expect("live module assembly"),
            module.execution_identity()
        ));
        assert_eq!(checked.prelude, module.is_prelude());
        assert_eq!(
            checked.malformed,
            module
                .syntax_diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.severity == crate::diagnostics::Severity::Error)
        );
    }
}

fn assert_fresh(session: &Session) {
    let fresh = Session::from_modules(session.modules.clone(), session.entry).unwrap();
    assert_eq!(answers(session), answers(&fresh));
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    let binding = session.checked.execution_modules().expect("bound check");
    assert_eq!(binding.len(), session.modules.len());
    for (checked, module) in binding.iter().zip(&session.modules) {
        assert_eq!(checked.source, module.source);
        assert_eq!(checked.ast.0, std::ptr::from_ref(module.ast()) as usize);
        assert!(Arc::ptr_eq(
            &checked.assembly.upgrade().expect("live module assembly"),
            module.execution_identity()
        ));
    }
    assert_view_binding(session.view());
}

fn edited(answer: u32) -> String {
    format!("pub fn answer() -> Int {{ {answer} }}\n")
}

/// The roots and program versions the session's database holds.
fn versions(session: &Session) -> (usize, usize) {
    let counts = session.retained().arenas;
    assert_eq!(counts.roles, 0);
    (counts.roots, counts.programs)
}

#[test]
fn dropping_a_prepared_edit_preserves_the_published_assembly() {
    let mut session = session();
    let before = answers(&session);
    let modules = session.modules.clone();
    let checked = Arc::clone(&session.checked);
    let revisions = session.revisions.clone();
    let counts = session.query_counts();
    let files = session.module_files.clone();

    drop(
        session
            .prepare_edit("values.wzi", CHANGED)
            .unwrap()
            .expect("known module"),
    );

    assert_eq!(answers(&session), before);
    assert!(Arc::ptr_eq(&session.checked, &checked));
    assert_eq!(session.revisions, revisions);
    assert_eq!(session.module_files, files);
    for (old, new) in modules.iter().zip(&session.modules) {
        assert!(Arc::ptr_eq(&old.lexed, &new.lexed));
        assert!(Arc::ptr_eq(&old.parsed, &new.parsed));
        assert!(Arc::ptr_eq(&old.lowered, &new.lowered));
        assert!(Arc::ptr_eq(
            old.execution_identity(),
            new.execution_identity()
        ));
    }
    assert!(session.query_counts().check > counts.check);
    let prepared_counts = session.query_counts();
    session
        .prepare_edit("values.wzi", CHANGED)
        .unwrap()
        .expect("retry")
        .commit();
    assert_eq!(
        session.query_counts(),
        prepared_counts,
        "the checked candidate can be reused"
    );
    assert_eq!(session.revision("values.wzi").unwrap(), Some(1));
    assert!(
        !session.diagnostics().unwrap().is_empty(),
        "the changed return type is checked"
    );
    assert!(Arc::ptr_eq(
        &modules[0].lowered,
        &session.modules[0].lowered
    ));
    assert_fresh(&session);
}

#[test]
fn unchanged_and_unknown_preparations_do_not_create_inputs_or_query() {
    let mut session = session();
    let counts = session.query_counts();
    let retained = session.retained();
    let checked = Arc::clone(&session.checked);
    drop(
        session
            .prepare_edit("main.wzi", MAIN)
            .unwrap()
            .expect("no-op"),
    );
    session
        .prepare_edit("values.wzi", VALUES)
        .unwrap()
        .expect("no-op")
        .commit();
    assert!(session.prepare_edit("absent.wzi", "").unwrap().is_none());
    assert!(!session.versions.has_spare());
    assert_eq!(session.retained(), retained);
    assert!(session.revisions.iter().all(|revision| *revision == 0));
    assert_eq!(session.query_counts(), counts);
    assert!(Arc::ptr_eq(&session.checked, &checked));
}

#[test]
fn source_and_work_limits_refuse_edits_before_creating_spare_inputs() {
    use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits, LimitField};

    let mut session = session();
    let checked = Arc::clone(&session.checked);
    let counts = session.query_counts();
    let retained = session.retained();
    let revisions = session.revisions.clone();
    for source in [MAIN.to_string(), format!("{MAIN}\n")] {
        for (limits, field) in [
            (
                CompilerLimits {
                    source_bytes: 0,
                    ..CompilerLimits::V1
                },
                LimitField::SourceBytes,
            ),
            (
                CompilerLimits {
                    work: 0,
                    ..CompilerLimits::V1
                },
                LimitField::Work,
            ),
        ] {
            let request = CompilerRequest::new(limits.validate().unwrap());
            let expected = CompilerError::BudgetExceeded {
                accounting_version: ACCOUNTING_VERSION,
                limits,
                field,
            };
            assert_eq!(
                session
                    .prepare_edit_with_request(&request, "main.wzi", &source)
                    .expect_err("edit preparation is bounded"),
                expected
            );
            assert_eq!(request.try_publish(), Err(expected));
            assert_eq!(session.source("main.wzi").unwrap(), Some(MAIN));
            assert_eq!(session.query_counts(), counts);
            assert_eq!(session.revisions, revisions);
            assert!(Arc::ptr_eq(&session.checked, &checked));
            assert!(!session.versions.has_spare());
            assert_eq!(session.retained(), retained);
        }
    }

    let request = CompilerRequest::new(
        CompilerLimits {
            source_bytes: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(
        session
            .prepare_edit_with_request(&request, "absent.wzi", MAIN)
            .unwrap()
            .is_none()
    );
    assert_eq!(request.control().usage().operation_source_bytes, 0);
    assert!(request.control().usage().work > 0);
    request.try_publish().unwrap();

    let request = CompilerRequest::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = session
        .prepare_edit_with_request(&request, "absent.wzi", MAIN)
        .expect_err("even a missing-file lookup is bounded");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn no_op_aliases_share_source_admission_and_pay_for_each_exact_comparison() {
    use crate::compiler_control::CompilerLimits;

    fn prepare_twice(
        session: &mut Session,
        request: &CompilerRequest,
    ) -> Result<(), CompilerError> {
        drop(
            session
                .prepare_edit_with_request(request, "main.wzi", MAIN)?
                .expect("known source"),
        );
        drop(
            session
                .prepare_edit_with_request(request, "main", MAIN)?
                .expect("known module alias"),
        );
        Ok(())
    }

    let bytes = MAIN.len() as u64;
    let measured = CompilerRequest::new(
        CompilerLimits {
            source_bytes: bytes,
            operation_source_bytes: bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut measured_session = session();
    drop(
        measured_session
            .prepare_edit_with_request(&measured, "main.wzi", MAIN)
            .unwrap()
            .expect("known source"),
    );
    let first = measured.usage();
    drop(
        measured_session
            .prepare_edit_with_request(&measured, "main", MAIN)
            .unwrap()
            .expect("known module alias"),
    );
    let total = measured.usage();
    assert_eq!(first.operation_source_bytes, bytes);
    assert_eq!(total.operation_source_bytes, bytes);
    assert!(total.work > first.work);
    assert!(total.storage > first.storage);
    measured.try_publish().unwrap();

    for work in [total.work - 1, total.work] {
        let mut session = session();
        let checked = Arc::clone(&session.checked);
        let counts = session.query_counts();
        let retained = session.retained();
        let files = session.module_files.clone();
        let request = CompilerRequest::new(
            CompilerLimits {
                source_bytes: bytes,
                operation_source_bytes: bytes,
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let prepared = prepare_twice(&mut session, &request);
        if work == total.work {
            prepared.unwrap();
            assert_eq!(request.usage(), total);
            request.try_publish().unwrap();
        } else {
            let error = prepared.expect_err("the final alias comparison exceeds the budget");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.poll(), Err(error.clone()));
            assert_eq!(request.try_publish(), Err(error));
        }
        assert_eq!(session.query_counts(), counts);
        assert_eq!(session.module_files, files);
        assert!(!session.versions.has_spare());
        assert_eq!(session.retained(), retained);
        assert!(session.revisions.iter().all(|revision| *revision == 0));
        assert!(Arc::ptr_eq(&session.checked, &checked));
    }
}

#[test]
fn byte_comparison_charges_only_the_inspected_pairs() {
    use crate::compiler_control::{CompilerLimits, CompilerUsage};

    for (left, right, equal, exact) in [
        ("", "", true, 1),
        ("x", "", false, 1),
        ("a", "b", false, 3),
        ("ab", "ac", false, 5),
        ("é", "é", true, 5),
    ] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: exact,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(text_eq(request.control(), left, right), Ok(equal));
        assert_eq!(
            request.control().usage(),
            CompilerUsage {
                work: exact,
                ..CompilerUsage::default()
            }
        );
        let request = CompilerRequest::new(
            CompilerLimits {
                work: exact - 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            text_eq(request.control(), left, right),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn later_candidates_use_only_current_modules_and_hold_two_versions() {
    let mut session = session();
    let mut expected = [MAIN.to_string(), VALUES.to_string()];
    let mut revisions = [0, 0];
    for step in 0..32 {
        let index = step % 2;
        let file = ["main.wzi", "values.wzi"][index];
        let next = if index == 0 {
            format!("{MAIN}\n// revision {step}\n")
        } else {
            format!("pub fn answer() -> Int {{ {step} }}\n")
        };
        let mut files = session.module_files.clone();
        let prepared = session
            .prepare_edit(file, &next)
            .unwrap()
            .expect("known module");
        let Change::Edited(edited) = &prepared.change else {
            panic!("a changed module")
        };
        assert_eq!(edited.index, index);
        assert!(!files.contains(&edited.module_file));
        if step % 3 == 0 {
            drop(prepared);
        } else {
            files[index] = edited.module_file;
            prepared.commit();
            expected[index] = next;
            revisions[index] += 1;
        }
        assert_eq!(session.module_files, files);
        for index in 0..2 {
            assert_eq!(session.modules[index].source, expected[index]);
            assert_eq!(session.revisions[index], revisions[index]);
        }
        let arenas = session.retained().arenas;
        assert_eq!(
            (
                arenas.roots,
                arenas.programs,
                arenas.modules,
                arenas.sources
            ),
            (2, 2, 4, 4),
            "step {step}"
        );
        assert_fresh(&session);
    }
    assert!(session.edit("main.wzi", MAIN).unwrap());
    assert_eq!(
        session.revision("main.wzi").unwrap(),
        Some(revisions[0] + 1)
    );
    assert_fresh(&session);
}

#[test]
fn a_service_can_measure_and_discard_its_staged_version() {
    let mut session = session();
    let baseline_request = CompilerRequest::new(CompilerProfile::default());
    let baseline = session
        .retained_input_usage_with_request(&baseline_request)
        .unwrap();
    baseline_request.try_publish().unwrap();
    drop(baseline_request);

    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = session
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .unwrap()
        .expect("known module");
    let staged = prepared
        .retained_input_usage_with_request(&request)
        .unwrap();
    assert_eq!(staged.module_occurrences, baseline.module_occurrences * 2);
    assert!(staged.text_bytes > baseline.text_bytes);
    request.try_publish().unwrap();
    drop(request);
    prepared.discard();

    assert_eq!(versions(&session), (1, 1));
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        session.retained_input_usage_with_request(&request).unwrap(),
        baseline
    );
    request.try_publish().unwrap();
    drop(request);
}

#[test]
fn a_prepared_graph_refresh_publishes_revision_mapping_only_on_commit() {
    let mut session = session();
    assert!(session.edit("values.wzi", CHANGED).unwrap());
    let before = answers(&session);
    let revisions = session.revisions.clone();
    let checked = Arc::clone(&session.checked);
    let next = || {
        Session::from_modules(
            vec![
                analyze_source("values", "values.wzi", CHANGED.to_string()),
                analyze_source("main", "main.wzi", format!("{MAIN}\n")),
                analyze_source(
                    "extra",
                    "extra.wzi",
                    "pub fn extra() -> Int { 1 }\n".to_string(),
                ),
            ],
            1,
        )
        .unwrap()
    };
    drop(session.prepare_refresh(next()).unwrap());
    assert_eq!(answers(&session), before);
    assert_eq!(session.revisions, revisions);
    assert!(Arc::ptr_eq(&checked, &session.checked));
    session.prepare_refresh(next()).unwrap().commit();
    assert_eq!(session.revision("values.wzi").unwrap(), Some(1));
    assert_eq!(session.revision("main.wzi").unwrap(), Some(1));
    assert_eq!(session.revision("extra.wzi").unwrap(), Some(0));
    assert_eq!(session.entry, 1);
    assert_fresh(&session);
}

#[test]
fn stopped_requests_refuse_even_unchanged_preparations() {
    let mut session = session();
    let before = answers(&session);
    let counts = session.query_counts();
    let retained = session.retained();
    for published in [false, true] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let expected = if published {
            request.try_publish().unwrap();
            CompilerError::Invalidated
        } else {
            request.cancel_handle().cancel();
            CompilerError::Cancelled
        };
        let result = session.prepare_edit_with_request(&request, "main.wzi", MAIN);
        assert_eq!(result.expect_err("stopped request"), expected);
    }
    assert_eq!(answers(&session), before);
    assert_eq!(session.query_counts(), counts);
    assert!(!session.versions.has_spare());
    assert_eq!(session.retained(), retained);
}

#[test]
fn a_shared_request_stops_before_batch_publication_and_a_fresh_request_can_commit() {
    let mut first = session();
    let mut second = session();
    let first_before = answers(&first);
    let second_before = answers(&second);
    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = first
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .unwrap()
        .expect("known module");
    request.cancel_handle().cancel();
    let result = second.prepare_edit_with_request(&request, "values.wzi", CHANGED);
    assert_eq!(
        result.expect_err("cancelled preparation"),
        CompilerError::Cancelled
    );
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    drop(prepared);
    assert_eq!(answers(&first), first_before);
    assert_eq!(answers(&second), second_before);

    let request = CompilerRequest::new(CompilerProfile::default());
    let first_edit = first
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .unwrap()
        .expect("known module");
    let second_edit = second
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .unwrap()
        .expect("known module");
    let first_counts = first_edit.session.query_counts();
    let second_counts = second_edit.session.query_counts();
    request.try_publish().unwrap();
    first_edit.commit();
    second_edit.commit();
    assert_eq!(first.query_counts(), first_counts);
    assert_eq!(second.query_counts(), second_counts);
    assert_eq!(first.revision("values.wzi").unwrap(), Some(1));
    assert_eq!(second.revision("values.wzi").unwrap(), Some(1));
    assert_fresh(&first);
    assert_fresh(&second);
}

#[test]
fn reversed_shared_edits_keep_both_warm_check_payloads_coherent() {
    let mut first = session();
    let mut second = session();
    assert!(!Arc::ptr_eq(
        first.modules[0].execution_identity(),
        second.modules[0].execution_identity()
    ));
    for session in [&mut first, &mut second] {
        let prepared = session
            .prepare_edit("values.wzi", CHANGED)
            .unwrap()
            .expect("known module");
        assert_view_binding(prepared.view());
        drop(prepared);
    }
    let first_counts = first.query_counts();
    let second_counts = second.query_counts();
    let request = CompilerRequest::new(CompilerProfile::default());
    let second_edit = second
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .unwrap()
        .expect("second warm candidate");
    let first_edit = first
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .unwrap()
        .expect("first warm candidate");
    assert_eq!(first_edit.session.query_counts(), first_counts);
    assert_eq!(second_edit.session.query_counts(), second_counts);
    for prepared in [&first_edit, &second_edit] {
        assert_view_binding(prepared.view());
        assert_eq!(prepared.view().source("values.wzi").unwrap(), Some(CHANGED));
        assert_eq!(prepared.session.source("values.wzi").unwrap(), Some(VALUES));
        assert_eq!(prepared.session.revision("values.wzi").unwrap(), Some(0));
    }
    request.try_publish().unwrap();
    second_edit.commit();
    first_edit.commit();
    assert_eq!(first.query_counts(), first_counts);
    assert_eq!(second.query_counts(), second_counts);
    for session in [&first, &second] {
        assert_view_binding(session.view());
        assert_eq!(session.source("values.wzi").unwrap(), Some(CHANGED));
        assert_eq!(session.revision("main.wzi").unwrap(), Some(0));
        assert_eq!(session.revision("values.wzi").unwrap(), Some(1));
        assert_fresh(session);
    }
}

#[test]
fn refresh_admits_foreign_cached_work_before_publishing_its_original_assembly() {
    use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits};

    fn replacement() -> Session {
        let mut next = session();
        next.edit("values.wzi", &format!("{VALUES}\n")).unwrap();
        next
    }

    let mut current = session();
    let before = answers(&current);
    let checked = Arc::clone(&current.checked);
    let revisions = current.revisions.clone();
    let counts = current.query_counts();
    for cancelled in [true, false] {
        let limits = if cancelled {
            CompilerLimits::V1
        } else {
            CompilerLimits {
                work: 0,
                ..CompilerLimits::V1
            }
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let expected = if cancelled {
            request.cancel_handle().cancel();
            CompilerError::Cancelled
        } else {
            CompilerError::BudgetExceeded {
                accounting_version: ACCOUNTING_VERSION,
                limits,
                field: crate::compiler_control::LimitField::Work,
            }
        };
        let result = current.prepare_refresh_with_request(&request, replacement());
        assert_eq!(result.expect_err("refresh must be admitted"), expected);
        assert_eq!(request.try_publish(), Err(expected));
        assert_eq!(answers(&current), before);
        assert!(Arc::ptr_eq(&current.checked, &checked));
        assert_eq!(current.revisions, revisions);
        assert_eq!(current.query_counts(), counts);
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let foreign = replacement();
    let (foreign_pair, _) = foreign
        .db
        .with_database(|db| {
            let program = Program::new(&request, db, &foreign.module_files, foreign.entry)?;
            request.checked_program_for_role(db, program, &foreign.role)
        })
        .unwrap();
    assert!(Arc::ptr_eq(&foreign_pair.checked, &foreign.checked));
    let next = replacement();
    let next_checked = Arc::clone(&next.checked);
    let next_modules = next.modules.clone();
    assert!(!Arc::ptr_eq(&foreign_pair.checked, &next_checked));
    let prepared = current
        .prepare_refresh_with_request(&request, next)
        .unwrap();
    assert_view_binding(prepared.view());
    let Change::Refreshed(next) = &prepared.change else {
        panic!("a graph refresh");
    };
    let prepared_counts = next.query_counts();
    assert!(request.control().usage().work > 0);
    assert!(Arc::ptr_eq(&next.checked, &next_checked));
    request.try_publish().unwrap();
    prepared.commit();
    assert!(Arc::ptr_eq(&current.checked, &next_checked));
    assert_eq!(current.query_counts(), prepared_counts);
    assert_eq!(current.revision("values.wzi").unwrap(), Some(1));
    for (before, after) in next_modules.iter().zip(&current.modules) {
        assert!(Arc::ptr_eq(
            before.execution_identity(),
            after.execution_identity()
        ));
        assert!(Arc::ptr_eq(&before.lowered, &after.lowered));
    }
    assert_fresh(&current);
}

#[test]
fn whole_session_retirement_has_an_exact_sticky_request_boundary() {
    use crate::compiler_control::CompilerLimits;

    // Shell 1, modules 1 + 3 x 9, tables and entry 1 + 1, inputs and revisions 1 + 3 each, project flag 1, role 3: 43; versions add 3, or 4 with a spare.
    for (warm, retirement) in [(false, 43 + 3), (true, 43 + 4)] {
        let indexed = session();
        let index_work = 3
            + 1
            + indexed
                .modules
                .iter()
                .map(|module| {
                    let ast = module.ast();
                    let expressions = ast
                        .exprs
                        .iter()
                        .filter(|expr| expr.span.start < expr.span.end)
                        .count() as u64;
                    let patterns = ast
                        .pats
                        .iter()
                        .filter(|pat| pat.span.start < pat.span.end)
                        .count() as u64;
                    let lines = module.source.chars().filter(|ch| *ch == '\n').count() as u64;
                    let wide = module.source.chars().filter(|ch| !ch.is_ascii()).count() as u64;
                    16 + u64::from(lines != 0)
                        + lines
                        + u64::from(wide != 0)
                        + wide
                        + u64::from(!ast.exprs.is_empty())
                        + 5 * expressions
                        + u64::from(!ast.pats.is_empty())
                        + 5 * patterns
                })
                .sum::<u64>();
        for work in [2 * retirement + index_work - 1, 2 * retirement + index_work] {
            let mut session = session();
            if warm {
                drop(
                    session
                        .prepare_edit("values.wzi", CHANGED)
                        .unwrap()
                        .expect("known module"),
                );
            }
            let request = CompilerRequest::new(
                CompilerLimits {
                    work,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let measured = session
                .retirement_work_with_request(&request)
                .expect("the structural walk fits");
            assert_eq!(measured, retirement);
            let result = request.work(measured);
            if work == 2 * retirement + index_work {
                result.unwrap();
                assert_eq!(request.usage().work, work);
                request.try_publish().unwrap();
            } else {
                let error = result.expect_err("one unit cannot retire the whole session");
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(request.usage().work, retirement + index_work);
                assert_eq!(request.poll(), Err(error.clone()));
                assert_eq!(request.try_publish(), Err(error));
            }
        }
    }
}

#[test]
fn edit_publication_retirement_refuses_one_under_without_publishing() {
    use crate::compiler_control::CompilerLimits;

    fn warmed() -> Session {
        let mut session = session();
        drop(
            session
                .prepare_edit("values.wzi", CHANGED)
                .unwrap()
                .expect("known module"),
        );
        session
    }

    let mut measured_session = warmed();
    let measured = CompilerRequest::new(CompilerProfile::default());
    drop(
        measured_session
            .prepare_edit_with_request(&measured, "values.wzi", CHANGED)
            .unwrap()
            .expect("warm candidate"),
    );
    let exact = measured.usage().work;
    measured.try_publish().unwrap();

    for work in [exact - 1, exact] {
        let mut session = warmed();
        let before = answers(&session);
        let checked = Arc::clone(&session.checked);
        let revisions = session.revisions.clone();
        let counts = session.query_counts();
        let files = session.module_files.clone();
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = session.prepare_edit_with_request(&request, "values.wzi", CHANGED);
        if work == exact {
            let prepared = result.unwrap().expect("exact retirement reserve");
            assert_eq!(request.usage().work, exact);
            request.try_publish().unwrap();
            prepared.commit();
            assert_eq!(session.source("values.wzi").unwrap(), Some(CHANGED));
            assert_eq!(session.revision("values.wzi").unwrap(), Some(1));
            assert_fresh(&session);
        } else {
            let error = result.expect_err("the final publication reserve is indivisible");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.usage().work, work);
            assert_eq!(request.poll(), Err(error.clone()));
            assert_eq!(request.try_publish(), Err(error));
            assert_eq!(answers(&session), before);
            assert!(Arc::ptr_eq(&session.checked, &checked));
            assert_eq!(session.revisions, revisions);
            assert_eq!(session.query_counts(), counts);
            assert_eq!(session.module_files, files);
        }
    }
}

#[test]
fn refresh_retirement_refuses_one_under_without_replacing_the_session() {
    use crate::compiler_control::CompilerLimits;

    fn replacement() -> Session {
        Session::from_modules(
            vec![
                analyze_source("values", "values.wzi", CHANGED.to_string()),
                analyze_source("main", "main.wzi", MAIN.to_string()),
                analyze_source(
                    "extra",
                    "extra.wzi",
                    "pub fn extra() -> Int { 1 }\n".to_string(),
                ),
            ],
            1,
        )
        .unwrap()
    }

    let mut measured_session = session();
    let measured = CompilerRequest::new(CompilerProfile::default());
    drop(
        measured_session
            .prepare_refresh_with_request(&measured, replacement())
            .unwrap(),
    );
    let exact = measured.usage().work;
    measured.try_publish().unwrap();

    for work in [exact - 1, exact] {
        let mut session = session();
        let before = answers(&session);
        let checked = Arc::clone(&session.checked);
        let revisions = session.revisions.clone();
        let counts = session.query_counts();
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = session.prepare_refresh_with_request(&request, replacement());
        if work == exact {
            let prepared = result.unwrap();
            assert_eq!(request.usage().work, exact);
            request.try_publish().unwrap();
            prepared.commit();
            assert_eq!(session.revision("values.wzi").unwrap(), Some(1));
            assert_eq!(session.revision("main.wzi").unwrap(), Some(0));
            assert_eq!(session.revision("extra.wzi").unwrap(), Some(0));
            assert_fresh(&session);
        } else {
            let error = result.expect_err("the final refresh reserve is indivisible");
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert!(request.usage().work < work);
            assert_eq!(request.poll(), Err(error.clone()));
            assert_eq!(request.try_publish(), Err(error));
            assert_eq!(answers(&session), before);
            assert!(Arc::ptr_eq(&session.checked, &checked));
            assert_eq!(session.revisions, revisions);
            assert_eq!(session.query_counts(), counts);
        }
    }
}

#[test]
fn revision_overflow_is_sticky_and_never_publishes_the_candidate() {
    let mut edited_session = session();
    edited_session.revisions[1] = u64::MAX;
    let before = answers(&edited_session);
    let checked = Arc::clone(&edited_session.checked);
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = edited_session
        .prepare_edit_with_request(&request, "values.wzi", CHANGED)
        .expect_err("the revision cannot saturate");
    assert_eq!(error, CompilerError::Invalidated);
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
    assert_eq!(answers(&edited_session), before);
    assert!(Arc::ptr_eq(&edited_session.checked, &checked));
    assert_eq!(
        edited_session.revision("values.wzi").unwrap(),
        Some(u64::MAX)
    );

    let mut current = session();
    current.revisions[1] = u64::MAX;
    let before = answers(&current);
    let checked = Arc::clone(&current.checked);
    let mut next = session();
    next.edit("values.wzi", CHANGED).unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = current
        .prepare_refresh_with_request(&request, next)
        .expect_err("the refreshed revision cannot wrap");
    assert_eq!(error, CompilerError::Invalidated);
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
    assert_eq!(answers(&current), before);
    assert!(Arc::ptr_eq(&current.checked, &checked));
    assert_eq!(current.revision("values.wzi").unwrap(), Some(u64::MAX));
}

#[test]
fn panic_after_preparation_drops_the_candidate_without_publishing_it() {
    let mut session = session();
    let before = answers(&session);
    let checked = Arc::clone(&session.checked);
    let revisions = session.revisions.clone();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _prepared = session
            .prepare_edit("values.wzi", CHANGED)
            .unwrap()
            .expect("known module");
        panic!("abandon prepared edit");
    }));
    assert!(panic.is_err());
    assert_eq!(answers(&session), before);
    assert!(Arc::ptr_eq(&session.checked, &checked));
    assert_eq!(session.revisions, revisions);

    session
        .prepare_edit("values.wzi", CHANGED)
        .unwrap()
        .expect("the candidate remains reusable")
        .commit();
    assert_eq!(session.revision("values.wzi").unwrap(), Some(1));
    assert_fresh(&session);
}

#[test]
fn a_session_owns_one_active_and_at_most_one_spare_version_whatever_its_edits_come_to() {
    use crate::compiler_control::CompilerLimits;

    let mut editor = session();
    assert_eq!(versions(&editor), (1, 1));
    assert!(editor.edit("values.wzi", CHANGED).unwrap());
    assert_eq!(versions(&editor), (2, 2));
    drop(editor.prepare_edit("values.wzi", &edited(43)).unwrap());
    assert_eq!(versions(&editor), (2, 2));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        editor
            .prepare_edit_with_request(&cancelled, "values.wzi", &edited(44))
            .err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(versions(&editor), (2, 2));

    // Withdrawn once checked: the staged candidate is never published.
    let withdrawn = CompilerRequest::new(CompilerProfile::default());
    let handle = withdrawn.cancel_handle();
    drop(
        editor
            .prepare_edit_with_request(&withdrawn, "values.wzi", &edited(45))
            .unwrap(),
    );
    assert!(handle.cancel());
    assert_eq!(withdrawn.try_publish(), Err(CompilerError::Cancelled));
    drop(withdrawn);
    assert_eq!(versions(&editor), (2, 2));

    assert!(editor.edit("values.wzi", VALUES).unwrap());
    assert_eq!(versions(&editor), (2, 2));
    assert_fresh(&editor);

    // The candidate becomes the spare only after every fallible preparation.
    let measured = CompilerRequest::new(CompilerProfile::default());
    drop(
        session()
            .prepare_edit_with_request(&measured, "values.wzi", CHANGED)
            .unwrap(),
    );
    let bill = measured.usage().work;
    for work in [16, bill / 2, bill - 1] {
        let mut fresh = session();
        let refused = CompilerRequest::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = fresh.prepare_edit_with_request(&refused, "values.wzi", CHANGED);
        assert!(
            matches!(&result, Err(CompilerError::BudgetExceeded { .. })),
            "{work} of {bill}: {:?}",
            result.as_ref().err()
        );
        drop(result);
        drop(refused);
        assert_eq!(versions(&fresh), (1, 1), "{work} of {bill}");
        assert!(fresh.edit("values.wzi", CHANGED).unwrap());
        assert_eq!(versions(&fresh), (2, 2));
    }
}

#[test]
fn dropping_a_session_releases_every_record_cell_and_root() {
    use crate::db::Db;

    let mut session = session();
    assert!(session.edit("values.wzi", CHANGED).unwrap());
    drop(session.prepare_edit("values.wzi", &edited(43)).unwrap());
    let store = session.db.with_database(|db| Arc::clone(db.arena_store()));
    let held = store.counts();
    assert_eq!((held.roots, held.programs), (2, 2));
    assert!(held.cache_cells > 0);
    drop(session);
    let counts = store.counts();
    assert_eq!(
        [
            counts.texts,
            counts.sources,
            counts.modules,
            counts.programs,
            counts.roles,
            counts.roots,
            counts.cache_cells,
            counts.buckets,
        ],
        [0; 8]
    );
}

#[test]
fn publicly_mutated_source_cannot_be_reused_by_noop_or_unrelated_edit() {
    for unrelated in [false, true] {
        let mut session = session();
        let original = Arc::clone(&session.checked);
        session.modules[1].source = VALUES.replace("41", "42");
        let (file, source) = if unrelated {
            ("main.wzi", MAIN)
        } else {
            ("values.wzi", "pub fn answer() -> Int { 42 }\n")
        };
        let result = session.prepare_edit(file, source);
        assert!(matches!(result, Err(CompilerError::Invalidated)));
        drop(result);
        assert!(Arc::ptr_eq(&session.checked, &original));
    }
}

#[test]
fn semantic_owners_count_active_and_spare_occurrences_and_exclude_caller_snapshots() {
    let mut session = session();
    let active = session.retained();
    assert_eq!(active.semantic.archives, 1);
    assert_eq!(active.semantic.assembly_inputs, 1);
    assert_eq!(active.semantic.assembly_world_anchors, 1);
    assert_eq!(active.semantic.coordinate_data, 1);
    assert_eq!(active.semantic.identity_bindings, 1);
    assert!(active.semantic.inference_bodies > 0);
    assert_eq!(
        active.semantic.inference_bodies,
        active.semantic.frozen_bodies
    );
    assert!(active.semantic.projections >= active.semantic.inference_bodies);
    assert!(active.semantic.namespace_anchors > 0);
    assert!(active.semantic.inference_retirement_bills > 0);
    assert_eq!(
        active.semantic.inference_retirement_bills,
        active.semantic.inference_bodies
    );
    assert!(active.semantic.linearity_retirement_bills > 0);
    assert_eq!(
        active.semantic.linearity_retirement_bills,
        active.semantic.linearity_results
    );
    assert!(active.semantic.effect_retirement_bills > 0);
    assert_eq!(
        active.semantic.effect_retirement_bills,
        active.semantic.effect_results
    );
    assert!(active.semantic.initial_catalogs > 0);
    assert!(active.semantic.catalog_facts > 0);
    assert!(active.semantic.initial_catalog_versions > 0);
    assert!(active.semantic.catalog_world_anchors > 0);
    assert!(active.semantic.catalog_coordinate_anchors > 0);

    let snapshots = session
        .inference_results_with_request(&CompilerRequest::new(CompilerProfile::default()))
        .unwrap();
    assert_eq!(session.retained(), active);
    session.edit("values.wzi", &edited(42)).unwrap();
    let two = session.retained();
    assert_eq!(two.semantic.archives, 2);
    assert_eq!(two.semantic.assembly_inputs, 2);
    assert_eq!(two.semantic.coordinate_data, 2);
    assert_eq!(two.semantic.identity_bindings, 2);
    let mut doubled = active.semantic;
    doubled.inference_retirement_bills *= 2;
    doubled.archives *= 2;
    doubled.inference_bodies *= 2;
    doubled.frozen_bodies *= 2;
    doubled.linearity_results *= 2;
    doubled.linearity_retirement_bills *= 2;
    doubled.effect_results *= 2;
    doubled.effect_retirement_bills *= 2;
    doubled.assembly_inputs *= 2;
    doubled.coordinate_data *= 2;
    doubled.identity_bindings *= 2;
    doubled.projections *= 2;
    doubled.assembly_world_anchors *= 2;
    doubled.namespace_anchors *= 2;
    doubled.projection_world_anchors *= 2;
    doubled.projection_coordinate_anchors *= 2;
    doubled.initial_catalogs *= 2;
    doubled.catalog_facts *= 2;
    doubled.initial_catalog_versions *= 2;
    doubled.catalog_world_anchors *= 2;
    doubled.catalog_coordinate_anchors *= 2;

    assert_eq!(two.semantic, doubled);
    session.versions.discard_spare();
    assert_eq!(session.retained().semantic, active.semantic);
    drop(snapshots);
    assert_eq!(session.retained().semantic, active.semantic);
    drop(session.prepare_edit("values.wzi", &edited(43)).unwrap());
    let prepared = session.retained();
    assert_eq!(prepared.semantic.archives, 2);
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        session.prepare_edit_with_request(&cancelled, "values.wzi", CHANGED),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(session.retained(), prepared);
    let refused = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: 1,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        session.prepare_edit_with_request(&refused, "values.wzi", CHANGED),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(session.retained(), prepared);
}

#[test]
fn semantic_owner_observation_has_exact_and_abnormal_boundaries() {
    for spare in [false, true] {
        let mut session = session();
        if spare {
            drop(session.prepare_edit("values.wzi", &edited(42)).unwrap());
        }
        let before = session.retained();
        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            session.retained_counts_with_request(&measured).unwrap(),
            before
        );
        let usage = measured.usage();
        assert!(usage.work > before.semantic.inference_bodies);
        assert_eq!(
            usage.storage,
            2 * crate::compiler_control::LOGICAL_NODE_BYTES
                + (1 + u64::from(spare)) * crate::compiler_control::LOGICAL_SLOT_BYTES
        );
        for (work, storage, success) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let request = CompilerRequest::new(
                crate::compiler_control::CompilerLimits {
                    work,
                    storage,
                    ..crate::compiler_control::CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = session.retained_counts_with_request(&request);
            if success {
                assert_eq!(result, Ok(before));
                assert_eq!(request.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert_eq!(session.retained(), before);
        }
        let trace = OwnerObservationBudget::new(None);
        assert_eq!(session.retained_counts_in(&trace), Ok(before));
        for (admission, index) in sampled_stops(trace.admissions.get())
            .map(|index| (true, index))
            .chain(sampled_stops(trace.polls.get()).map(|index| (false, index)))
        {
            for kind in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = OwnerObservationBudget::new(Some((admission, index, kind)));
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    session.retained_counts_in(&budget)
                }));
                match (kind, outcome) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected owner observation exit {admission}/{index}"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
                assert_eq!(session.retained(), before);
            }
        }
    }
}

#[test]
fn a_session_cannot_hold_more_diagnostics_than_a_cold_check_allows() {
    fn program(bad: usize) -> String {
        let bodies: Vec<_> = (0..4)
            .map(|at| {
                format!(
                    "fn f{at}() -> Int {{ {} }}\n",
                    if at < bad { "oops" } else { "1234" }
                )
            })
            .collect();
        format!("{}fn main() {{}}\n", bodies.concat())
    }
    fn limited(diagnostics: u64) -> CompilerRequest {
        CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                diagnostics,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }
    fn open(request: &CompilerRequest, text: &str) -> Result<Session, CompilerError> {
        let module = analyze_source("main", "main.wzi", text.to_string());
        Session::from_modules_with_request(request, vec![module], 0)
    }
    fn edit(
        session: &mut Session,
        request: &CompilerRequest,
        text: &str,
    ) -> Result<(), CompilerError> {
        session
            .prepare_edit_with_request(request, "main.wzi", text)?
            .unwrap()
            .commit();
        Ok(())
    }
    let (three, four) = (program(3), program(4));

    let cold = limited(4);
    open(&cold, &four).unwrap();
    assert_eq!(cold.usage().diagnostics, 4);
    assert!(matches!(
        open(&limited(3), &four),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let mut session = open(&limited(3), &three).unwrap();
    assert!(matches!(
        edit(&mut session, &limited(3), &four),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(session.diagnostics().unwrap().len(), 3);

    let reused = limited(4);
    edit(&mut session, &reused, &four).unwrap();
    assert_eq!(reused.usage().diagnostics, 4);
    assert_eq!(session.diagnostics().unwrap().len(), 4);

    let hit = limited(3);
    edit(&mut session, &hit, &three).unwrap();
    assert_eq!(hit.usage().diagnostics, 3);
    assert!(matches!(
        edit(&mut session, &limited(3), &four),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(session.diagnostics().unwrap().len(), 3);

    let bad = |count: usize| {
        (0..count)
            .map(|at| format!("pub fn bad{at}() -> Int {{ oops }}\n"))
            .collect::<Vec<_>>()
            .concat()
    };
    let main = format!(
        "import other\n{}fn main() {{ let _ = other.fine() }}\n",
        bad(20)
    );
    let other = |count: usize| format!("pub fn fine() -> Int {{ 1 }}\n{}", bad(count));
    let modules = |count: usize| {
        vec![
            analyze_source("main", "main.wzi", main.clone()),
            analyze_source("other", "other.wzi", other(count)),
        ]
    };
    assert!(matches!(
        Session::from_modules_with_request(&limited(30), modules(20), 0),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let mut session = Session::from_modules_with_request(&limited(30), modules(0), 0).unwrap();
    assert!(matches!(
        session
            .prepare_edit_with_request(&limited(30), "other.wzi", &other(20))
            .map(|_| ()),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(session.diagnostics().unwrap().len(), 20);
}

#[test]
fn the_diagnostics_charged_are_the_ones_the_answer_holds() {
    fn limited(diagnostics: u64) -> CompilerRequest {
        CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                diagnostics,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }
    fn open(request: &CompilerRequest, text: &str) -> Result<Session, CompilerError> {
        let module = analyze_source("main", "main.wzi", text.to_string());
        Session::from_modules_with_request(request, vec![module], 0)
    }
    fn edit(session: &mut Session, holds: u64, text: &str) {
        let request = limited(holds);
        session
            .prepare_edit_with_request(&request, "main.wzi", text)
            .unwrap()
            .unwrap()
            .commit();
        assert_eq!(request.usage().diagnostics, holds);
    }
    let lookahead = include_str!("../../../../../examples/v0.3/config_loader.wzi");
    let probe = include_str!(
        "../../../tests/fixtures/embedded/programs/check/a_sealed_function_field_is_not_a_call-03.wzi"
    );
    let hole = "fn main() uses io {
    print(\"{1 + + 2}\")
}
";
    for (text, holds) in [(lookahead, 0), (probe, 1), (hole, 1)] {
        let cold = limited(holds);
        let mut session = open(&cold, text).unwrap();
        assert_eq!(cold.usage().diagnostics, holds);
        assert_eq!(session.diagnostics().unwrap().len() as u64, holds);
        if holds > 0 {
            assert!(open(&limited(holds - 1), text).is_err());
        }
        edit(
            &mut session,
            holds,
            &format!(
                "// edited
{text}"
            ),
        );
        edit(&mut session, holds, text);
    }
}
