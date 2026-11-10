use wizc::api::{
    AuthorityChange, AuthorityTransition, CeilingChange, Clause, PublicCompatibility,
    RetireWithRequest, Session, TransitionOverall, Verdict,
};
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

const BEFORE: &str =
    include_str!("fixtures/embedded/programs/queries/g053_authority_transition_before.wzi");
const GROWTH: &str =
    include_str!("fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi");
const CEILING: &str =
    include_str!("fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi");
const UNKNOWN: &str = include_str!(
    "fixtures/embedded/programs/queries/unknown_and_invalid_clauses_never_claim_compatibility-01.wzi"
);

fn session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

fn name(source: &str) -> u32 {
    source.find("fn answer").unwrap() as u32 + 3
}

fn compare(session: &mut Session, before: &str, after: &str) -> Box<AuthorityTransition> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let revision = session.revision("main.wzi").unwrap().unwrap();
    let result = session
        .authority_transition_with_request(
            &request,
            "main.wzi",
            after,
            revision,
            name(before),
            name(after),
        )
        .unwrap();
    assert_eq!(
        request.usage().diagnostics,
        result.after.diagnostics.len() as u64
    );
    request.try_publish().unwrap();
    result
}

#[test]
fn actual_transitions_preserve_the_published_session_and_match_batch_facts() {
    let unchanged = BEFORE.replace("    1", "    2");
    for (before, after, exercise, ceiling, compatibility, overall) in [
        (
            BEFORE,
            unchanged.as_str(),
            AuthorityChange::Unchanged,
            CeilingChange::Unchanged,
            PublicCompatibility::Assessed(Verdict::Compatible),
            TransitionOverall::NoChange,
        ),
        (
            BEFORE,
            GROWTH,
            AuthorityChange::Increased,
            CeilingChange::Unchanged,
            PublicCompatibility::Assessed(Verdict::Compatible),
            TransitionOverall::Audit,
        ),
        (
            GROWTH,
            BEFORE,
            AuthorityChange::Decreased,
            CeilingChange::Unchanged,
            PublicCompatibility::Assessed(Verdict::Compatible),
            TransitionOverall::Changed,
        ),
        (
            BEFORE,
            CEILING,
            AuthorityChange::Unchanged,
            CeilingChange::Widened,
            PublicCompatibility::Assessed(Verdict::ClauseBreaking(Clause::Effect)),
            TransitionOverall::Changed,
        ),
    ] {
        let mut current = session(before);
        let counts = current.retained();
        let revision = current.revision("main.wzi").unwrap();
        let transition = compare(&mut current, before, after);
        assert!(
            transition.assessed,
            "{}",
            serde_json::to_string(&transition).unwrap()
        );
        assert_eq!(transition.exercise.change, exercise);
        assert_eq!(transition.ceiling.change, ceiling);
        assert_eq!(transition.public_compatibility, compatibility);
        assert_eq!(transition.overall, overall);
        assert_eq!(current.revision("main.wzi").unwrap(), revision);
        assert_eq!(current.modules[0].source, before);
        let retained = current.retained();
        assert_eq!(retained.semantic, counts.semantic);
        assert_eq!(retained.module_inputs, counts.module_inputs);
        assert_eq!(retained.arenas.sources, counts.arenas.sources);
        assert_eq!(retained.arenas.programs, counts.arenas.programs);
        let fresh = session(after);
        let batch = fresh
            .effects()
            .unwrap()
            .into_iter()
            .find(|row| row.function == "answer")
            .unwrap();
        let batch = serde_json::to_value(batch).unwrap();
        let candidate =
            serde_json::to_value(&transition.after.declaration.as_ref().unwrap().callable).unwrap();
        for (key, value) in candidate.as_object().unwrap() {
            assert_eq!(value, &batch[key], "{key}");
        }
        assert_eq!(transition.source_pair.replacement, after);
        assert_eq!(transition.source_pair.base_revision, revision.unwrap());
        assert!(
            transition
                .source_pair
                .context
                .iter()
                .any(|row| row.file == "main.wzi" && row.source == before)
        );
        assert_eq!(transition.profile.limits, CompilerLimits::V1);
        assert_eq!(
            transition.profile.accounting_version,
            wizc::compiler_control::ACCOUNTING_VERSION
        );
    }
}

