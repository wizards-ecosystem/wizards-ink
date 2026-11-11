use super::*;

use std::fmt;

use crate::compiler_control::{CompilerLimits, CompilerUsage};
use crate::execution::ExecutionOptions;

fn exact_profile(usage: CompilerUsage) -> CompilerProfile {
    CompilerLimits {
        source_bytes: CompilerLimits::V1.source_bytes,
        operation_source_bytes: usage.operation_source_bytes,
        modules: CompilerLimits::V1.modules,
        import_edges: CompilerLimits::V1.import_edges,
        program_targets: usage.program_targets,
        work: usage.work,
        storage: usage.storage,
        diagnostics: usage.diagnostics,
        answer_bytes: usage.answer_bytes,
    }
    .validate()
    .unwrap()
}

fn return_rejection(request: &CompilerRequest) -> Result<Rejection, CompilerError> {
    let repl = Repl::new();
    let statements = ["return".to_string()];
    match repl.compile_with(&[], &statements, request, &RootDatabase::default()) {
        Err(CompileError::Rejected(report)) => Ok(report),
        Err(CompileError::Compiler(error)) => Err(error),
        Ok(_) => panic!("return must be rejected by the session"),
    }
}

fn repl_with_x() -> Repl {
    let mut repl = Repl::new();
    assert!(matches!(repl.feed("let x = 1").unwrap(), Answer::Quiet));
    repl
}

fn syntax_rejection_module() -> ModuleData {
    project::analyze_source(
        "repl",
        "repl.wzi",
        "fn main() {\n    let =\n    let =\n}\n".to_string(),
    )
    .unwrap()
}

fn printed(repl: &mut Repl, entry: &str) -> String {
    match repl.feed(entry).unwrap() {
        Answer::Printed(text) => text,
        Answer::Quiet => String::new(),
        Answer::Rejected(report) => panic!("rejected `{entry}`:\n{report}"),
        Answer::Panicked(report) => panic!("panicked on `{entry}`:\n{report}"),
    }
}

fn rejected(repl: &mut Repl, entry: &str) -> String {
    match repl.feed(entry).unwrap() {
        Answer::Rejected(report) => report.text,
        other => panic!(
            "expected `{entry}` to be rejected, got {}",
            match other {
                Answer::Printed(text) => format!("output {text:?}"),
                Answer::Quiet => "silence".to_string(),
                Answer::Panicked(report) => format!("a panic:\n{report}"),
                Answer::Rejected(_) => unreachable!(),
            }
        ),
    }
}

fn panicked(repl: &mut Repl, entry: &str) -> String {
    match repl.feed(entry).unwrap() {
        Answer::Panicked(report) => report,
        _ => panic!("expected `{entry}` to panic"),
    }
}

