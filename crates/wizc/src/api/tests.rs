use super::*;

use crate::check::types::StructId;
use crate::check::types::Ty;
use crate::compiler_control::CompilerUsage;
use crate::compiler_control::materialize::reserve_vec;

use super::member_access::{finish_member_access, member_access_with_request};

/// Every struct a type mentions, outermost first.
fn referenced_types(ty: &Ty) -> Vec<StructId> {
    let mut structs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Struct(id, args) => {
                if seen.insert(id.0) {
                    structs.push(*id);
                }
                pending.extend(args.iter().rev());
            }
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => pending.push(inner),
            Ty::Map(key, value) => {
                pending.push(value);
                pending.push(key);
            }
            Ty::Tuple(items) | Ty::Enum(_, items) => {
                pending.extend(items.iter().rev());
            }
            Ty::Fn(params, return_type, _) => {
                pending.push(return_type);
                pending.extend(params.iter().rev());
            }
            Ty::Error
            | Ty::Never
            | Ty::Int
            | Ty::Float
            | Ty::Fixed(_)
            | Ty::Raw(_)
            | Ty::Bool
            | Ty::Str
            | Ty::Bytes
            | Ty::Param(_)
            | Ty::Var(_) => {}
        }
    }
    structs
}

fn collect_probe_modules(
    request: &CompilerRequest,
    originals: &[ModuleData],
    selected: usize,
    probed: String,
    mut analyze: impl FnMut(&ModuleData, String) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    project::admit_module_data_collection_owner(request)?;
    let meter = request.control();
    let mut modules = Vec::new();
    let mut capacity = 0;
    reserve_vec(meter, &mut modules, &mut capacity, originals.len())?;
    let mut probed = Some(probed);
    for (index, module) in originals.iter().enumerate() {
        meter.work(1)?;
        let source = if index == selected {
            probed
                .take()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?
        } else {
            copy_prepaid_text(meter, &module.source)?
        };
        project::admit_module_data_owner(request)?;
        let module = analyze(module, source)?;
        meter.work(1)?;
        modules.push(module);
    }
    Ok(modules)
}

fn probe_session() -> Session {
    let module = project::analyze_source("main", "main.wzi", String::new()).unwrap();
    Session::from_modules(vec![module], 0).unwrap()
}

fn exact_limits(usage: CompilerUsage) -> crate::compiler_control::CompilerLimits {
    crate::compiler_control::CompilerLimits {
        source_bytes: usage.operation_source_bytes,
        operation_source_bytes: usage.operation_source_bytes,
        modules: crate::compiler_control::CompilerLimits::V1.modules,
        import_edges: crate::compiler_control::CompilerLimits::V1.import_edges,
        program_targets: usage.program_targets,
        work: usage.work,
        storage: usage.storage,
        diagnostics: usage.diagnostics,
        answer_bytes: usage.answer_bytes,
    }
}

fn cancel_second_probe_analysis(
    request: &CompilerRequest,
    role: &AnalysisRole,
    originals: &[ModuleData],
    calls: &std::cell::Cell<usize>,
    second_entry_work: &std::cell::Cell<u64>,
) -> Result<Vec<ModuleData>, CompilerError> {
    let db = RootDatabase::default();
    collect_probe_modules(
        request,
        originals,
        originals.len() - 1,
        String::new(),
        |module, source| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                second_entry_work.set(request.usage().work);
                assert!(request.cancel_handle().cancel());
                return Err(request.poll().unwrap_err());
            }
            project::reanalyze_source(
                request,
                &db,
                role,
                module,
                &module.name,
                &module.path,
                &source,
            )
        },
    )
}