#[test]
fn unknown_and_invalid_clauses_never_claim_compatibility() {
    let mut current = session(BEFORE);
    let result = compare(&mut current, BEFORE, UNKNOWN);
    assert_eq!(result.overall, TransitionOverall::Unassessed);
    assert_eq!(result.public_compatibility, PublicCompatibility::Unassessed);
    assert_eq!(result.exercise.change, AuthorityChange::Incomplete);
    assert!(result.after.declaration.unwrap().callable.unknown);
    // An unchanged replacement reuses the published answer, and `compare` checks it is charged for it.
    let mut current = session(UNKNOWN);
    let result = compare(&mut current, UNKNOWN, UNKNOWN);
    let held = result.after.diagnostics.len() as u64;
    assert!(held != 0);
    // The published version holds more than the candidate, so it alone sets the limit the transition needs.
    for (diagnostics, accepted) in [(held, true), (held - 1, false)] {
        let mut current = session(UNKNOWN);
        let request = CompilerRequest::new(
            CompilerLimits {
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let answer = current.authority_transition_with_request(
            &request,
            "main.wzi",
            BEFORE,
            0,
            name(UNKNOWN),
            name(BEFORE),
        );
        match answer {
            Ok(answer) => {
                assert!(accepted, "limit {diagnostics}");
                assert!((answer.after.diagnostics.len() as u64) < held);
            }
            Err(error) => {
                assert!(!accepted, "limit {diagnostics}: {error}");
                assert_eq!(error.code(), "compiler-answer-limit");
            }
        }
    }
    let wrong = GROWTH.replace(" uses io", "");
    let before = BEFORE.replace(" uses io", "");
    let mut current = session(&before);
    let result = compare(&mut current, &before, &wrong);
    assert!(!result.assessed);
    assert!(result.after.inference_complete);
    assert_eq!(result.exercise.change, AuthorityChange::Increased);
    assert!(!result.ceiling.added.is_empty());
}

#[test]
fn public_implicit_bounds_and_private_exactness_stay_distinct() {
    let before = BEFORE.replace(" uses io", "");
    let after = GROWTH;
    let mut current = session(&before);
    let result = compare(&mut current, &before, after);
    assert!(result.assessed);
    assert_eq!(
        result.public_compatibility,
        PublicCompatibility::Assessed(Verdict::ClauseBreaking(Clause::Effect))
    );
    let private = BEFORE.replace("pub fn", "fn");
    let mut current = session(&private);
    let result = compare(&mut current, &private, &GROWTH.replace("pub fn", "fn"));
    assert_eq!(
        result.public_compatibility,
        PublicCompatibility::NotApplicable
    );
    assert!(!result.assessed);
}

#[test]
fn sealed_namespace_members_are_compared_even_with_unchanged_display() {
    let before = include_str!(
        "fixtures/embedded/programs/queries/sealed_namespace_members_are_compared_even_with_unchanged_display-01.wzi"
    );
    let after = include_str!(
        "fixtures/embedded/programs/queries/sealed_namespace_members_are_compared_even_with_unchanged_display-02.wzi"
    );
    let mut current = session(before);
    let result = compare(&mut current, before, after);
    assert!(
        result.assessed,
        "{}",
        serde_json::to_string(&result).unwrap()
    );
    assert_eq!(
        result
            .before
            .declaration
            .as_ref()
            .unwrap()
            .callable
            .declared,
        result.after.declaration.as_ref().unwrap().callable.declared
    );
    assert_eq!(result.ceiling.change, CeilingChange::Widened);
    assert_eq!(result.ceiling.added[0].effect, "cache.write");
    assert_eq!(
        result.public_compatibility,
        PublicCompatibility::Assessed(Verdict::ClauseBreaking(Clause::Effect))
    );
}

#[test]
fn equal_effect_text_from_distinct_retained_modules_stays_nominal() {
    let before = include_str!(
        "fixtures/embedded/programs/queries/equal_effect_text_from_distinct_retained_modules_stays_nominal-01.wzi"
    );
    let after = before.replace("uses first.cache", "uses second.cache");
    let modules = vec![
        wizc::project::analyze_source("main", "main.wzi", before.into()).unwrap(),
        wizc::project::analyze_source(
            "first",
            "first.wzi",
            include_str!(
                "fixtures/embedded/programs/queries/equal_effect_text_from_distinct_retained_modules_stays_nominal-02.wzi"
            )
            .into(),
        )
        .unwrap(),
        wizc::project::analyze_source(
            "second",
            "second.wzi",
            include_str!(
                "fixtures/embedded/programs/queries/equal_effect_text_from_distinct_retained_modules_stays_nominal-02.wzi"
            )
            .into(),
        )
        .unwrap(),
    ];
    let mut current = Session::from_modules(modules, 0).unwrap();
    let result = compare(&mut current, before, &after);
    assert!(
        result.assessed,
        "{}",
        serde_json::to_string(&result).unwrap()
    );
    assert_eq!(result.ceiling.change, CeilingChange::Mixed);
    assert_eq!(result.ceiling.added[0].module, "second");
    assert_eq!(result.ceiling.removed[0].module, "first");
    assert_ne!(result.ceiling.added[0].file, result.ceiling.removed[0].file);
    assert_eq!(
        result.public_compatibility,
        PublicCompatibility::Assessed(Verdict::ClauseBreaking(Clause::Effect))
    );
}

#[test]
fn forwarding_and_cleanup_survive_empty_ground_rows_and_unknown() {
    let before = include_str!(
        "fixtures/embedded/programs/queries/forwarding_and_cleanup_survive_empty_ground_rows_and_unknown-01.wzi"
    );
    let after = include_str!(
        "fixtures/embedded/programs/queries/forwarding_and_cleanup_survive_empty_ground_rows_and_unknown-02.wzi"
    );
    let mut current = session(before);
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = current
        .authority_transition_with_request(
            &request,
            "main.wzi",
            after,
            0,
            before.find("answer<").unwrap() as u32,
            after.find("answer<").unwrap() as u32,
        )
        .unwrap();
    assert!(value.before.declaration.as_ref().unwrap().ground.is_empty());
    assert!(value.after.declaration.as_ref().unwrap().ground.is_empty());
    assert_eq!(value.forwarding.added, vec![1]);
    assert_eq!(value.cleanup.added, vec![0]);
    assert!(!value.forwarding.complete);
    assert!(!value.cleanup.complete);
    assert_eq!(value.overall, TransitionOverall::Unassessed);
}

#[test]
fn behavior_changes_are_independent_of_empty_authority() {
    let before = include_str!(
        "fixtures/embedded/programs/queries/behavior_changes_are_independent_of_empty_authority-01.wzi"
    );
    let after = include_str!(
        "fixtures/embedded/programs/queries/behavior_changes_are_independent_of_empty_authority-02.wzi"
    );
    let mut current = session(before);
    let value = compare(&mut current, before, after);
    assert!(value.assessed, "{}", serde_json::to_string(&value).unwrap());
    assert_eq!(value.exercise.change, AuthorityChange::Unchanged);
    assert_eq!(value.ceiling.change, CeilingChange::Unchanged);
    assert!(value.behavior.added.iter().any(|facet| facet == "suspend"));
    assert_eq!(value.overall, TransitionOverall::Changed);

    let unknown = include_str!(
        "fixtures/embedded/programs/queries/behavior_changes_are_independent_of_empty_authority-03.wzi"
    );
    let value = compare(&mut current, before, unknown);
    assert!(value.before.declaration.as_ref().unwrap().ground.is_empty());
    assert!(value.after.declaration.as_ref().unwrap().ground.is_empty());
    assert!(!value.behavior.complete);
    assert!(value.behavior.added.iter().any(|facet| facet == "suspend"));
    assert_eq!(value.overall, TransitionOverall::Unassessed);
}

#[test]
fn callback_escape_changes_are_body_facts_without_ground_authority() {
    let before = include_str!(
        "fixtures/embedded/programs/queries/callback_escape_changes_are_body_facts_without_ground_authority-01.wzi"
    );
    let after = include_str!(
        "fixtures/embedded/programs/queries/callback_escape_changes_are_body_facts_without_ground_authority-02.wzi"
    );
    let mut current = session(before);
    let value = compare(&mut current, before, after);
    assert!(!value.assessed);
    assert!(value.before.declaration.as_ref().unwrap().ground.is_empty());
    assert!(value.after.declaration.as_ref().unwrap().ground.is_empty());
    assert_eq!(value.nonescaping.removed, vec![0]);
    assert!(!value.nonescaping.complete);
    assert!(
        value
            .after
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "escaping-effectful-fn")
    );
    assert_eq!(
        value.reason,
        Some("source diagnostics prevent a compatibility assessment")
    );
    assert_eq!(value.overall, TransitionOverall::Unassessed);
}

#[test]
fn overload_declaration_selectors_never_borrow_the_first_candidate() {
    let before = include_str!(
        "fixtures/embedded/programs/queries/overload_declaration_selectors_never_borrow_the_first_candidate-01.wzi"
    );
    let after = before.replace("    1", "    2");
    let mut current = session(before);
    let request = CompilerRequest::new(CompilerProfile::default());
    let offset = before.rfind("answer(").unwrap() as u32;
    let result = current
        .authority_transition_with_request(&request, "main.wzi", &after, 0, offset, offset)
        .unwrap();
    assert!(result.assessed);
    assert_eq!(result.before.declaration.unwrap().declared_at.start.line, 4);
    let request = CompilerRequest::new(CompilerProfile::default());
    let mismatched = current
        .authority_transition_with_request(&request, "main.wzi", &after, 0, name(before), offset)
        .unwrap();
    assert!(!mismatched.assessed);
    assert!(!mismatched.exercise.complete);
}

#[test]
fn header_changes_and_call_sites_are_unassessed() {
    for after in [
        BEFORE.replace("answer()", "answer(n: Int)"),
        BEFORE.replace("pub fn", "fn"),
        BEFORE.replace("import std.io", "import std.io as output"),
    ] {
        let mut current = session(BEFORE);
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = current
            .authority_transition_with_request(
                &request,
                "main.wzi",
                &after,
                0,
                name(BEFORE),
                after.find("answer(").unwrap() as u32,
            )
            .unwrap();
        assert!(!result.assessed);
        assert_eq!(result.overall, TransitionOverall::Unassessed);
        assert_eq!(current.modules[0].source, BEFORE);
    }
    let mut current = session(BEFORE);
    let request = CompilerRequest::new(CompilerProfile::default());
    let result = current
        .authority_transition_with_request(&request, "main.wzi", BEFORE, 0, 0, 0)
        .unwrap();
    assert!(!result.assessed);
    assert!(result.before.declaration.is_none());
}

#[test]
fn typed_stops_leave_sources_revisions_and_retention_unchanged() {
    for (limits, cancel, revision, code) in [
        (
            CompilerLimits {
                work: 0,
                ..CompilerLimits::V1
            },
            false,
            0,
            "compiler-budget-exceeded",
        ),
        (CompilerLimits::V1, true, 0, "compiler-cancelled"),
        (CompilerLimits::V1, false, 1, "compiler-invalidated"),
    ] {
        let mut current = session(BEFORE);
        let counts = current.retained();
        let request = CompilerRequest::new(limits.validate().unwrap());
        if cancel {
            request.cancel_handle().cancel();
        }
        let error = current
            .authority_transition_with_request(
                &request,
                "main.wzi",
                GROWTH,
                revision,
                name(BEFORE),
                name(GROWTH),
            )
            .err()
            .unwrap();
        assert_eq!(error.code(), code);
        assert_eq!(current.modules[0].source, BEFORE);
        assert_eq!(current.revision("main.wzi").unwrap(), Some(0));
        assert_eq!(current.retained(), counts);
        assert!(
            current
                .effects()
                .unwrap()
                .iter()
                .any(|row| row.function == "answer")
        );
    }
}

#[test]
fn query_and_retirement_share_exact_work_storage_and_answer_boundaries() {
    let run = |limits: CompilerLimits| -> Result<_, CompilerError> {
        let mut current = session(BEFORE);
        let request = CompilerRequest::new(limits.validate()?);
        let value = current.authority_transition_with_request(
            &request,
            "main.wzi",
            GROWTH,
            0,
            name(BEFORE),
            name(GROWTH),
        )?;
        value.retire_with_request(&request)?;
        request.try_publish()?;
        Ok(request.usage())
    };
    let usage = run(CompilerLimits::V1).unwrap();
    for work in [
        usage.work / 4,
        usage.work / 2,
        usage.work * 3 / 4,
        usage.work - 1,
    ] {
        let mut current = session(BEFORE);
        let retained = current.retained();
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let stopped = current
            .authority_transition_with_request(
                &request,
                "main.wzi",
                GROWTH,
                0,
                name(BEFORE),
                name(GROWTH),
            )
            .and_then(|value| value.retire_with_request(&request))
            .and_then(|()| request.try_publish());
        assert_eq!(stopped.unwrap_err().code(), "compiler-budget-exceeded");
        drop(request);
        assert_eq!(current.modules[0].source, BEFORE);
        assert_eq!(current.revision("main.wzi").unwrap(), Some(0));
        assert_eq!(current.retained().semantic, retained.semantic);
        assert_eq!(current.retained().module_inputs, retained.module_inputs);
        assert_eq!(current.retained().arenas.sources, retained.arenas.sources);
        assert_eq!(current.retained().arenas.programs, retained.arenas.programs);
        assert!(
            current
                .effects()
                .unwrap()
                .iter()
                .any(|row| row.function == "answer")
        );
    }
    for limits in [
        CompilerLimits {
            work: usage.work,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: usage.storage,
            ..CompilerLimits::V1
        },
    ] {
        run(limits).unwrap();
    }
    for limits in [
        CompilerLimits {
            work: usage.work - 1,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        },
    ] {
        assert_eq!(run(limits).unwrap_err().code(), "compiler-budget-exceeded");
    }
    let mut current = session(BEFORE);
    let baseline = compare(&mut current, BEFORE, GROWTH);
    let mut expected = serde_json::to_vec(&baseline).unwrap().len() as u64;
    for _ in 0..3 {
        let mut oracle = serde_json::to_value(&baseline).unwrap();
        oracle["profile"]["limits"]["answer_bytes"] = serde_json::json!(expected);
        expected = serde_json::to_vec(&oracle).unwrap().len() as u64;
    }
    for limit in [expected, expected - 1] {
        let request = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: limit,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let value = current
            .authority_transition_with_request(
                &request,
                "main.wzi",
                GROWTH,
                0,
                name(BEFORE),
                name(GROWTH),
            )
            .unwrap();
        let mut answer = request.answer().unwrap();
        let rendered = answer.push_json(&value);
        if limit == expected {
            rendered.unwrap();
            assert_eq!(answer.finish().unwrap().len() as u64, expected);
            value.retire_with_request(&request).unwrap();
            request.try_publish().unwrap();
        } else {
            assert_eq!(rendered.unwrap_err().code(), "compiler-answer-limit");
        }
        assert_eq!(current.revision("main.wzi").unwrap(), Some(0));
    }
}