fn run_both(source: String) -> (String, String) {
    let modules = project::with_prelude(vec![
        project::analyze_source("repl", "repl.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "the saved session must still check");
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();

    let mut walked = Vec::new();
    crate::interp::run_main(&checked, &units, Vec::new(), 0, &mut walked)
        .expect("the tree-walker runs the saved session");
    let mut compiled = Vec::new();
    vm::run_main(&checked, &units, Vec::new(), 0, &mut compiled)
        .expect("the VM runs the saved session");
    (
        String::from_utf8(walked).expect("tree-walker output is UTF-8"),
        String::from_utf8(compiled).expect("VM output is UTF-8"),
    )
}

fn recursive_repl() -> Repl {
    Repl::with_profile(
        crate::execution::ExecutionOptions {
            max_call_depth: 4000,
        }
        .validate()
        .expect("supported profile"),
    )
}

fn assert_recursion_limit(repl: &Repl, report: &str) {
    let crate::execution::FailureCause::ResourceLimit(limit) =
        &repl.last_failure().expect("typed recursion refusal").cause
    else {
        panic!("expected a resource limit");
    };
    assert_eq!((limit.limit, limit.attempted), (4000, 4001));
    assert_eq!(
        report.lines().next(),
        Some("resource limit reached: guest-call-depth (limit 4000, attempted 4001)")
    );
}

#[test]
fn literal_session_rejections_obey_the_answer_boundary() {
    const LEADING: &str = "error: this line continues the entry before it, and that one has already run\n  = help: end the previous line with the operator so the session buffers it";
    const RETURN: &str =
        "error: `return` would end the session, which keeps going: bind the value instead";

    let mut measured_repl = Repl::new();
    measured_repl.statements.push("let n = 1".to_string());
    let measured = CompilerRequest::new(CompilerProfile::default());
    let Answer::Rejected(report) = measured_repl
        .feed_with_request("    && true", &measured, &RootDatabase::default())
        .unwrap()
    else {
        panic!("a leading continuation must be rejected");
    };
    assert_eq!(report.text, LEADING);
    let leading_usage = measured.usage();
    assert_eq!(leading_usage.answer_bytes, LEADING.len() as u64);

    let mut exact_repl = Repl::new();
    exact_repl.statements.push("let n = 1".to_string());
    let exact = CompilerRequest::new(exact_profile(leading_usage));
    let Answer::Rejected(report) = exact_repl
        .feed_with_request("    && true", &exact, &RootDatabase::default())
        .unwrap()
    else {
        panic!("a leading continuation must be rejected");
    };
    assert_eq!(report.text, LEADING);
    assert_eq!(exact.usage(), leading_usage);

    let mut one_under_repl = Repl::new();
    one_under_repl.statements.push("let n = 1".to_string());
    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        answer_bytes: leading_usage.answer_bytes - 1,
        ..leading_usage
    }));
    let error = one_under_repl
        .feed_with_request("    && true", &one_under, &RootDatabase::default())
        .expect_err("one answer byte below the leading-continuation report");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under_repl.statements, ["let n = 1"]);
    assert_eq!(one_under.try_publish(), Err(error));

    let measured = CompilerRequest::new(CompilerProfile::default());
    let report = return_rejection(&measured).unwrap();
    assert_eq!(report.text, RETURN);
    let return_usage = measured.usage();
    assert_eq!(return_usage.answer_bytes, RETURN.len() as u64);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(return_usage));
    assert_eq!(return_rejection(&exact).unwrap().text, RETURN);
    assert_eq!(exact.usage(), return_usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        answer_bytes: return_usage.answer_bytes - 1,
        ..return_usage
    }));
    let error = return_rejection(&one_under).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        return_rejection(&cancelled).unwrap_err(),
        CompilerError::Cancelled
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn allowance_rejection_streams_one_bounded_answer() {
    let withheld = crate::authority::Withheld {
        effects: vec!["fs.read".to_string(), "io".to_string()],
        ambient: Vec::new(),
    };
    let expected = "error: this entry uses fs.read, io, which the session was not allowed\n  = help: start the session with --allow fs.read --allow io to grant it";

    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        prepare_allowance_text(&measured, &withheld).unwrap(),
        expected
    );
    let usage = measured.usage();
    assert_eq!(usage.answer_bytes, expected.len() as u64);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(usage));
    assert_eq!(prepare_allowance_text(&exact, &withheld).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        answer_bytes: usage.answer_bytes - 1,
        ..usage
    }));
    let error = prepare_allowance_text(&one_under, &withheld).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        prepare_allowance_text(&cancelled, &withheld),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn vm_compile_rejection_is_bounded_and_invalidates_on_display_panic() {
    struct PanickingDisplay;
    impl fmt::Display for PanickingDisplay {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("VM error display panicked")
        }
    }
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        prepare_vm_compile_text(&measured, &"invalid bytecode").unwrap(),
        "error: invalid bytecode"
    );
    let usage = measured.usage();
    assert_eq!(usage.answer_bytes, 23);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(usage));
    assert_eq!(
        prepare_vm_compile_text(&exact, &"invalid bytecode").unwrap(),
        "error: invalid bytecode"
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        answer_bytes: usage.answer_bytes - 1,
        ..usage
    }));
    let error = prepare_vm_compile_text(&one_under, &"invalid bytecode").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let panicked = CompilerRequest::new(CompilerProfile::default());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = prepare_vm_compile_text(&panicked, &PanickingDisplay);
    }));
    assert!(result.is_err());
    assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn source_rendering_has_exact_storage_and_retirement_boundaries() {
    let items = ["fn helper() -> Int { 1 }".to_string()];
    let statements = ["let n = helper()".to_string(), "print(\"{n}\")".to_string()];
    let expected = "fn helper() -> Int { 1 }\n\nfn main() uses io {\n    let n = helper()\n    print(\"{n}\")\n}\n";

    let measured = CompilerRequest::new(CompilerProfile::default());
    let rendered = Repl::render_with_request(&items, &statements, "uses io", &measured).unwrap();
    assert_eq!(rendered, expected);
    let construction = measured.usage();
    retire_owned_text(measured.control(), rendered).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 1);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(complete));
    let actual = Repl::render_with_request(&items, &statements, "uses io", &exact).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(exact.usage(), construction);
    retire_owned_text(exact.control(), actual).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        work: complete.work - 1,
        ..complete
    }));
    let rendered = Repl::render_with_request(&items, &statements, "uses io", &one_under).unwrap();
    assert_eq!(one_under.usage(), construction);
    let error = retire_owned_text(one_under.control(), rendered).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let no_storage = CompilerRequest::new(exact_profile(CompilerUsage {
        storage: construction.storage - 1,
        ..complete
    }));
    let error = Repl::render_with_request(&items, &statements, "uses io", &no_storage).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(no_storage.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        Repl::render_with_request(&items, &statements, "uses io", &cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn duplicate_name_spelling_retires_at_an_exact_boundary() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let taken = measured.format_temporary_text(format_args!("x")).unwrap();
    let construction = measured.usage();
    let mut report = Rejection::new(
        "duplicate-binding",
        Rendered {
            text: String::new(),
            diagnostics: 0,
        },
        Some(taken),
    );
    report.retire_taken_with_request(&measured).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 1);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(complete));
    let taken = exact.format_temporary_text(format_args!("x")).unwrap();
    assert_eq!(exact.usage(), construction);
    let mut report = Rejection::new(
        "duplicate-binding",
        Rendered {
            text: String::new(),
            diagnostics: 0,
        },
        Some(taken),
    );
    report.retire_taken_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        work: complete.work - 1,
        ..complete
    }));
    let taken = one_under.format_temporary_text(format_args!("x")).unwrap();
    assert_eq!(one_under.usage(), construction);
    let mut report = Rejection::new(
        "duplicate-binding",
        Rendered {
            text: String::new(),
            diagnostics: 0,
        },
        Some(taken),
    );
    let error = report.retire_taken_with_request(&one_under).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let taken = cancelled.format_temporary_text(format_args!("x")).unwrap();
    let at_cancel = cancelled.usage();
    let mut report = Rejection::new(
        "duplicate-binding",
        Rendered {
            text: String::new(),
            diagnostics: 0,
        },
        Some(taken),
    );
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        report.retire_taken_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), at_cancel);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn duplicate_name_takeover_has_an_exact_and_rollback_boundary() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut measured_repl = repl_with_x();
    assert!(matches!(
        measured_repl
            .feed_with_request("let x = 2", &measured, &RootDatabase::default())
            .unwrap(),
        Answer::Quiet
    ));
    let complete = measured.usage();
    assert_eq!((complete.diagnostics, complete.answer_bytes), (0, 0));

    let exact = CompilerRequest::new(exact_profile(complete));
    let mut exact_repl = repl_with_x();
    assert!(matches!(
        exact_repl
            .feed_with_request("let x = 2", &exact, &RootDatabase::default())
            .unwrap(),
        Answer::Quiet
    ));
    assert_eq!(exact.usage(), complete);

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        work: complete.work - 1,
        ..complete
    }));
    let mut refused_repl = repl_with_x();
    let items = refused_repl.items.clone();
    let statements = refused_repl.statements.clone();
    let clause = refused_repl.clause.clone();
    let error = refused_repl
        .feed_with_request("let x = 2", &one_under, &RootDatabase::default())
        .expect_err("one work unit below duplicate-name retirement");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, complete.work - 1);
    assert_eq!(one_under.usage().answer_bytes, complete.answer_bytes);
    assert_eq!(refused_repl.items, items);
    assert_eq!(refused_repl.statements, statements);
    assert_eq!(refused_repl.clause, clause);
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn syntax_rejection_report_has_exact_and_one_under_boundaries() {
    let module = syntax_rejection_module();
    let expected_diagnostics = module.syntax_diagnostics();
    assert!(expected_diagnostics.len() > 1);

    let measured = CompilerRequest::new(CompilerProfile::default());
    let rendered = render_repl_syntax_diagnostics(&measured, &module)
        .unwrap()
        .expect("syntax rejection");
    let complete = measured.usage();
    assert_eq!(
        rendered
            .1
            .text
            .lines()
            .filter(|line| line.starts_with("error["))
            .count(),
        expected_diagnostics.len()
    );
    assert_eq!(rendered.1.diagnostics, expected_diagnostics.len() as u64);
    assert_eq!(complete.answer_bytes, rendered.1.text.len() as u64);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(complete));
    assert_eq!(
        render_repl_syntax_diagnostics(&exact, &module).unwrap(),
        Some(rendered)
    );
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        work: complete.work - 1,
        ..complete
    }));
    let error = render_repl_syntax_diagnostics(&one_under, &module).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, complete.work - 1);
    assert_eq!(one_under.usage().answer_bytes, complete.answer_bytes);
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn diagnostic_report_invalidates_or_stops_after_source_preparation() {
    let module = syntax_rejection_module();
    let diagnostic =
        Diagnostic::error("repl-test", crate::span::Span::new(0, 2), "test diagnostic");

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let cancel = cancelled.cancel_handle();
    let mut pending = Some(&diagnostic);
    let diagnostics = std::iter::from_fn(|| {
        let diagnostic = pending.take()?;
        assert!(cancel.cancel());
        Some(diagnostic)
    });
    assert_eq!(
        render_repl_diagnostics(&cancelled, &module, diagnostics),
        Err(CompilerError::Cancelled)
    );
    assert!(cancelled.usage().storage > 0);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let panicked = CompilerRequest::new(CompilerProfile::default());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let diagnostics = std::iter::once_with(|| -> &'static Diagnostic {
            panic!("diagnostic iterator panicked")
        });
        let _ = render_repl_diagnostics(&panicked, &module, diagnostics);
    }));
    assert!(result.is_err());
    assert!(panicked.usage().storage > 0);
    assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn source_fallback_has_answer_and_retirement_boundaries() {
    let mut repl = Repl::new();
    repl.statements.push("let =".to_string());
    let fallback = "fn main() {\n    let =\n}\n".to_string();
    assert!(
        project::analyze_source("repl", "repl.wzi", fallback.clone())
            .unwrap()
            .syntax_diagnostics()
            .len()
            > 1
    );

    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        repl.source_with_request(&measured, &RootDatabase::default())
            .unwrap(),
        fallback
    );
    let complete = measured.usage();
    assert_eq!(complete.answer_bytes, fallback.len() as u64);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_profile(complete));
    assert_eq!(
        repl.source_with_request(&exact, &RootDatabase::default())
            .unwrap(),
        fallback
    );
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    for limits in [
        CompilerUsage {
            work: complete.work - 1,
            ..complete
        },
        CompilerUsage {
            answer_bytes: complete.answer_bytes - 1,
            ..complete
        },
    ] {
        let one_under = CompilerRequest::new(exact_profile(limits));
        let error = repl
            .source_with_request(&one_under, &RootDatabase::default())
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(one_under.usage().work <= limits.work);
        assert!(one_under.usage().answer_bytes <= limits.answer_bytes);
        assert_eq!(one_under.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let prepared =
        Repl::render_with_request(&repl.items, &repl.statements, &repl.clause, &cancelled).unwrap();
    assert_eq!(prepared, fallback);
    let formatted = crate::fmt::format_with_request(&cancelled, &db, &prepared);
    assert!(matches!(
        &formatted,
        Err(crate::fmt::FormatError::Diagnostics(_))
    ));
    let at_cancel = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        prepare_repl_source_answer(&cancelled, prepared, formatted),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), at_cancel);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn stopped_compilation_preserves_the_session_for_a_fresh_request() {
    let mut repl = Repl::new();
    assert!(matches!(
        repl.feed("fn saved() -> Int { 7 }").unwrap(),
        Answer::Quiet
    ));
    let items = repl.items.clone();
    let statements = repl.statements.clone();
    let clause = repl.clause.clone();
    let db = RootDatabase::default();
    for entry in ["fn stopped() {}", "let stopped = saved()", "saved()"] {
        let request = CompilerRequest::new(CompilerProfile::default());
        assert!(request.cancel_handle().cancel());
        assert!(matches!(
            repl.feed_with_request(entry, &request, &db),
            Err(CompilerError::Cancelled)
        ));
        assert_eq!(repl.items, items);
        assert_eq!(repl.statements, statements);
        assert_eq!(repl.clause, clause);
        assert!(repl.last_failure().is_none());
    }
    assert_eq!(printed(&mut repl, "saved()"), "7\n");
}

