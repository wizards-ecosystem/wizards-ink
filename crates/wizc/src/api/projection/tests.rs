use super::*;

use crate::api::retirement::{RetireWithRequest, retire_location};
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project;

const QUERIES: &str = include_str!("../../../tests/fixtures/embedded/programs/queries/nth-01.wzi");
const HOLES: &str = include_str!("../../../tests/fixtures/embedded/programs/holes/session-01.wzi");
const OVERLOADS: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/queries/a_dot_offers_the_overload_that_takes_this_receiver-01.wzi"
);
const HOME_USER: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/queries/members_follow_home_module_shadowing_and_prelude_precedence-01.wzi"
);
const HOME_MODEL: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/queries/members_follow_home_module_shadowing_and_prelude_precedence-02.wzi"
);
const FORWARDS: &str =
    include_str!("../../../tests/fixtures/embedded/programs/authority/any_session-01.wzi");
const PRELUDE_DEFINITION: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/prelude/a_definition_in_the_prelude_is_not_a_place_to_jump_to-01.wzi"
);
const POSITION_SOURCE: &str = "/// 🧙\nfn main() {}\n";

struct CancelDuringSlotAllocation {
    control: crate::compiler_control::CompilerControl,
}

impl Budget for CancelDuringSlotAllocation {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().storage != 0 {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn session(source: &str) -> Session {
    let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    Session::from_modules(vec![module], 0).unwrap()
}

fn offset(source: &str, needle: &str) -> u32 {
    source.find(needle).unwrap() as u32
}

fn limits(usage: CompilerUsage) -> CompilerProfile {
    CompilerLimits {
        work: usage.work,
        storage: usage.storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

fn boundary<T: serde::Serialize>(
    run: impl Fn(&CompilerRequest) -> Result<T, CompilerError>,
    expected: &serde_json::Value,
) {
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let value = run(&baseline).unwrap();
    assert_eq!(serde_json::to_value(value).unwrap(), *expected);
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let exact = CompilerRequest::new(limits(usage));
    assert_eq!(
        serde_json::to_value(run(&exact).unwrap()).unwrap(),
        *expected
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for constrained in [
        CompilerUsage {
            work: usage.work - 1,
            storage: CompilerLimits::V1.storage,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            work: CompilerLimits::V1.work,
            storage: usage.storage - 1,
            ..CompilerUsage::default()
        },
    ] {
        let request = CompilerRequest::new(limits(constrained));
        let error = run(&request).err().expect("one unit below the boundary");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let stopped = request.usage();
        assert!(stopped.work <= constrained.work);
        assert!(stopped.storage <= constrained.storage);
        assert_eq!(run(&request).err(), Some(error.clone()));
        assert_eq!(request.usage(), stopped);
        assert_eq!(request.try_publish(), Err(error));
    }
}

fn empty_boundary<T>(
    session: &Session,
    run: impl Fn(&Session, &CompilerRequest) -> Result<Vec<T>, CompilerError>,
) {
    let baseline = CompilerRequest::new(CompilerProfile::default());
    assert!(
        run(session, &baseline)
            .ok()
            .is_some_and(|value| value.is_empty())
    );
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert_eq!(usage.storage, 0);

    let exact = CompilerRequest::new(limits(usage));
    assert!(
        run(session, &exact)
            .ok()
            .is_some_and(|value| value.is_empty())
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let request = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = run(session, &request).err().unwrap();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(request.usage().work < usage.work);
    assert_eq!(request.usage().storage, 0);
    assert_eq!(run(session, &request).err(), Some(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
}

fn format_boundary(session: &Session, file: &str, expected: &str) {
    let run = |request: &CompilerRequest| session.format_with_request(request, file);
    let baseline = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(run(&baseline).unwrap().as_deref(), Some(expected));
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let exact = CompilerRequest::new(limits(usage));
    assert_eq!(run(&exact).unwrap().as_deref(), Some(expected));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for constrained in [
        CompilerUsage {
            work: usage.work - 1,
            storage: CompilerLimits::V1.storage,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            work: CompilerLimits::V1.work,
            storage: usage.storage - 1,
            ..CompilerUsage::default()
        },
    ] {
        let request = CompilerRequest::new(limits(constrained));
        let error = run(&request).unwrap_err();
        let crate::fmt::FormatError::Compiler(reason) = &error else {
            panic!("a formatter limit must be a compiler refusal: {error:?}");
        };
        assert!(matches!(reason, CompilerError::BudgetExceeded { .. }));
        let stopped = request.usage();
        assert_eq!(run(&request).unwrap_err(), error);
        assert_eq!(request.usage(), stopped);
        assert_eq!(request.try_publish(), Err(reason.clone()));
    }
}

#[test]
fn projection_cache_retirement_has_an_exact_success_and_one_under_boundary() {
    let session = session(POSITION_SOURCE);
    let span = Span::new(4, 8);
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = Projection::run_view(
        ProgramView::new(&session.modules, &session.checked),
        &measured,
        |projection| projection.locate(0, span),
    )
    .unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let exact = CompilerRequest::new(limits(usage));
    let actual = Projection::run_view(
        ProgramView::new(&session.modules, &session.checked),
        &exact,
        |projection| projection.locate(0, span),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let located = std::cell::Cell::new(false);
    let one_under = CompilerRequest::new(limits(CompilerUsage {
        work: usage.work - 1,
        storage: CompilerLimits::V1.storage,
        ..CompilerUsage::default()
    }));
    let error = Projection::run_view(
        ProgramView::new(&session.modules, &session.checked),
        &one_under,
        |projection| {
            let location = projection.locate(0, span)?;
            located.set(true);
            Ok(location)
        },
    )
    .expect_err("one unit below projection retirement");
    assert!(
        located.get(),
        "the refusal must occur during cache retirement"
    );
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn projection_cache_retires_on_recoverable_failure_and_obeys_cancellation() {
    let session = session(POSITION_SOURCE);
    let span = Span::new(4, 8);

    let recoverable = CompilerRequest::new(CompilerProfile::default());
    let before_finish = std::cell::Cell::new(CompilerUsage::default());
    let result: Result<(), CompilerError> = Projection::run_view(
        ProgramView::new(&session.modules, &session.checked),
        &recoverable,
        |projection| {
            let location = projection.locate(0, span)?;
            retire_location(projection.meter(), &location)?;
            drop(location);
            before_finish.set(recoverable.usage());
            Err(CompilerError::Invalidated)
        },
    );
    assert_eq!(result, Err(CompilerError::Invalidated));
    assert!(recoverable.usage().work > before_finish.get().work);
    recoverable.try_publish().unwrap();

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let at_cancel = std::cell::Cell::new(CompilerUsage::default());
    let result = Projection::run_view(
        ProgramView::new(&session.modules, &session.checked),
        &cancelled,
        |projection| {
            let location = projection.locate(0, span)?;
            at_cancel.set(cancelled.usage());
            assert!(cancelled.cancel_handle().cancel());
            Ok(location)
        },
    );
    assert_eq!(result.err(), Some(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), at_cancel.get());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn projection_cache_has_prepaid_ownership_during_panic_unwind() {
    let session = session(POSITION_SOURCE);
    let request = CompilerRequest::new(CompilerProfile::default());
    let at_panic = std::cell::Cell::new(CompilerUsage::default());
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = Projection::run_view::<()>(
            ProgramView::new(&session.modules, &session.checked),
            &request,
            |projection| {
                let location = projection.locate(0, Span::new(4, 8))?;
                assert_eq!(projection.positions.len(), 1);
                assert_ne!(projection.positions_capacity, 0);
                retire_location(projection.meter(), &location)?;
                drop(location);
                at_panic.set(request.usage());
                panic!("projection panic boundary")
            },
        );
    }));
    assert!(caught.is_err());
    assert_eq!(request.usage(), at_panic.get());
    request.try_publish().unwrap();
}

#[test]
fn scalar_slot_shell_is_prepaid_before_allocation() {
    let budget = CancelDuringSlotAllocation {
        control: crate::compiler_control::CompilerControl::new(CompilerProfile::default()),
    };
    let mut values = Vec::new();
    let mut capacity = 0;
    assert_eq!(
        push_slot(&budget, &mut values, &mut capacity, ExprId(0)),
        Err(CompilerError::Cancelled)
    );
    assert!(values.is_empty());
    assert_ne!(capacity, 0);
    assert_eq!(budget.control.usage().work, 3);

    let request = CompilerRequest::new(CompilerProfile::default());
    let mut values = Vec::new();
    let mut capacity = 0;
    push_slot(request.control(), &mut values, &mut capacity, ExprId(0)).unwrap();
    let at_cancel = request.usage();
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        finish_scalar_buffer(request.control(), values, capacity, Ok(())),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.usage(), at_cancel);
}

#[test]
fn position_projections_share_exact_selected_request_boundaries() {
    let session = session(QUERIES);
    let name = offset(QUERIES, "u.name") + 2;
    let call = offset(QUERIES, "shade(true)") + 1;
    let body = offset(QUERIES, "print(x)") + 1;
    let member = offset(QUERIES, "u.name") + 2;
    let place = offset(QUERIES, "u.name");
    let place_span = Span::new(place, place + "u.name".len() as u32);

    boundary(
        |request| session.location_of_with_request(request, 0, place_span),
        &serde_json::to_value(session.location_of(0, place_span).unwrap()).unwrap(),
    );
    boundary(
        |request| session.text_of_with_request(request, 0, place_span),
        &serde_json::json!("u.name"),
    );

    boundary(
        |request| session.type_at_with_request(request, "main.wzi", call),
        &serde_json::to_value(session.type_at("main.wzi", call).unwrap()).unwrap(),
    );
    boundary(
        |request| session.allowed_effects_with_request(request, "main.wzi", body),
        &serde_json::to_value(session.allowed_effects("main.wzi", body).unwrap()).unwrap(),
    );
    boundary(
        |request| session.symbols_with_request(request, "main.wzi", body),
        &serde_json::to_value(session.symbols("main.wzi", body).unwrap()).unwrap(),
    );
    boundary(
        |request| session.hover_with_request(request, "main.wzi", name),
        &serde_json::to_value(session.hover("main.wzi", name).unwrap()).unwrap(),
    );
    boundary(
        |request| session.definition_with_request(request, "main.wzi", name),
        &serde_json::to_value(session.definition("main.wzi", name).unwrap()).unwrap(),
    );
    boundary(
        |request| session.members_with_request(request, "main.wzi", member),
        &serde_json::to_value(session.members("main.wzi", member).unwrap()).unwrap(),
    );
}

#[test]
fn a_prelude_definition_refusal_has_an_exact_request_boundary() {
    let session = session(PRELUDE_DEFINITION);
    let name = offset(PRELUDE_DEFINITION, "xs.map") + 3;
    boundary(
        |request| session.definition_with_request(request, "main.wzi", name),
        &serde_json::Value::Null,
    );
}

#[test]
fn whole_program_projections_share_exact_selected_request_boundaries() {
    let query_session = session(QUERIES);
    boundary(
        |request| query_session.files_with_request(request),
        &serde_json::to_value(query_session.files().unwrap()).unwrap(),
    );
    boundary(
        |request| query_session.effects_with_request(request),
        &serde_json::to_value(query_session.effects().unwrap()).unwrap(),
    );

    let hole_session = session(HOLES);
    let hole = offset(HOLES, "???") + 1;
    boundary(
        |request| hole_session.holes_with_request(request),
        &serde_json::to_value(hole_session.holes().unwrap()).unwrap(),
    );
    boundary(
        |request| hole_session.fits_with_request(request, "main.wzi", hole),
        &serde_json::to_value(hole_session.fits("main.wzi", hole).unwrap()).unwrap(),
    );
    boundary(
        |request| hole_session.context_for_with_request(request, "main.wzi", hole),
        &serde_json::to_value(hole_session.context_for("main.wzi", hole).unwrap()).unwrap(),
    );
}

#[test]
fn authority_projection_names_inference_and_ceiling_at_exact_boundaries() {
    let session = session(include_str!(
        "../../../tests/fixtures/embedded/programs/effects/public_authority_transition_base.wzi"
    ));
    boundary(
        |request| session.effects_with_request(request),
        &serde_json::json!([{
            "module": "main",
            "function": "answer",
            "pub": true,
            "inferred": [],
            "declared": ["io"],
            "behavior": [],
            "unknown": false,
            "origins": [],
            "reserved": ["io"],
            "forwards": [],
            "cleanup_forwards": [],
            "evidence": [],
            "fip": true,
        }]),
    );
}

#[test]
fn empty_whole_program_projections_need_no_storage() {
    let session = session("");
    empty_boundary(&session, Session::effects_with_request);
    empty_boundary(&session, Session::holes_with_request);
}

#[test]
fn import_and_format_paths_share_exact_request_boundaries() {
    const SOURCE: &str = "import helper\n\nfn main() { print(1) }\n";
    const EDITED: &str = "import other\n\nfn main() { print(1) }\n";
    let session = session(SOURCE);
    boundary(
        |request| session.local_imports_with_request(request, "main.wzi"),
        &serde_json::json!(["helper"]),
    );
    boundary(
        |request| session.local_imports_after_edit_with_request(request, "main.wzi", EDITED),
        &serde_json::json!(["other"]),
    );
    let formatted = session.format("main.wzi").unwrap().unwrap();
    format_boundary(&session, "main.wzi", &formatted);
}

#[test]
fn overload_and_public_home_scans_share_exact_request_boundaries() {
    let overloads = session(OVERLOADS);
    let sound = offset(OVERLOADS, "sound.") + "sound.".len() as u32;
    boundary(
        |request| overloads.members_with_request(request, "main.wzi", sound),
        &serde_json::to_value(overloads.members("main.wzi", sound).unwrap()).unwrap(),
    );

    let main = project::analyze_source("main", "main.wzi", HOME_USER.to_owned()).unwrap();
    let model = project::analyze_source("model", "model.wzi", HOME_MODEL.to_owned()).unwrap();
    let home = Session::from_modules(vec![main, model], 0).unwrap();
    let item = offset(HOME_USER, "item.") + "item.".len() as u32;
    boundary(
        |request| home.members_with_request(request, "main.wzi", item),
        &serde_json::to_value(home.members("main.wzi", item).unwrap()).unwrap(),
    );
}

#[test]
fn forwarded_effect_parameters_share_the_exact_request_boundary() {
    let session = session(FORWARDS);
    let expected = session.effects().unwrap();
    assert!(
        expected.iter().any(|row| !row.forwards.is_empty()),
        "the fixture must exercise parameter projection"
    );
    boundary(
        |request| session.effects_with_request(request),
        &serde_json::to_value(expected).unwrap(),
    );
}

#[test]
fn persistent_ranges_match_exhaustive_real_expression_and_pattern_queries() {
    let session = session(
        "fn f(x: Int) -> Int { x + 1 }\nfn main() { let (a, b) = (1, 2); let c = f(a) + b }\n",
    );
    let request = CompilerRequest::new(CompilerProfile::default());
    Projection::run(&session, &request, |indexed| {
        Projection::run_view(
            ProgramView::new(&session.modules, &session.checked),
            &request,
            |exhaustive| {
                for offset in 0..=session.modules[0].source.len() as u32 + 1 {
                    assert_eq!(
                        indexed.expr_at(0, offset)?,
                        exhaustive.expr_at(0, offset)?,
                        "expression {offset}"
                    );
                    assert_eq!(
                        indexed.pat_at(0, offset)?,
                        exhaustive.pat_at(0, offset)?,
                        "pattern {offset}"
                    );
                }
                Ok(())
            },
        )
    })
    .unwrap();
    request.try_publish().unwrap();
}

#[test]
fn persistent_indices_refuse_mutated_public_snapshots() {
    for mutation in 0..5 {
        let mut current = session("fn main() { let value = 1 }\n");
        match mutation {
            0 => {
                current.modules[0].source = "fn main() { let value = 2 }\n".to_string();
            }
            1 => {
                current.modules[0].path = "other.wzi".to_string();
            }
            2 => {
                current.modules[0].name = "other".to_string();
            }
            3 => {
                current.modules[0].lexed = crate::project::analyze_source(
                    "other",
                    "other.wzi",
                    "fn other() {}".to_string(),
                )
                .unwrap()
                .lexed;
            }
            _ => {
                current.checked = session("fn other() {}\n").checked;
            }
        }
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = Projection::run(&current, &request, |projection| {
            let Some(index) = projection.index_of(&current.modules[0].path)? else {
                return Err(request.fail(CompilerError::Invalidated));
            };
            projection.expr_at(index, 20)
        });
        assert_eq!(
            result,
            Err(CompilerError::Invalidated),
            "mutation {mutation}"
        );
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }
}

#[test]
fn empty_whole_program_answers_refuse_stale_public_source() {
    for query in 0..3 {
        let opening = CompilerRequest::new(CompilerProfile::default());
        let mut session =
            Session::from_buffer_with_request(&opening, "main.wzi", "const answer: Int = 1\n")
                .unwrap();
        opening.try_publish().unwrap();
        session.modules[0].source = "const answer: Int = 2\n".to_string();
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = match query {
            0 => session.holes_with_request(&request).map(|_| ()),
            1 => session.effects_with_request(&request).map(|_| ()),
            _ => session.diagnostics_with_request(&request).map(|_| ()),
        };
        assert_eq!(result, Err(CompilerError::Invalidated));
    }
}

#[test]
fn selected_queries_refuse_a_mutated_dependency_snapshot() {
    for query in 0..2 {
        let modules = vec![
            crate::project::analyze_source(
                "main",
                "main.wzi",
                "import values\nfn main() { let value = values.answer() }\n".to_string(),
            )
            .unwrap(),
            crate::project::analyze_source(
                "values",
                "values.wzi",
                "pub fn answer() -> Int { 1 }\n".to_string(),
            )
            .unwrap(),
        ];
        let mut session = Session::from_modules(modules, 0).unwrap();
        let offset = session.modules[0].source.find("values.answer()").unwrap() as u32 + 7;
        let request = CompilerRequest::new(CompilerProfile::default());
        let valid = match query {
            0 => session
                .type_at_with_request(&request, "main.wzi", offset)
                .map(|answer| answer.is_some()),
            _ => session
                .hover_with_request(&request, "main.wzi", offset)
                .map(|answer| answer.is_some()),
        };
        assert_eq!(valid, Ok(true));
        request.try_publish().unwrap();
        session.modules[1].source = "pub fn answer() -> Str { \"changed\" }\n".to_string();
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = match query {
            0 => session
                .type_at_with_request(&request, "main.wzi", offset)
                .map(|_| ()),
            _ => session
                .hover_with_request(&request, "main.wzi", offset)
                .map(|_| ()),
        };
        assert_eq!(result, Err(CompilerError::Invalidated));
    }
}

#[test]
fn callable_owned_projections_retire_nested_facts_at_exact_boundaries() {
    let source =
        include_str!("../../../tests/fixtures/embedded/programs/queries/g053_callable_targets.wzi");
    let checked = session(source);
    let at = offset(source, "choose(\"body\")");
    let run_hover = |request: &CompilerRequest| {
        let hover = checked.hover_with_request(request, "main.wzi", at)?;
        let facts = hover.as_ref().unwrap().callable.as_ref().unwrap();
        assert_eq!(facts.inferred, vec!["io"]);
        assert_eq!(facts.origins.len(), 1);
        let value = serde_json::to_value(&hover).unwrap();
        hover.retire_with_request(request)?;
        Ok(value)
    };
    boundary(
        run_hover,
        &serde_json::to_value(checked.hover("main.wzi", at).unwrap()).unwrap(),
    );
    let run_symbols = |request: &CompilerRequest| {
        let symbols = checked.symbols_with_request(request, "main.wzi", at)?;
        let value = serde_json::to_value(&symbols).unwrap();
        symbols.retire_with_request(request)?;
        Ok(value)
    };
    boundary(
        run_symbols,
        &serde_json::to_value(checked.symbols("main.wzi", at).unwrap()).unwrap(),
    );
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/queries/g053_callable_admission.wzi"
    );
    let checked = session(source);
    let at = source.rfind("???").unwrap() as u32;
    let run_context = |request: &CompilerRequest| {
        let context = checked.context_for_with_request(request, "main.wzi", at)?;
        let fits = &context.as_ref().unwrap().hole.fits;
        assert!(
            fits.iter()
                .any(|fit| fit.text == "answer()" && fit.callable.is_some())
        );
        let value = serde_json::to_value(&context).unwrap();
        context.retire_with_request(request)?;
        Ok(value)
    };
    boundary(
        run_context,
        &serde_json::to_value(checked.context_for("main.wzi", at).unwrap()).unwrap(),
    );
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(run_context(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn manifest_aggregation_and_nested_retirement_have_exact_request_boundaries() {
    let sources = [
        include_str!(
            "../../../tests/fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/authority/an_unresolved_call_says_the_manifest_may_understate-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/authority/a_hole_says_the_manifest_may_understate-01.wzi"
        ),
    ];
    for source in sources {
        let checked = session(source);
        let expected = serde_json::to_value(crate::authority::manifest(&checked).unwrap()).unwrap();
        let run = |request: &CompilerRequest| {
            let manifest = crate::authority::manifest_with_request(&checked, request)?;
            let value = serde_json::to_value(&manifest).unwrap();
            manifest.retire_with_request(request)?;
            Ok(value)
        };
        boundary(run, &expected);
        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(run(&cancelled), Err(CompilerError::Cancelled));
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let interrupted = CompilerRequest::new(CompilerProfile::default());
        let manifest = crate::authority::manifest_with_request(&checked, &interrupted).unwrap();
        let before = interrupted.usage();
        assert!(interrupted.cancel_handle().cancel());
        assert_eq!(
            manifest.retire_with_request(&interrupted),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(interrupted.usage(), before);
        assert_eq!(interrupted.try_publish(), Err(CompilerError::Cancelled));
    }
}

#[test]
fn manifest_source_and_formal_parameter_invariants_refuse_publication() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi"
    );
    for mutation in 0..4 {
        let mut checked = session(source);
        match mutation {
            0 => checked.modules[0].source = source.replace("42", "43"),
            1 => checked.modules[0].path = "other.wzi".to_string(),
            2 => checked.modules[0].name = "other".to_string(),
            _ => checked
                .modules
                .iter_mut()
                .find(|module| module.is_prelude())
                .unwrap()
                .source
                .push('\n'),
        }
        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            crate::authority::manifest_with_request(&checked, &request).err(),
            Some(CompilerError::Invalidated)
        );
        let stopped = request.usage();
        assert_eq!(
            crate::authority::manifest_with_request(&checked, &request).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(request.usage(), stopped);
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }
    let checked = session(source);
    for name in ["twice", "consume"] {
        let index = checked
            .checked
            .world
            .fns
            .iter()
            .position(|info| info.name == name)
            .unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = Projection::run(&checked, &request, |projection| {
            projection.summary_facts(&checked.checked.effects.fns[index], None)
        });
        assert_eq!(result.err(), Some(CompilerError::Invalidated));
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }
}