#[test]
fn ordinary_format_publishes_diagnostics_and_preserves_compiler_failures() {
    let module = project::analyze_source("main", "main.wzi", "fn main() {".into()).unwrap();
    let session = Session::from_modules(vec![module], 0).unwrap();

    let request = CompilerRequest::new(CompilerProfile::default());
    let formatted = session.format_with_request(&request, "main.wzi");
    assert!(matches!(
        &formatted,
        Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
    ));
    assert!(matches!(
        publish_format_result(&request, formatted),
        Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
    ));
    assert_eq!(
        request.try_publish(),
        Err(CompilerError::Invalidated),
        "the recoverable diagnostic result must publish its request"
    );
    assert!(matches!(
        session.format("main.wzi"),
        Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
    ));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let formatted = session.format_with_request(&cancelled, "main.wzi");
    assert!(matches!(
        &formatted,
        Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
    ));
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        publish_format_result(&cancelled, formatted),
        Err(crate::fmt::FormatError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let refused = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: 0,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = publish_format_result(&refused, session.format_with_request(&refused, "main.wzi"))
        .unwrap_err();
    let crate::fmt::FormatError::Compiler(error) = error else {
        panic!("formatting did not preserve the compiler refusal");
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.try_publish(), Err(error));
}

#[test]
fn temporary_source_input_owners_have_exact_and_abnormal_boundaries() {
    const PATH: &str = "main.wzi";
    const SOURCE: &str = "value.member";

    let measured = CompilerRequest::new(CompilerProfile::default());
    let (path, source) = copy_prepaid_source_inputs(measured.control(), PATH, SOURCE).unwrap();
    let construction_usage = measured.usage();
    retire_owned_text(measured.control(), path).unwrap();
    retire_owned_text(measured.control(), source).unwrap();
    let total_usage = measured.usage();
    assert_eq!(total_usage.work, construction_usage.work + 2);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(total_usage).validate().unwrap());
    let (path, source) = copy_prepaid_source_inputs(exact.control(), PATH, SOURCE).unwrap();
    assert_eq!(exact.usage(), construction_usage);
    retire_owned_text(exact.control(), path).unwrap();
    retire_owned_text(exact.control(), source).unwrap();
    assert_eq!(exact.usage(), total_usage);
    exact.try_publish().unwrap();

    let cancelled = CompilerRequest::new(exact_limits(construction_usage).validate().unwrap());
    let inputs = copy_prepaid_source_inputs(cancelled.control(), PATH, SOURCE).unwrap();
    assert!(cancelled.cancel_handle().cancel());
    drop(inputs);
    assert_eq!(cancelled.usage(), construction_usage);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: construction_usage.work - 1,
            ..exact_limits(construction_usage)
        }
        .validate()
        .unwrap(),
    );
    let error = copy_prepaid_source_inputs(one_under.control(), PATH, SOURCE).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        one_under.usage().work,
        u64::try_from(PATH.len()).unwrap() + 1
    );
    assert_eq!(one_under.try_publish(), Err(error));

    let already_cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(already_cancelled.cancel_handle().cancel());
    let error = copy_prepaid_source_inputs(already_cancelled.control(), PATH, SOURCE).unwrap_err();
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(already_cancelled.usage(), CompilerUsage::default());
    assert_eq!(already_cancelled.try_publish(), Err(error));
}

#[test]
fn member_access_owners_have_exact_and_abnormal_boundaries() {
    const HEAD: &str = "module.item.";
    let lexed = crate::syntax::lex(HEAD).unwrap();

    let recoverable = CompilerRequest::new(CompilerProfile::default());
    let access = member_access_with_request(&recoverable, HEAD, &lexed)
        .unwrap()
        .unwrap();
    let qualifier = access.qualifier.as_ref().unwrap();
    assert_eq!(qualifier.name, "item");
    assert_eq!(
        qualifier.module.as_ref().map(|(module, _)| module.as_str()),
        Some("module")
    );
    let construction = recoverable.usage();
    let result: Result<(), CompilerError> = finish_member_access(
        recoverable.control(),
        access,
        Err(CompilerError::Invalidated),
    );
    assert_eq!(result, Err(CompilerError::Invalidated));
    assert!(recoverable.usage().work > construction.work);
    recoverable.try_publish().unwrap();

    let cancelled = CompilerRequest::new(exact_limits(construction).validate().unwrap());
    let access = member_access_with_request(&cancelled, HEAD, &lexed)
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.usage(), construction);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        finish_member_access(cancelled.control(), access, Ok(())),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), construction);

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: construction.work - 1,
            ..exact_limits(construction)
        }
        .validate()
        .unwrap(),
    );
    let error = member_access_with_request(&one_under, HEAD, &lexed)
        .err()
        .expect("one unit below member access construction");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn inserted_probe_owners_have_an_exact_success_bill() {
    let session = probe_session();
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        session.with_inserted(&measured, "main.wzi", 0, " ", |_, _, _| Ok(Some(7))),
        Ok(Some(7))
    );
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let session = probe_session();
    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    assert_eq!(
        session.with_inserted(&exact, "main.wzi", 0, " ", |_, _, _| Ok(Some(7))),
        Ok(Some(7))
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
}