#[test]
fn entry_profiles_refuse_then_allow_fresh_sessions_and_preserve_saved_locals() {
    let entries =
        include_str!("../../tests/fixtures/embedded/templates/guest_depth_repl/session-01.wzi")
            .lines()
            .collect::<Vec<_>>();
    let profile = |max_call_depth| {
        crate::execution::ExecutionOptions { max_call_depth }
            .validate()
            .expect("supported profile")
    };
    let mut zero = Repl::with_profile(profile(0));
    assert!(matches!(zero.feed(entries[0]).unwrap(), Answer::Quiet));
    assert!(matches!(
        zero.feed(entries[1]).unwrap(),
        Answer::Panicked(_)
    ));
    let crate::execution::FailureCause::ResourceLimit(limit) =
        &zero.last_failure().expect("typed root refusal").cause
    else {
        panic!("expected a resource limit");
    };
    assert_eq!((limit.limit, limit.attempted), (0, 1));
    assert!(!zero.source().unwrap().contains("let saved"));

    let mut one = Repl::with_profile(profile(1));
    printed(&mut one, entries[0]);
    printed(&mut one, entries[1]);
    assert!(matches!(one.feed(entries[2]).unwrap(), Answer::Panicked(_)));
    let crate::execution::FailureCause::ResourceLimit(limit) =
        &one.last_failure().expect("typed callee refusal").cause
    else {
        panic!("expected a resource limit");
    };
    assert_eq!((limit.limit, limit.attempted), (1, 2));
    assert_eq!(limit.callee.name, "leaf");
    assert_eq!(printed(&mut one, entries[3]), "1\n");
    assert!(one.last_failure().is_none());

    let mut two = Repl::with_profile(profile(2));
    printed(&mut two, entries[0]);
    printed(&mut two, entries[1]);
    for _ in 0..3 {
        assert_eq!(printed(&mut two, entries[2]), "9\n");
    }
    assert_eq!(printed(&mut two, entries[3]), "1\n");
}

#[test]
fn a_compile_computes_each_phase_once_and_leaves_its_database_empty() {
    let repl = Repl::new();
    let db = RootDatabase::default();
    let request = CompilerRequest::new(CompilerProfile::default());
    assert!(repl.compile(&request, &db).is_ok());
    let counts = db.query_counts();
    assert_eq!(
        (counts.lex, counts.parse, counts.lower, counts.analyze),
        (2, 2, 2, 2)
    );
    let held = db.arena_counts();
    assert_eq!(
        (held.roots, held.sources, held.modules, held.cache_cells),
        (0, 0, 0, 0)
    );
}

#[test]
fn a_session_is_attenuated_like_a_launch() {
    let mut repl = Repl::with_grants(&[], true).expect("nothing to grant is a grant");
    printed(&mut repl, "let x = 1 + 1");
    let why = rejected(&mut repl, "print(\"{x}\")");
    assert!(why.contains("uses io"), "{why}");
    assert!(why.contains("--allow io"), "{why}");
    assert!(
        !repl.source().unwrap().contains("print"),
        "{}",
        repl.source().unwrap()
    );

    let mut repl = Repl::with_grants(&["io".to_string()], false).expect("io is an effect");
    printed(&mut repl, "let x = 1 + 1");
    assert_eq!(printed(&mut repl, "print(\"{x}\")"), "2\n");

    assert!(matches!(
        Repl::with_grants(&["nonsense".to_string()], false),
        Err(ReplError::Allowance(AllowanceError::Unknown(name))) if name == "nonsense"
    ));
}

#[test]
fn a_scoped_flag_never_covers_an_ambient_entry() {
    let flags = ["fs.read:data".to_string(), "io".to_string()];
    let mut repl = Repl::with_grants(&flags, false).expect("a scoped grant");
    printed(&mut repl, "import std.fs");
    let why = rejected(&mut repl, "print(\"{fs.exists(\"/\")}\")");
    assert!(why.contains("uses fs.read ambiently"), "{why}");
    assert!(why.contains("`--allow fs.read:data`"), "{why}");
    assert_eq!(
        printed(&mut repl, "print(\"still here\")"),
        "still here
"
    );
}

#[test]
fn a_multi_line_entry_is_canonically_indented() {
    let mut repl = Repl::new();
    printed(&mut repl, "let xs = [1, 2, 3]");
    printed(&mut repl, "for x in xs {\n    print(\"{x}\")\n}");
    let source = repl.source().unwrap();
    assert_eq!(
        source,
        "fn main() uses io {\n    let xs = [1, 2, 3]\n    for x in xs {\n        print(\"{x}\")\n    }\n}\n"
    );
    assert_eq!(crate::fmt::format(&source).as_deref(), Ok(source.as_str()));
}

#[test]
fn a_binding_outlives_the_entry_that_made_it() {
    let mut repl = Repl::new();
    assert_eq!(printed(&mut repl, "let n = 21"), "");
    assert_eq!(printed(&mut repl, "n * 2"), "42\n");
    assert_eq!(printed(&mut repl, "n"), "21\n");
}

#[test]
fn a_later_nonescaping_closure_shares_an_existing_local() {
    let mut repl = Repl::new();
    assert_eq!(printed(&mut repl, "let n = 21"), "");
    assert_eq!(printed(&mut repl, "[0].map(fn(_item) { n })"), "[21]\n");

    let expected = "[21]\n";
    let (walked, compiled) = run_both(repl.source().unwrap());
    assert_eq!(walked, expected);
    assert_eq!(compiled, expected);
}

#[test]
fn nested_nonescaping_closures_share_a_resumed_local() {
    let mut repl = Repl::new();
    assert_eq!(printed(&mut repl, "let base = 40"), "");
    assert_eq!(
        printed(
            &mut repl,
            "[0].map(fn(_outer) { [0].map(fn(_inner) { base + 2 })[0] })",
        ),
        "[42]\n"
    );

    let expected = "[42]\n";
    let (walked, compiled) = run_both(repl.source().unwrap());
    assert_eq!(walked, expected);
    assert_eq!(compiled, expected);
}

#[test]
fn a_panicking_entry_cannot_mutate_a_resumed_cell() {
    let mut repl = Repl::new();
    printed(&mut repl, "var total = 7");
    assert_eq!(
        printed(
            &mut repl,
            "[0].map(fn(_item) {\n    total += 1\n    total\n})",
        ),
        "[8]\n"
    );
    match repl
        .feed("let doomed = {\n    total += 10\n    1 / 0\n}")
        .unwrap()
    {
        Answer::Panicked(report) => assert!(report.contains("division by zero"), "{report}"),
        _ => panic!("expected the later entry to panic"),
    }
    assert_eq!(printed(&mut repl, "total"), "8\n");
}

#[test]
fn identity_values_keep_their_identity_across_entries() {
    let mut repl = Repl::new();
    printed(&mut repl, "let ch: Channel<Int> = channel(2)");
    printed(&mut repl, "ch.send(7)");
    assert_eq!(printed(&mut repl, "ch.receive()"), "Some(7)\n");
}

#[test]
fn incompatible_retained_declarations_reject_items_before_publication() {
    let mut repl = Repl::new();
    printed(&mut repl, "let n = 41");
    printed(&mut repl, "let f = fn() -> Int { n + 1 }");
    let before = repl.source().unwrap();
    let declaration = repl
        .closure_declarations
        .iter_mut()
        .find(|declaration| !declaration.captures.is_empty())
        .unwrap();
    declaration.captures.push(declaration.captures[0]);
    let report = rejected(&mut repl, "fn dummy() -> Int { 0 }");
    assert!(
        report.contains("retained closure's declaration changed"),
        "{report}"
    );
    assert_eq!(repl.source().unwrap(), before);
    assert_eq!(
        repl.closure_declarations
            .iter()
            .map(|declaration| declaration.captures.len())
            .max(),
        Some(2)
    );
}