#[test]
fn inserted_source_retirement_precedes_role_refusal_and_cancellation() {
    let session = probe_session();
    let index = session.index_of("main.wzi").unwrap().unwrap();

    let empty = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        materialize_probe_source(empty.control(), "", 0, ""),
        Ok(String::new())
    );
    assert_eq!(empty.usage(), CompilerUsage::default());
    empty.try_publish().unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    let probed = materialize_probe_source(measured.control(), "", 0, "x").unwrap();
    let string_usage = measured.usage();
    assert_eq!(string_usage.work, 2);
    assert_eq!(string_usage.storage, 4);
    let usage = measured.usage();
    assert_eq!(usage, string_usage);
    retire_owned_text(measured.control(), probed).unwrap();
    assert_eq!(
        measured.usage(),
        CompilerUsage {
            work: 3,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let probed = materialize_probe_source(exact.control(), "", 0, "x").unwrap();
    let error = session
        .speculation_role_with_request(&exact, index, 0, "x")
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    drop(probed);
    assert_eq!(exact.usage(), usage);
    assert_eq!(exact.try_publish(), Err(error));

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: string_usage.work - 1,
            storage: string_usage.storage,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = materialize_probe_source(one_under.control(), "", 0, "x").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage(), CompilerUsage::default());
    assert_eq!(one_under.try_publish(), Err(error));

    let storage_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: string_usage.work,
            storage: string_usage.storage - 1,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = materialize_probe_source(storage_under.control(), "", 0, "x").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(storage_under.usage(), CompilerUsage::default());
    assert_eq!(storage_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let probed = materialize_probe_source(cancelled.control(), "", 0, "x").unwrap();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        session.speculation_role_with_request(&cancelled, index, 0, "x"),
        Err(CompilerError::Cancelled)
    );
    drop(probed);
    assert_eq!(cancelled.usage(), usage);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn inserted_module_owners_precede_analyzer_cancellation_and_refusal() {
    let originals = [
        project::analyze_source("a", "a.wzi", "fn a() {}\n".into()).unwrap(),
        project::analyze_source("b", "b.wzi", "fn b() {}\n".into()).unwrap(),
        project::analyze_source("c", "c.wzi", String::new()).unwrap(),
    ];
    let role = AnalysisRole {
        root: Arc::from("probe"),
        purpose: AnalysisPurpose::Check,
    };
    let measured = CompilerRequest::new(CompilerProfile::default());
    let calls = std::cell::Cell::new(0);
    let boundary = std::cell::Cell::new(0);
    assert!(matches!(
        cancel_second_probe_analysis(&measured, &role, &originals, &calls, &boundary),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(calls.get(), 2);
    let boundary = boundary.get();
    assert_eq!(measured.usage().work, boundary);
    assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

    let exact = CompilerRequest::new(exact_limits(measured.usage()).validate().unwrap());
    let calls = std::cell::Cell::new(0);
    let exact_boundary = std::cell::Cell::new(0);
    assert!(matches!(
        cancel_second_probe_analysis(&exact, &role, &originals, &calls, &exact_boundary),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(calls.get(), 2);
    assert_eq!(exact_boundary.get(), boundary);
    assert_eq!(exact.usage(), measured.usage());
    assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: boundary - 1,
            ..exact_limits(measured.usage())
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let refused_boundary = std::cell::Cell::new(0);
    let Err(error) =
        cancel_second_probe_analysis(&one_under, &role, &originals, &calls, &refused_boundary)
    else {
        panic!("second probe module did not require its retirement permit")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(calls.get(), 1);
    assert_eq!(refused_boundary.get(), 0);
    assert_eq!(
        one_under.usage().work,
        boundary - project::MODULE_DATA_RETIREMENT_WORK
    );
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn ordinary_queries_do_not_apply_the_v1_profile() {
    let value = publish_unbounded(|request| {
        request
            .control()
            .charge_work(crate::compiler_control::CompilerLimits::V1.work + 1)?;
        Ok(7)
    });
    assert_eq!(value, Ok(7));
}

#[test]
fn ordinary_queries_propagate_work_and_publication_refusal() {
    assert_eq!(
        publish_unbounded::<()>(|request| { Err(request.fail(CompilerError::AllocationFailed)) }),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(
        publish_unbounded(|request| {
            assert!(request.cancel_handle().cancel());
            Ok(7)
        }),
        Err(CompilerError::Cancelled)
    );
}

#[test]
fn ordinary_queries_do_not_intercept_panics() {
    let panic = std::panic::catch_unwind(|| {
        let _ = publish_unbounded::<()>(|_| panic!("query panic"));
    });
    assert!(panic.is_err());
}

#[test]
fn deeply_nested_referenced_types_fit_a_small_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let expected = StructId(7);
            let mut ty = Ty::Struct(expected, Vec::new());
            for _ in 0..100_000 {
                ty = Ty::List(Box::new(ty));
            }
            assert_eq!(referenced_types(&ty), vec![expected]);
        })
        .expect("small-stack API worker starts")
        .join()
        .expect("type reference discovery stays off the host stack");
}

#[test]
fn a_module_qualifier_is_exactly_two_segments() {
    let request = CompilerRequest::new(CompilerProfile::default());
    for (head, module) in [
        ("fs.Error.", Some("fs")),
        ("make().fs.Error.", None),
        ("items[0].fs.Stat.", None),
        ("maybe?.fs.Error.", None),
        ("outer.fs.Error.", None),
        ("outer\n    .fs\n    .Error.", None),
    ] {
        let lexed = crate::syntax::lex(head).unwrap();
        let access = member_access_with_request(&request, head, &lexed)
            .unwrap()
            .unwrap();
        let found = access
            .qualifier
            .as_ref()
            .and_then(|qualifier| qualifier.module.as_ref())
            .map(|(module, _)| module.as_str());
        assert_eq!(found, module, "{head}");
        finish_member_access(request.control(), access, Ok(())).unwrap();
    }
}

#[test]
fn a_cold_check_counts_the_diagnostics_its_answer_shows() {
    let indented = |hole: &str| {
        format!("fn main() {{\n    let s = \"\"\"\n        a\n{hole}\n        \"\"\"\n}}\n")
    };
    let rows: [(String, &[&str]); 13] = [
        // The lexer's complaint inside the retracted hole is made, and the answer does not show it.
        (
            "fn f() {\nassert \"{\" == \"{\"\nlet next = 1;\n}\n".to_string(),
            &["no-semicolons", "unparsed-hole"],
        ),
        // An indent complaint is made after its line's hole closed, so it is shown whatever the hole held.
        (
            indented("{1 2$}"),
            &["multiline-string-indent", "unparsed-hole"],
        ),
        (
            indented("{1 2}"),
            &["multiline-string-indent", "unparsed-hole"],
        ),
        // A hole nested in an unparsed one goes with it, wherever the reading failed and however recovery
        // stepped over it.
        (
            "fn main() {\n    let s = \"{\"{\"\\q\"}\" 2}\"\n}\n".to_string(),
            &["unparsed-hole"],
        ),
        (
            "fn main() {\n    let s = \"{\"{/* c */1}\" 2}\"\n}\n".to_string(),
            &["unparsed-hole"],
        ),
        (
            "fn main() {\n    let s = \"{[: \"{\"\\q\"}\"] x}\"\n}\n".to_string(),
            &["unparsed-hole"],
        ),
        (
            "fn main() {\n    let s = \"{ {1 2 \"{\"\\q\"}\"} x}\"\n}\n".to_string(),
            &["unparsed-hole"],
        ),
        // A stray `]` inside the nested hole does not end the outer hole's recovery.
        (
            "fn main() {\n    let s = \"{[: \"{\"\\q\"]}\" ] x}\"\n}\n".to_string(),
            &["unparsed-hole"],
        ),
        // A block inside the hole stops at the hole's close, so the hole is read and keeps its complaints.
        (
            "fn main() {\n    let s = \"{ {; ] } }\"\n}\n".to_string(),
            &["expected", "expected", "no-semicolons", "stray-brace"],
        ),
        // A format spec left open in a nested hole closes only that hole.
        (
            "fn main() {\n    let s = \"{[: \"{x:a\"] }\"\n}\n".to_string(),
            &["map-entry-needs-a-key", "unterminated-format-spec"],
        ),
        // A string where a type belongs is refused whole, so its hole is never read as code.
        (
            "fn main() {\n    let t: \"{a}\" = 1\n    let u = 2\n}\n".to_string(),
            &["expected-type", "unused-binding"],
        ),
        (
            "fn main() {\n    let s = \"{ { let t: \"{a}\" = 1 } }\"\n}\n".to_string(),
            &["expected-type", "unused-binding"],
        ),
        // `[` raises the hole's nesting, so its `}` stays inside and the hole runs to the end: both
        // complaints are made in that one unparsed hole and go with it.
        (
            "fn main() {\n    let s = \"{[: 1} {\"\\q\"}\" + \"{\"x\n}\n".to_string(),
            &["unparsed-hole"],
        ),
    ];
    for (source, expected) in rows {
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = Session::from_buffer_with_request(&request, "main.wzi", &source).unwrap();
        let mut shown: Vec<_> = session
            .view()
            .diagnostics_with_request(&request)
            .unwrap()
            .iter()
            .map(|shown| shown.diagnostic.code)
            .collect();
        shown.sort_unstable();
        assert_eq!(shown, expected, "{source}");
        let shown = shown.len() as u64;
        assert_eq!(request.usage().diagnostics, shown, "{source}");
        // So a cold check under exactly what it shows runs to completion.
        let exact = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                diagnostics: shown,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        Session::from_buffer_with_request(&exact, "main.wzi", &source).unwrap();
        assert_eq!(exact.usage().diagnostics, shown, "{source}");
    }
}

#[test]
fn an_editor_probe_is_charged_no_diagnostics() {
    let limited = || {
        CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                diagnostics: 0,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    };
    let source = "fn answer() -> Int {\n    \n}\n";
    let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let session = Session::from_modules(vec![module], 0).unwrap();
    // The probe writes a hole, which its check reports; the answer is the hole, not that diagnostic.
    let request = limited();
    let offset = source.find("\n}").unwrap() as u32;
    assert!(
        session
            .hole_at_with_request(&request, "main.wzi", offset)
            .unwrap()
            .is_some()
    );
    assert_eq!(request.usage().diagnostics, 0);

    // The head before a member access lexes a `no-semicolons`, cold and then from the session's store.
    let source = "fn main() {\n    let a = 1;\n    a.\n}\n";
    let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let session = Session::from_modules(vec![module], 0).unwrap();
    let offset = (source.find("a.\n").unwrap() + 2) as u32;
    for _ in 0..2 {
        let request = limited();
        session
            .members_with_request(&request, "main.wzi", offset)
            .unwrap();
        assert_eq!(request.usage().diagnostics, 0);
    }

    // An edit's imports are read from a source that is not yet published, and the answer is its imports.
    let request = limited();
    let edited = "import a;\nfn main() {}\n";
    assert_eq!(
        session
            .local_imports_after_edit_with_request(&request, "main.wzi", edited)
            .unwrap(),
        Some(vec!["a".to_string()])
    );
    assert_eq!(request.usage().diagnostics, 0);
}