#[test]
fn closure_declaration_preparation_has_exact_and_abnormal_boundaries() {
    let empty = CompilerRequest::new(CompilerProfile::default());
    assert!(
        prepare_closure_declarations(&empty, &[], &crate::vm::Program::default())
            .ok()
            .expect("empty registry")
            .is_empty()
    );
    assert_eq!(empty.usage().work, 3);
    let mut repl = Repl::new();
    printed(&mut repl, "let n = 41");
    printed(&mut repl, "let f = fn() -> Int { n + 1 }");
    let built = repl
        .compile(
            &CompilerRequest::new(CompilerProfile::default()),
            &RootDatabase::default(),
        )
        .ok()
        .expect("prepared declaration fixture");
    let measured = CompilerRequest::new(CompilerProfile::default());
    let declarations =
        prepare_closure_declarations(&measured, &repl.closure_declarations, &built.program)
            .ok()
            .expect("prepared declaration fixture");
    assert_eq!(declarations.len(), repl.closure_declarations.len());
    let usage = measured.usage();
    let exact = CompilerRequest::new(exact_profile(usage));
    prepare_closure_declarations(&exact, &repl.closure_declarations, &built.program)
        .ok()
        .expect("prepared declaration fixture");
    assert_eq!(exact.usage(), usage);
    exact.try_publish().expect("prepared declaration fixture");
    for limits in [
        CompilerUsage {
            work: usage.work - 1,
            ..usage
        },
        CompilerUsage {
            storage: usage.storage - 1,
            ..usage
        },
    ] {
        let stopped = CompilerRequest::new(exact_profile(limits));
        let error =
            prepare_closure_declarations(&stopped, &repl.closure_declarations, &built.program)
                .unwrap_err();
        assert!(matches!(
            error,
            CompileError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
    }
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        prepare_closure_declarations(&cancelled, &repl.closure_declarations, &built.program),
        Err(CompileError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(printed(&mut repl, "f()"), "42\n");
}

#[test]
fn an_item_publishes_its_closure_declarations() {
    let mut repl = Repl::new();
    printed(
        &mut repl,
        "fn make() -> fn(Int) -> Int { fn(value: Int) -> Int { value + 1 } }",
    );
    assert_eq!(repl.closure_declarations.len(), 1);
    printed(&mut repl, "let saved = make()");
    assert_eq!(printed(&mut repl, "saved(41)"), "42\n");
}

#[test]
fn failed_evaluation_preserves_the_retained_declaration_baseline() {
    let mut repl = Repl::new();
    printed(&mut repl, "let n = 41");
    printed(&mut repl, "let f = fn() -> Int { n + 1 }");
    let before: Vec<_> = repl
        .closure_declarations
        .iter()
        .map(|declaration| {
            (
                declaration.site,
                declaration.params.clone(),
                declaration.captures.clone(),
            )
        })
        .collect();
    panicked(
        &mut repl,
        "let doomed = {\nlet candidate = fn() -> Int { n }\nlet value = candidate()\nvalue / 0\n}",
    );
    let after: Vec<_> = repl
        .closure_declarations
        .iter()
        .map(|declaration| {
            (
                declaration.site,
                declaration.params.clone(),
                declaration.captures.clone(),
            )
        })
        .collect();
    assert_eq!(after, before);
    printed(&mut repl, "fn dummy() -> Int { 0 }");
    assert_eq!(printed(&mut repl, "f()"), "42\n");
}

#[test]
fn a_stored_closure_survives_a_later_item() {
    let mut repl = Repl::new();
    printed(&mut repl, "let f = fn(x: Int) -> Int { x + 1 }");
    printed(&mut repl, "fn dummy() -> Int { 0 }");
    assert_eq!(printed(&mut repl, "f(41)"), "42\n");

    let (walked, compiled) = run_both(repl.source().unwrap());
    assert_eq!(walked, "42\n");
    assert_eq!(compiled, "42\n");
}

#[test]
fn a_stored_main_function_does_not_retarget_to_a_later_item() {
    let mut repl = recursive_repl();
    printed(&mut repl, "let saved = main");
    printed(&mut repl, "fn dummy() { panic(\"retargeted\") }");
    let report = panicked(&mut repl, "saved()");
    assert!(!report.contains("retargeted"), "{report}");
    assert_recursion_limit(&repl, &report);
}

#[test]
fn nested_stored_main_functions_keep_their_source_identity() {
    let mut repl = recursive_repl();
    printed(&mut repl, "let saved = [main]");
    printed(&mut repl, "let invoke = fn() { saved[0]() }");
    printed(&mut repl, "fn dummy() { panic(\"retargeted\") }");
    let report = panicked(&mut repl, "invoke()");
    assert!(!report.contains("retargeted"), "{report}");
    assert_recursion_limit(&repl, &report);
}

#[test]
fn a_rejected_item_does_not_rekey_a_stored_main_function() {
    let mut repl = recursive_repl();
    printed(&mut repl, "let saved = main");
    let report = rejected(&mut repl, "fn broken() { nowhere }");
    assert!(report.contains("unknown-name"), "{report}");
    printed(&mut repl, "fn dummy() { panic(\"retargeted\") }");
    let report = panicked(&mut repl, "saved()");
    assert!(!report.contains("retargeted"), "{report}");
    assert_recursion_limit(&repl, &report);
}

#[test]
fn multiple_stored_closures_keep_distinct_sites() {
    let mut repl = Repl::new();
    printed(&mut repl, "let inc = fn(x: Int) -> Int { x + 1 }");
    printed(&mut repl, "let double = fn(x: Int) -> Int { x * 2 }");
    printed(&mut repl, "fn dummy() -> Int { 0 }");
    assert_eq!(printed(&mut repl, "inc(20) + double(10)"), "41\n");
}

#[test]
fn nested_closures_survive_an_item_with_a_default_body() {
    let mut repl = Repl::new();
    printed(
        &mut repl,
        "let make = fn(offset: Int) -> fn(Int) -> Int {\n    fn(value: Int) -> Int { value + offset }\n}",
    );
    printed(&mut repl, "let add_two = make(2)");
    printed(&mut repl, "fn dummy(value: Int = 0) -> Int { value }");
    assert_eq!(printed(&mut repl, "dummy()"), "0\n");
    assert_eq!(printed(&mut repl, "add_two(40)"), "42\n");

    let (walked, compiled) = run_both(repl.source().unwrap());
    assert_eq!(walked, "0\n42\n");
    assert_eq!(compiled, "0\n42\n");
}

#[test]
fn a_rejected_entry_does_not_rekey_a_stored_closure() {
    let mut repl = Repl::new();
    printed(&mut repl, "let f = fn(x: Int) -> Int { x + 1 }");
    let report = rejected(&mut repl, "fn broken() -> Int { nowhere }");
    assert!(report.contains("unknown-name"), "{report}");
    assert_eq!(printed(&mut repl, "f(41)"), "42\n");
}

#[test]
fn renaming_an_item_does_not_rekey_a_closure_it_created() {
    let mut repl = Repl::new();
    printed(&mut repl, "fn make() -> fn() -> Int { fn() -> Int { 1 } }");
    printed(&mut repl, "let old = make()");
    printed(&mut repl, "fn make() -> fn() -> Int { fn() -> Int { 2 } }");
    assert_eq!(printed(&mut repl, "old()"), "1\n");
    assert_eq!(printed(&mut repl, "make()()"), "2\n");
}

#[test]
fn nothing_that_already_ran_runs_twice() {
    let mut repl = Repl::new();
    assert_eq!(printed(&mut repl, "print(\"once\")"), "once\n");
    assert_eq!(printed(&mut repl, "print(\"twice\")"), "twice\n");
    assert_eq!(printed(&mut repl, "print(\"thrice\")"), "thrice\n");
}

#[test]
fn a_declaration_joins_the_session() {
    let mut repl = Repl::new();
    assert_eq!(
        printed(&mut repl, "fn twice(x: Int) -> Int {\n    x * 2\n}"),
        ""
    );
    assert_eq!(printed(&mut repl, "twice(21)"), "42\n");
}

#[test]
fn only_the_generated_main_borrows_effect_inference() {
    let mut repl = Repl::new();
    let report = rejected(&mut repl, "fn noisy() { print(\"noise\") }");
    assert!(report.contains("error[missing-effect]"), "{report}");
    assert!(report.contains("`noisy`"), "{report}");
    assert!(
        !repl.source().unwrap().contains("noisy"),
        "{}",
        repl.source().unwrap()
    );

    printed(&mut repl, "fn noisy() uses io { print(\"noise\") }");
    assert_eq!(printed(&mut repl, "noisy()"), "noise\n");
}

#[test]
fn a_statement_that_changes_a_binding_is_remembered() {
    let mut repl = Repl::new();
    printed(&mut repl, "var total = 0");
    printed(&mut repl, "for i in 1..=3 {\n    total += i\n}");
    assert_eq!(printed(&mut repl, "total"), "6\n");
}

#[test]
fn a_rejected_entry_leaves_the_session_alone() {
    let mut repl = Repl::new();
    printed(&mut repl, "let n = 1");
    let report = rejected(&mut repl, "nope");
    assert!(report.contains("unknown-name"), "{report}");
    assert_eq!(printed(&mut repl, "n"), "1\n");
}

#[test]
fn a_return_would_end_a_session_that_keeps_going() {
    let mut repl = Repl::new();
    printed(&mut repl, "let n = 1");
    for entry in [
        "return",
        "return 5",
        "for i in 0..2 {\n    return\n}",
        "if { return } {}",
        "while ({ return }) {}",
        "assert { return }",
        "print({ return })",
        "let x = [{ return }]",
        "let x = \"{return 1}\"",
    ] {
        let report = rejected(&mut repl, entry);
        assert!(
            report.contains("would end the session"),
            "{entry}: {report}"
        );
    }
    printed(&mut repl, "let f = fn() -> Int { return 3 }");
    assert_eq!(printed(&mut repl, "f()"), "3\n");
    assert_eq!(printed(&mut repl, "n"), "1\n");
}

#[test]
fn a_spawned_return_finishes_its_task_and_an_outer_return_still_ends_the_session() {
    let mut repl = Repl::new();
    printed(&mut repl, "let n = 1");
    assert_eq!(
        printed(
            &mut repl,
            "scope {\n    let task = spawn { return 3 }\n    task.join()\n}",
        ),
        "3\n"
    );
    assert_eq!(
        printed(
            &mut repl,
            "scope {\n    let _ = spawn { return 5 }\n    9\n}",
        ),
        "9\n"
    );
    let report = rejected(
        &mut repl,
        "scope {\n    let task = spawn { return 3 }\n    return task.join()\n}",
    );
    assert!(report.contains("would end the session"), "{report}");
    assert_eq!(printed(&mut repl, "n"), "1\n");
}

#[test]
fn a_failed_spawned_task_rolls_back_the_entry_and_the_session_can_continue() {
    let mut repl = Repl::new();
    printed(&mut repl, "var total = 7");
    printed(
        &mut repl,
        "fn fail_task() -> Int { panic(\"child failed\") }",
    );
    let report = panicked(
        &mut repl,
        "scope {\n    total = 8\n    let task = spawn fail_task()\n    let _ = task.join()\n}",
    );
    assert!(report.contains("child failed"), "{report}");
    assert_eq!(printed(&mut repl, "total"), "7\n");
    assert_eq!(
        printed(
            &mut repl,
            "scope {\n    let task = spawn { return 4 }\n    task.join()\n}",
        ),
        "4\n"
    );
}

#[test]
fn return_discovery_fits_an_ordinary_stack_and_respects_body_boundaries() {
    std::thread::spawn(|| {
        use crate::ast::{Block, Expr, ExprId, ExprKind, Item};
        use crate::span::Span;

        let source = project::analyze_source("main", "main.wzi", "fn main() {}".into()).unwrap();
        let mut module = source.ast().clone();
        let leaf = ExprId(module.exprs.len() as u32);
        module.exprs.push(Expr {
            kind: ExprKind::Return(None),
            span: Span::new(0, 0),
        });
        let mut body = leaf;
        for _ in 0..20_000 {
            let next = ExprId(module.exprs.len() as u32);
            module.exprs.push(Expr {
                kind: ExprKind::Block(Block {
                    statements: Vec::new(),
                    tail: Some(body),
                }),
                span: Span::new(0, 0),
            });
            body = next;
        }
        let Item::Fn(main) = &mut module.items[0] else {
            panic!("main function")
        };
        main.body = body;
        assert!(returns_from_main(&module));
        module.exprs[leaf.0 as usize].kind = ExprKind::Int(crate::numeric::Exact::from_i64(0));
        assert!(!returns_from_main(&module));

        for source in [
            "fn helper() { return }\nfn main() {}",
            "fn main() { let f = fn() { return } }",
        ] {
            assert!(!returns_from_main(
                project::analyze_source("main", "main.wzi", source.into())
                    .unwrap()
                    .ast()
            ));
        }
    })
    .join()
    .expect("return discovery uses a heap worklist");
}

#[test]
fn a_panicking_entry_rolls_the_session_back() {
    let mut repl = Repl::new();
    printed(&mut repl, "var total = 7");
    match repl.feed("1 / 0").unwrap() {
        Answer::Panicked(report) => assert!(report.contains("division by zero"), "{report}"),
        _ => panic!("expected a panic"),
    }
    assert_eq!(printed(&mut repl, "total"), "7\n");
}

#[test]
fn guest_stderr_reaches_the_session_in_the_order_it_was_written() {
    let mut repl = Repl::new();
    printed(&mut repl, "import std.io");
    assert_eq!(
        printed(
            &mut repl,
            "print(\"first\")\nio.eprint(\"second\")\nprint(\"third\")"
        ),
        "first\nsecondthird\n"
    );
    let report = panicked(
        &mut repl,
        "if true {\n    io.eprint(\"before\")\n    panic(\"stop\")\n}",
    );
    assert!(report.starts_with("before"), "{report}");
    assert!(report.contains("stop"), "{report}");
}

#[test]
fn a_failed_sort_by_key_leaves_the_list_in_its_original_order() {
    let mut repl = Repl::new();
    printed(&mut repl, "var values = [3, 1, 2]");
    let report = panicked(
        &mut repl,
        "values.sort_by_key(fn(value) { if value == 1 { panic(\"stop\") } else { value } })",
    );
    assert!(report.contains("stop"), "{report}");
    assert_eq!(printed(&mut repl, "values"), "[3, 1, 2]\n");
}

#[test]
fn an_interface_and_a_conformance_entry_join_the_session() {
    let mut repl = Repl::new();
    printed(&mut repl, "struct Point {\n    x: Int\n}");
    printed(&mut repl, "let p = Point(x: 1)");
    printed(
        &mut repl,
        "interface Measure {\n    fn measure(value: Self) -> Int\n}",
    );
    printed(
        &mut repl,
        "conform Point to Measure {\n    fn measure(point: Point) -> Int {\n        point.x * 10\n    }\n}",
    );
    let source = repl.source().unwrap();
    assert!(source.contains("interface Measure"), "{source}");
    assert!(source.contains("conform Point to Measure"), "{source}");
    assert_eq!(printed(&mut repl, "p.measure()"), "10\n");
}

#[test]
fn a_diagnostic_is_the_compilers_own_words() {
    let mut repl = Repl::new();
    let report = rejected(&mut repl, "\"a\" + 1");
    assert!(report.contains("no-string-plus"), "{report}");
}

#[test]
fn a_session_is_a_file_you_could_have_written() {
    let mut repl = Repl::new();
    printed(&mut repl, "fn twice(x: Int) -> Int {\n    x * 2\n}");
    printed(&mut repl, "let n = 21");
    printed(&mut repl, "twice(n)");
    let source = repl.source().unwrap();
    assert!(source.contains("fn twice(x: Int) -> Int"));
    assert!(source.contains("let n = 21"));
    assert!(source.contains("fn main()"));
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("s", "s.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
}

#[test]
fn a_block_takes_as_many_lines_as_it_takes() {
    assert!(incomplete("for i in 1..=3 {").unwrap());
    assert!(incomplete("fn f() {\n    1").unwrap());
    assert!(!incomplete("fn f() {\n    1\n}").unwrap());
    assert!(!incomplete("let n = 1").unwrap());
    assert!(!incomplete("print(\"{n}\")").unwrap());
    assert!(incomplete("let text = \"\"\"").unwrap());
    assert!(incomplete("let text = \"\"\"\nbody").unwrap());
    assert!(!incomplete("let text = \"\"\"\nbody\n\"\"\"").unwrap());
}

#[test]
fn a_value_with_no_text_form_is_still_bound() {
    let mut repl = Repl::new();
    printed(&mut repl, "let f = fn(x: Int) -> Int { x }");
    // A closure has no `Show`, so nothing prints, but the binding stays.
    assert_eq!(printed(&mut repl, "f(41) + 1"), "42\n");
}

#[test]
fn a_name_written_again_takes_over() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1");
    assert_eq!(printed(&mut repl, "x"), "1\n");
    printed(&mut repl, "let x = 2");
    assert_eq!(printed(&mut repl, "x"), "2\n");
    printed(&mut repl, "let x = \"third\"");
    assert_eq!(printed(&mut repl, "x"), "third\n");
}

#[test]
fn a_declaration_written_again_takes_over_too() {
    let mut repl = Repl::new();
    printed(&mut repl, "fn f() -> Int {\n    1\n}");
    assert_eq!(printed(&mut repl, "f()"), "1\n");
    printed(&mut repl, "fn f() -> Int {\n    2\n}");
    assert_eq!(printed(&mut repl, "f()"), "2\n");

    printed(&mut repl, "struct P {\n    a: Int\n}");
    printed(&mut repl, "let p = P(a: 1)");
    printed(&mut repl, "struct P {\n    a: String\n}");
    printed(&mut repl, "let p = P(a: \"hi\")");
    assert_eq!(printed(&mut repl, "p.a"), "hi\n");
}

#[test]
fn what_held_the_name_keeps_its_value() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1");
    assert_eq!(printed(&mut repl, "print(\"first {x}\")"), "first 1\n");
    printed(&mut repl, "let x = 2");
    assert_eq!(printed(&mut repl, "x"), "2\n");

    let source = repl.source().unwrap();
    assert!(source.contains("let x1 = 1"), "{source}");
    assert!(source.contains("print(\"first {x1}\")"), "{source}");
    assert!(source.contains("let x = 2"), "{source}");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("s", "s.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
}

#[test]
fn a_failed_entry_gives_back_the_name_it_took() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1");
    let report = panicked(&mut repl, "let x = 1 / 0");
    assert!(report.contains("division by zero"), "{report}");
    assert_eq!(printed(&mut repl, "x"), "1\n");
    assert!(repl.source().unwrap().contains("let x = 1\n"));

    let mut limited = Repl::new();
    printed(&mut limited, "let x = 1");
    limited.profile = ExecutionOptions { max_call_depth: 0 }.validate().unwrap();
    let report = panicked(&mut limited, "let x = 2");
    assert!(report.contains("guest-call-depth"), "{report}");
    limited.profile = ExecutionProfile::default();
    assert_eq!(printed(&mut limited, "x"), "1\n");
}

#[test]
fn a_name_written_again_reads_what_held_it() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1");
    printed(&mut repl, "let x = x + 1");
    assert_eq!(printed(&mut repl, "x"), "2\n");
    let source = repl.source().unwrap();
    assert!(source.contains("let x1 = 1"), "{source}");
    assert!(source.contains("let x = x1 + 1"), "{source}");

    let report = rejected(&mut repl, "let x = x + nowhere");
    assert!(report.contains("unknown-name"), "{report}");
    let report = panicked(&mut repl, "let x = x / 0");
    assert!(report.contains("division by zero"), "{report}");
    assert_eq!(printed(&mut repl, "x"), "2\n");
    assert!(repl.source().unwrap().contains("let x = x1 + 1\n"));

    assert_eq!(printed(&mut repl, "let x = x + 1\nprint(\"{x}\")"), "3\n");
    assert!(repl.source().unwrap().contains("print(\"{x}\")"));
    printed(&mut repl, "let y = 10");
    printed(&mut repl, "let (x, y) = (y, x)");
    assert_eq!(printed(&mut repl, "x"), "10\n");
    assert_eq!(printed(&mut repl, "y"), "3\n");
}

#[test]
fn a_duplicate_within_one_entry_is_refused_as_check_refuses_it() {
    let mut repl = Repl::new();
    for entry in [
        "if true {\n    let a = 1\n    let a = a + 1\n    print(\"{a}\")\n}",
        "let (a, a) = (1, 2)",
        "let f = fn(a: Int, a: Int) -> Int { a }",
    ] {
        let Answer::Rejected(report) = repl.feed(entry).unwrap() else {
            panic!("`{entry}` must be refused");
        };
        assert_eq!(report.code, Some("duplicate-binding"), "{report}");
    }

    printed(&mut repl, "let a = 1");
    let report = rejected(&mut repl, "let (a, a) = (2, 3)");
    assert!(report.contains("duplicate-binding"), "{report}");
    assert_eq!(printed(&mut repl, "a"), "1\n");
    assert!(!repl.source().unwrap().contains("a1"));
}

#[test]
fn a_function_takes_the_name_from_the_local_and_not_from_a_member() {
    let mut repl = Repl::new();
    printed(&mut repl, "struct P {\n    y: Int\n}");
    printed(&mut repl, "let p = P(y: 2)");
    printed(&mut repl, "let y = p.y");
    printed(&mut repl, "fn y() -> Int { 7 }");
    assert_eq!(printed(&mut repl, "y()"), "7\n");
    assert_eq!(printed(&mut repl, "y1"), "2\n");
    assert!(repl.source().unwrap().contains("let y1 = p.y"));

    printed(&mut repl, "let xs = [1, 2]");
    printed(&mut repl, "let len = xs.len()");
    printed(&mut repl, "fn len() -> Int { 7 }");
    assert_eq!(printed(&mut repl, "len()"), "7\n");
    assert!(repl.source().unwrap().contains("let len1 = xs.len()"));
}

#[test]
fn taking_a_name_moves_the_binding_and_nothing_spelled_like_it() {
    let mut repl = Repl::new();
    printed(&mut repl, "struct P {\n    x: Int\n}");
    printed(&mut repl, "fn labeled(x: Int) -> Int { x }");
    printed(&mut repl, "let p = P(x: 1)");
    printed(&mut repl, "let x = 9");
    printed(&mut repl, "let q = P(x)");
    printed(&mut repl, "let n = labeled(x: x)");
    printed(&mut repl, "if true {\n    let x = 2\n    print(\"{x}\")\n}");
    printed(&mut repl, "let x = p.x");
    assert_eq!(printed(&mut repl, "p.x"), "1\n");
    assert_eq!(printed(&mut repl, "q.x"), "9\n");
    assert_eq!(printed(&mut repl, "x"), "1\n");
    let source = repl.source().unwrap();
    for kept in [
        "    x: Int\n",
        "fn labeled(x: Int) -> Int",
        "let x1 = 9",
        "let q = P(x: x1)",
        "let n = labeled(x: x1)",
        "    let x = 2\n",
        "print(\"{x}\")",
        "let x = p.x",
    ] {
        assert!(source.contains(kept), "{kept}\n{source}");
    }
}

#[test]
fn a_function_takes_the_name_from_a_local() {
    let mut repl = Repl::new();
    printed(&mut repl, "let y = 1");
    printed(&mut repl, "print(\"{y}\")");
    let report = rejected(&mut repl, "fn y() -> Int { nowhere }");
    assert!(report.contains("unknown-name"), "{report}");
    assert_eq!(printed(&mut repl, "y"), "1\n");

    printed(&mut repl, "fn y() -> Int { 7 }");
    assert_eq!(printed(&mut repl, "y()"), "7\n");
    let source = repl.source().unwrap();
    assert!(source.contains("let y1 = 1"), "{source}");
    assert!(source.contains("{y1}"), "{source}");
    assert_eq!(printed(&mut repl, "y1"), "1\n");

    printed(
        &mut repl,
        "if true {\n    let inner = 1\n    print(\"{inner}\")\n}",
    );
    printed(&mut repl, "fn inner() -> Int { 3 }");
    assert_eq!(printed(&mut repl, "inner()"), "3\n");
    assert!(repl.source().unwrap().contains("let inner = 1"));
}

#[test]
fn a_shown_value_leaves_a_binding_of_the_generated_name_alone() {
    let mut repl = Repl::new();
    printed(&mut repl, "let _result1 = 5");
    assert_eq!(printed(&mut repl, "1 + 1"), "2\n");
    assert_eq!(printed(&mut repl, "_result1"), "5\n");

    let mut after_panic = Repl::new();
    let report = panicked(&mut after_panic, "1 / 0");
    assert!(report.contains("division by zero"), "{report}");
    assert_eq!(printed(&mut after_panic, "2 + 2"), "4\n");
    let source = after_panic.source().unwrap();
    assert!(source.contains("let _result1 = 2 + 2"), "{source}");
}

#[test]
fn taking_a_name_over_does_not_reach_into_a_string() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1");
    printed(&mut repl, "print(\"the letter x is {x}\")");
    printed(&mut repl, "let x = 2");
    let source = repl.source().unwrap();
    assert!(source.contains("\"the letter x is {x1}\""), "{source}");
}

#[test]
fn an_entry_that_is_wrong_for_another_reason_is_still_refused() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1");
    let report = rejected(&mut repl, "let x = nowhere()");
    assert!(report.contains("unknown-name"), "{report}");
    assert_eq!(printed(&mut repl, "x"), "1\n");
}

#[test]
fn an_entry_ends_where_the_language_says_a_line_does() {
    assert!(incomplete("for i in 1..=3 {").unwrap());
    assert!(!incomplete("let n = 1").unwrap());
    assert!(incomplete("let x = 1 +").unwrap());
    assert!(incomplete("let xs = [").unwrap());
    assert!(incomplete("let x =").unwrap());
    assert!(incomplete("f(a,").unwrap());
    assert!(incomplete("let x = value.").unwrap());
    assert!(incomplete("let x = value?.").unwrap());
    assert!(incomplete("fn f()").unwrap());
    assert!(incomplete("interface Describe").unwrap());
    assert!(incomplete("conform Point to Describe").unwrap());
    assert!(incomplete("fn f()\n    -> Int").unwrap());
    assert!(!incomplete("fn f() -> Int {\n    1\n}").unwrap());
    assert!(
        !incomplete("interface Describe {\n    fn describe(value: Self) -> String\n}").unwrap()
    );
    assert!(incomplete("struct P {").unwrap());
    assert!(!incomplete("print(\"{n}\")").unwrap());
}

#[test]
fn a_wrapped_line_is_read_to_its_end() {
    let mut repl = Repl::new();
    printed(&mut repl, "let x = 1 +\n    2");
    assert_eq!(printed(&mut repl, "x"), "3\n");
    printed(
        &mut repl,
        "let text = \" hello \".\n    trim().\n    to_upper()",
    );
    assert_eq!(printed(&mut repl, "text"), "HELLO\n");
    printed(&mut repl, "fn f()\n    -> Int\n{\n    2\n}");
    assert_eq!(printed(&mut repl, "f()"), "2\n");
}

#[test]
fn a_leading_chain_cannot_rewrite_an_entry_that_ran() {
    let mut repl = Repl::new();
    printed(&mut repl, "let s = \"hello\"");
    printed(&mut repl, "let t = s");
    let report = rejected(&mut repl, "    .to_upper()");
    assert!(
        report.contains("end the previous line with the operator"),
        "{report}"
    );
    assert_eq!(printed(&mut repl, "t"), "hello\n");
    assert!(
        repl.source().unwrap().contains("let t = s\n"),
        "{}",
        repl.source().unwrap()
    );

    // A flush `-` is negation ([ADR-0096]), so it opens an entry.
    let mut numbers = Repl::new();
    printed(&mut numbers, "let n = 5");
    assert!(rejected(&mut numbers, "    && true").contains("continues the entry before it"));
    assert_eq!(printed(&mut numbers, "-n"), "-5\n");
}

#[test]
fn a_generic_closure_keeps_both_plans_across_entries() {
    let mut repl = Repl::new();
    let feed = |repl: &mut Repl, lines: &[&str]| {
        repl.feed(&lines.join(
            "
",
        ))
        .unwrap()
    };
    let apply = [
        "fn apply<T>(x: T) -> T {",
        "let g = fn(y: T) -> T { y }",
        "g(x)",
        "}",
    ];
    match feed(&mut repl, &apply) {
        Answer::Quiet => {}
        Answer::Rejected(report) => panic!("{}", report.text),
        _ => panic!("a declaration answers nothing"),
    }
    let printed = |answer: Answer| match answer {
        Answer::Printed(text) => text,
        Answer::Rejected(report) => panic!("{}", report.text),
        Answer::Panicked(text) => panic!("{text}"),
        Answer::Quiet => panic!("nothing printed"),
    };
    assert_eq!(printed(feed(&mut repl, &["print(\"{apply(1)}\")"])), "1\n");
    assert!(matches!(feed(&mut repl, &["let b = 2"]), Answer::Quiet));
    assert_eq!(printed(feed(&mut repl, &["print(\"{apply(b)}\")"])), "2\n");
    let redefined = [
        "fn apply<T>(x: T) -> T {",
        "let h = fn(y: T) -> T { y }",
        "h(x)",
        "}",
    ];
    match feed(&mut repl, &redefined) {
        Answer::Rejected(report) => panic!("{}", report.text),
        Answer::Panicked(text) => panic!("{text}"),
        Answer::Quiet | Answer::Printed(_) => {}
    }
    assert_eq!(printed(feed(&mut repl, &["print(\"{b}\")"])), "2\n");
}

#[test]
fn a_function_taking_a_local_name_stops_cleanly_inside_the_renaming_analysis() {
    let entry = "fn y() -> Int { 7 }";
    let db = RootDatabase::default();
    let mut repl = Repl::new();
    printed(&mut repl, "let y = 1");
    let (items, statements, clause) = (
        repl.items.clone(),
        repl.statements.clone(),
        repl.clause.clone(),
    );

    let probe = CompilerRequest::new(CompilerProfile::default());
    repl.items.push(entry.to_string());
    let Ok(built) = repl.compile(&probe, &db) else {
        panic!("the entry builds before it takes the name");
    };
    let held = locals_holding_new_functions(&probe, &built, &items).unwrap();
    assert_eq!(held.len(), 1);
    let fresh: Vec<String> = held
        .iter()
        .map(|(_, name)| repl.fresh_name(name, &probe, &db).unwrap())
        .collect();
    let before = probe.usage().work;
    let session = session_of(&repl.items, &repl.statements, &built.clause, &probe).unwrap();
    let after = probe.usage().work;
    drop((session, fresh, built));
    repl.items.truncate(items.len());

    let stopped = CompilerRequest::new(
        CompilerLimits {
            work: before + (after - before) / 2,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = repl
        .feed_with_request(entry, &stopped, &RootDatabase::default())
        .expect_err("the renaming analysis exceeds its work");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(stopped.try_publish(), Err(error));
    assert_eq!(
        (&repl.items, &repl.statements, &repl.clause),
        (&items, &statements, &clause)
    );

    printed(&mut repl, entry);
    assert_eq!(printed(&mut repl, "y()"), "7\n");
    assert_eq!(printed(&mut repl, "y1"), "1\n");
}

#[test]
fn a_refused_rename_retires_its_fresh_names_at_an_exact_boundary() {
    let items: Vec<String> = Vec::new();
    let statements = ["let x = 1".to_string()];
    let refused = |request: &CompilerRequest, cancel: bool| {
        let session = session_of(&items, &statements, "", request)?;
        let fresh = request.copy_text("x1")?;
        if cancel {
            assert!(request.cancel_handle().cancel());
        }
        renamed_by(
            request,
            &session,
            vec![(0, fresh)],
            (&items, &statements),
            "",
        )
        .map(|renamed| renamed.is_none())
    };

    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(refused(&measured, false), Ok(true));
    let complete = measured.usage();
    measured.try_publish().unwrap();

    let unretired = CompilerRequest::new(CompilerProfile::default());
    let session = session_of(&items, &statements, "", &unretired).unwrap();
    let fresh = unretired.copy_text("x1").unwrap();
    let Err(RenameError::Rejected(failure)) =
        session.rename_declarations_with_request(&unretired, &[(0, fresh)])
    else {
        panic!("the `fn` of the generated `main` cannot be renamed");
    };
    failure.retire_with_request(&unretired).unwrap();
    assert_eq!(complete.work, unretired.usage().work + 1);

    let exact = CompilerRequest::new(exact_profile(complete));
    assert_eq!(refused(&exact, false), Ok(true));
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
        work: complete.work - 1,
        ..complete
    }));
    let error = refused(&one_under, false).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(refused(&cancelled, true), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn an_entry_is_charged_only_for_the_answer_it_gives() {
    let limited = |diagnostics, answer_bytes| {
        CompilerRequest::new(
            CompilerLimits {
                diagnostics,
                answer_bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    };
    let unlimited = CompilerLimits::V1.answer_bytes;
    let mut repl = Repl::new();
    for (entry, diagnostics, answer_bytes, shown) in [
        ("print(\"hi\")", 0, unlimited, "hi\n"),
        ("1", 0, unlimited, "1\n"),
        ("1", 0, 1, "1\n"),
        ("let x = 1", 0, unlimited, ""),
        ("let x = 2", 0, unlimited, ""),
        ("print(\"{x}\")", 0, unlimited, "2\n"),
    ] {
        let request = limited(diagnostics, answer_bytes);
        match repl.feed_with_request(entry, &request, &RootDatabase::default()) {
            Ok(Answer::Printed(text)) => assert_eq!(text, shown, "{entry}"),
            Ok(Answer::Quiet) => assert_eq!("", shown, "{entry}"),
            Ok(Answer::Rejected(report)) => panic!("{entry}: {}", report.text),
            other => panic!("{entry}: {other:?}"),
        }
    }
    // A committed checker transaction keeps the receiver's mismatch; the answer shows it and the unknown method.
    let request = limited(2, unlimited);
    match repl.feed_with_request("(1 + \"a\").len()", &request, &RootDatabase::default()) {
        Ok(Answer::Rejected(report)) => assert_eq!(report.diagnostics, 2, "{}", report.text),
        other => panic!("{other:?}"),
    }
    assert_eq!(request.usage().diagnostics, 2);
    assert!(matches!(
        repl.feed_with_request(
            "missing()",
            &limited(0, unlimited),
            &RootDatabase::default()
        ),
        Err(CompilerError::BudgetExceeded {
            field: crate::compiler_control::LimitField::Diagnostics,
            ..
        })
    ));
}
