//! Batch compilation and persistent tooling reach the query spine through
//! [`Session`]. These tests pin the public invalidation and result boundaries.

use wizc::api::Session;
use wizc::check::{InferenceKind, InferenceResult};
use wizc::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Severity;
use wizc::project::analyze_source;
use wizc::{QueryCounts, SemanticQueryCounts};

const SESSION_FIRST: &str = include_str!(
    "fixtures/embedded/programs/incremental/a_session_routes_edits_through_the_query_spine-01.wzi"
);
const SESSION_SECOND: &str = include_str!(
    "fixtures/embedded/programs/incremental/a_session_routes_edits_through_the_query_spine-02.wzi"
);
const VALID_MODULE: &str = include_str!("fixtures/embedded/programs/incremental/module-01.wzi");
const BROKEN_MODULE: &str =
    include_str!("fixtures/embedded/syntax-errors/incremental/module-02.wzi");
const IMPORTING: &str = include_str!(
    "fixtures/embedded/programs/incremental/an_imported_module_edit_invalidates_only_its_frontend_queries-01.wzi"
);
const IMPORTED_FIRST: &str = include_str!(
    "fixtures/embedded/programs/incremental/an_imported_module_edit_invalidates_only_its_frontend_queries-02.wzi"
);
const IMPORTED_SECOND: &str = include_str!(
    "fixtures/embedded/programs/incremental/an_imported_module_edit_invalidates_only_its_frontend_queries-03.wzi"
);
const UNFINISHED: &str = include_str!(
    "fixtures/embedded/syntax-errors/queries/unfinished_programs_remain_queryable-01.wzi"
);
const CURSOR_HOLE: &str = include_str!(
    "fixtures/embedded/programs/holes/the_cursor_is_a_hole_even_where_none_is_written-01.wzi"
);

// Per phase: bodies executed by the edit, and the functions whose result identity it replaced.
type EditEvidence = ([u64; 5], [Vec<String>; 5]);

fn delta(after: QueryCounts, before: QueryCounts) -> QueryCounts {
    QueryCounts {
        lex: after.lex - before.lex,
        parse: after.parse - before.parse,
        lower: after.lower - before.lower,
        analyze: after.analyze - before.analyze,
        check: after.check - before.check,
    }
}

fn fresh_session(source: &str) -> Session {
    Session::from_modules(
        vec![analyze_source("main", "main.wzi", source.to_string()).unwrap()],
        0,
    )
    .unwrap()
}

fn published_results(session: &Session) -> Vec<InferenceResult> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let results = session.inference_results_with_request(&request).unwrap();
    request.try_publish().unwrap();
    results
}

fn results(session: &Session) -> Vec<InferenceResult> {
    let mut results = published_results(session);
    results.retain(|result| result.module == "main");
    results.sort_by_key(|result| result.declaration.start);
    results
}

fn prior_of<'old>(
    old: &'old [InferenceResult],
    current: &InferenceResult,
) -> &'old InferenceResult {
    old.iter()
        .find(|prior| prior.module == current.module && prior.name == current.name)
        .unwrap()
}

fn labels(results: &[InferenceResult]) -> Vec<String> {
    results
        .iter()
        .enumerate()
        .map(|(index, result)| {
            let same = |other: &&InferenceResult| other.name == result.name;
            if results.iter().filter(same).count() == 1 {
                result.name.clone()
            } else {
                let nth = results[..index].iter().filter(same).count() + 1;
                format!("{}#{nth}", result.name)
            }
        })
        .collect()
}

fn executions(after: SemanticQueryCounts, before: SemanticQueryCounts) -> [u64; 5] {
    [
        after.inference_executions - before.inference_executions,
        after.linearity_executions - before.linearity_executions,
        after.effect_executions - before.effect_executions,
        after.reach_executions - before.reach_executions,
        after.determinism_executions - before.determinism_executions,
    ]
}

fn present(result: &InferenceResult) -> [bool; 5] {
    [
        true,
        result.linearity_identity.is_some(),
        result.effect_identity.is_some(),
        result.reach_identity.is_some(),
        result.determinism_identity.is_some(),
    ]
}

// Reach runs per function, so a test has no reach result.
fn required(result: &InferenceResult) -> [bool; 5] {
    [true, true, true, result.kind != InferenceKind::Test, true]
}

fn changed(old: &[InferenceResult], new: &[InferenceResult], complete: bool) -> [Vec<String>; 5] {
    let old_labels = labels(old);
    let mut changed: [Vec<String>; 5] = Default::default();
    for (label, current) in labels(new).into_iter().zip(new) {
        if complete {
            assert_eq!(
                present(current),
                required(current),
                "{label} lacks a phase result"
            );
        }
        let same = match old_labels.iter().position(|old| *old == label) {
            Some(index) => {
                let previous = &old[index];
                if complete {
                    assert_eq!(
                        present(previous),
                        required(previous),
                        "{label} lacked a phase result"
                    );
                }
                [
                    previous.identity == current.identity,
                    previous.linearity_identity == current.linearity_identity,
                    previous.effect_identity == current.effect_identity,
                    previous.reach_identity == current.reach_identity,
                    previous.determinism_identity == current.determinism_identity,
                ]
            }
            None => [false; 5],
        };
        for (phase, same) in same.into_iter().enumerate() {
            if !same {
                changed[phase].push(label.clone());
            }
        }
    }
    changed
}

fn presence(results: &[InferenceResult]) -> Vec<(String, [bool; 5])> {
    labels(results)
        .into_iter()
        .zip(results)
        .map(|(label, result)| (label, present(result)))
        .collect()
}

fn assert_evidence(
    (executed, replaced): EditEvidence,
    expected_executed: [u64; 5],
    expected_replaced: [&[&str]; 5],
) {
    assert_eq!(executed, expected_executed);
    assert_eq!(replaced, expected_replaced.map(<[&str]>::to_vec));
}

fn error_free(session: &Session) -> bool {
    session
        .diagnostics()
        .unwrap()
        .iter()
        .all(|diagnostic| diagnostic.diagnostic.severity != Severity::Error)
}

fn edit_evidence(session: &mut Session, source: &str) -> EditEvidence {
    let old = results(session);
    let old_clean = error_free(session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", source).unwrap();
    let after = session.semantic_query_counts();
    let fresh = fresh_session(source);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_summaries_match_fresh(session, &fresh);
    let current = results(session);
    assert_eq!(presence(&current), presence(&results(&fresh)));
    let complete = error_free(session) && old_clean;
    (executions(after, before), changed(&old, &current, complete))
}

fn assert_only_independent_rechecked(
    session: &Session,
    fresh: &Session,
    executions_before: (u64, u64),
    old: &[InferenceResult],
) {
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_summaries_match_fresh(session, fresh);
    let after = session.semantic_query_counts();
    assert_eq!(after.inference_executions - executions_before.0, 1);
    assert_eq!(after.linearity_executions - executions_before.1, 1);
    let current = published_results(session);
    for result in current.iter().filter(|result| result.module == "main") {
        let previous = old
            .iter()
            .find(|previous| previous.module == result.module && previous.name == result.name)
            .unwrap();
        let retained = result.name != "independent";
        assert_eq!(result.identity == previous.identity, retained);
        assert!(result.linearity_identity.is_some());
        assert_eq!(
            result.linearity_identity == previous.linearity_identity,
            retained
        );
    }
}

fn assert_summaries_match_fresh(session: &Session, fresh: &Session) {
    for current in [session, fresh] {
        let owners = current.retained().semantic;
        assert_eq!(owners.linearity_retirement_bills, owners.linearity_results);
        assert_eq!(owners.effect_retirement_bills, owners.effect_results);
        assert_eq!(owners.reach_retirement_bills, owners.reach_results);
        assert_eq!(
            owners.determinism_retirement_bills,
            owners.determinism_results
        );
    }
    assert_eq!(session.checked.effects().fns, fresh.checked.effects().fns);
    assert_eq!(
        session.checked.effects().tests,
        fresh.checked.effects().tests
    );
}

fn frontend_snapshot(session: &Session) -> (String, String, String, String) {
    let module = &session.modules[session.index_of("main.wzi").unwrap().unwrap()];
    (
        format!("{:?}", module.lexed),
        format!("{:?}", module.parsed),
        format!("{:?}", module.ast()),
        format!("{:?}", session.diagnostics().unwrap()),
    )
}

#[test]
fn reused_consuming_cursor_rebinds_exhaustion_cleanup() {
    let body = include_str!(
        "fixtures/embedded/layout-inputs/incremental/reused_consuming_cursor_rebinds_exhaustion_cleanup-01.wzi"
    );
    let first = format!("{body}\nfn independent() -> Int {{ 1 }}\n");
    let second = format!(
        include_str!(
            "fixtures/embedded/templates/incremental/reused_consuming_cursor_rebinds_exhaustion_cleanup-02.wzi"
        ),
        body = body
    );
    let mut session = fresh_session(&first);
    assert!(!session.checked.has_errors());
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert!(!fresh.checked.has_errors());
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_summaries_match_fresh(&session, &fresh);
    let after = session.semantic_query_counts();
    assert_eq!(after.inference_executions - before.inference_executions, 1);
    assert_eq!(after.linearity_executions - before.linearity_executions, 1);
    let current = published_results(&session);
    let previous = old
        .iter()
        .find(|result| result.module == "main" && result.name == "main")
        .unwrap();
    let retained = current
        .iter()
        .find(|result| result.module == "main" && result.name == "main")
        .unwrap();
    assert_eq!(retained.identity, previous.identity);
    assert!(retained.linearity_identity.is_some());
    assert_eq!(retained.linearity_identity, previous.linearity_identity);
    let ast = session.modules[0].ast();
    let tables = &session.checked.module_tables()[0];
    let statement = ast
        .exprs
        .iter()
        .filter_map(|expr| match &expr.kind {
            wizc::ast::ExprKind::Block(block) => Some(&block.statements),
            _ => None,
        })
        .flatten()
        .find(|statement| matches!(statement.kind, wizc::ast::StmtKind::Loop(_)))
        .unwrap();
    let wizc::ast::StmtKind::Loop(wizc::ast::LoopKind::Iter { iterable, .. }) = statement.kind
    else {
        unreachable!()
    };
    let cursor = tables.iter_slots[&iterable];
    assert_eq!(tables.drops[&statement.span].len(), 1);
    assert_eq!(tables.drops[&statement.span][0].slot, cursor);
    assert!(tables.drops[&statement.span][0].moved.is_empty());
}

#[test]
fn reused_consuming_slice_rebinds_complete_base_and_residue_cleanup() {
    let body = include_str!(
        "fixtures/embedded/layout-inputs/incremental/reused_consuming_slice_rebinds_complete_base_and_residue_cleanup-01.wzi"
    );
    let first = format!("{body}\nfn independent(token: Token) uses io {{ close(token) }}\n");
    let second = format!(
        include_str!(
            "fixtures/embedded/templates/incremental/reused_consuming_slice_rebinds_complete_base_and_residue_cleanup-02.wzi"
        ),
        body = body
    );
    let mut session = fresh_session(&first);
    assert!(
        !session.checked.has_errors(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert!(
        !fresh.checked.has_errors(),
        "{:?}",
        fresh.diagnostics().unwrap()
    );
    assert_only_independent_rechecked(
        &session,
        &fresh,
        (before.inference_executions, before.linearity_executions),
        &old,
    );
    let ast = session.modules[0].ast();
    let tables = &session.checked.module_tables()[0];
    let slice = ast
        .exprs
        .iter()
        .find(|expr| matches!(expr.kind, wizc::ast::ExprKind::Index { .. }))
        .unwrap();
    let wizc::ast::ExprKind::Index { base, .. } = slice.kind else {
        unreachable!()
    };
    let base_slot = tables.linear_temps[&base];
    assert!(
        tables.unwind_drops[&slice.span]
            .iter()
            .any(|drop| drop.slot == base_slot && drop.moved.is_empty())
    );
    assert_eq!(
        tables.drops[&slice.span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [base_slot]
    );
}

#[test]
fn reused_tuple_delivery_plans_rebind_every_owned_prefix_and_rhs_hole() {
    let body = include_str!(
        "fixtures/embedded/layout-inputs/incremental/reused_tuple_delivery_plans_rebind_every_owned_prefix_and_rhs_hole-01.wzi"
    );
    let first = format!("{body}\nfn independent() -> Int {{ 1 }}\n");
    let second = format!(
        include_str!(
            "fixtures/embedded/templates/incremental/reused_tuple_delivery_plans_rebind_every_owned_prefix_and_rhs_hole-02.wzi"
        ),
        body = body
    );
    let mut session = fresh_session(&first);
    assert!(session.diagnostics().unwrap().is_empty());
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_only_independent_rechecked(
        &session,
        &fresh,
        (before.inference_executions, before.linearity_executions),
        &old,
    );
    let tables = &session.checked.module_tables()[0];
    assert!(
        tables
            .drops
            .values()
            .flatten()
            .any(|drop| { drop.moved == [vec![0], vec![1, 0], vec![1, 1]] })
    );
    assert!(
        tables
            .unwind_drops
            .values()
            .flatten()
            .any(|drop| { drop.moved == [vec![0], vec![1, 0]] })
    );
}

#[test]
fn comparison_loan_diagnostics_rebind_and_match_fresh_checking() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/comparison_loan_diagnostics_rebind_and_match_fresh_checking-01.wzi"
    );
    let second = first.replace(
        "fn unrelated() -> Int { 1 }",
        include_str!("fixtures/embedded/templates/incremental/comparison_loan_diagnostics_rebind_and_match_fresh_checking-02.wzi"),
    );
    let mut session = fresh_session(first);
    let old = published_results(&session);
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "resource-borrow-conflict")
    );
    let new = published_results(&session);
    let old = old
        .iter()
        .find(|result| result.module == "main" && result.name == "same")
        .unwrap();
    let new = new
        .iter()
        .find(|result| result.module == "main" && result.name == "same")
        .unwrap();
    assert_eq!(old.identity, new.identity);
    assert!(old.linearity_identity.is_some());
    assert_eq!(old.linearity_identity, new.linearity_identity);
}

#[test]
fn a_reused_body_keeps_its_owed_holes_when_edits_shift_its_expression_ids() {
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_reused_body_keeps_its_owed_holes_when_edits_shift_its_expression_ids-01.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/programs/incremental/a_reused_body_keeps_its_owed_holes_when_edits_shift_its_expression_ids-02.wzi"
    );
    assert_ne!(first, second);
    let owed = |session: &Session| {
        session
            .checked
            .module_tables()
            .iter()
            .map(|tables| tables.hole_owed.len())
            .sum::<usize>()
    };
    let mut session = fresh_session(first);
    assert_eq!(owed(&session), 1);
    let evidence = edit_evidence(&mut session, second);
    assert_eq!(owed(&session), 1);
    assert_evidence(evidence, [1; 5], [&["first"]; 5]);
}

#[test]
fn implementation_edit_reuses_real_inference_results_and_matches_fresh_batch() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/implementation_edit_reuses_real_inference_results_and_matches_fresh_batch-01.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/layout-inputs/incremental/implementation_edit_reuses_real_inference_results_and_matches_fresh_batch-02.wzi"
    );
    let mut session = fresh_session(first);
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", second).unwrap();
    let fresh = fresh_session(second);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let after = session.semantic_query_counts();
    assert_eq!(after.inference_executions - before.inference_executions, 1);
    assert_eq!(after.linearity_executions - before.linearity_executions, 1);
    assert_eq!(after.effect_executions - before.effect_executions, 1);
    assert_eq!(after.reach_executions - before.reach_executions, 1);
    assert_eq!(
        after.determinism_executions - before.determinism_executions,
        1
    );
    assert_eq!(
        after.reach_reuses - before.reach_reuses,
        old.iter()
            .filter(|result| result.reach_identity.is_some())
            .count() as u64
            - 1
    );
    assert_eq!(
        after.effect_component_solves - before.effect_component_solves,
        1
    );
    assert!(after.effect_iterations > before.effect_iterations);
    assert_eq!(
        after.effect_reuses - before.effect_reuses,
        old.iter()
            .filter(|result| result.effect_identity.is_some())
            .count() as u64
            - 1
    );
    assert_eq!(
        after.linearity_reuses - before.linearity_reuses,
        old.iter()
            .filter(|result| result.linearity_identity.is_some())
            .count() as u64
            - 1
    );
    assert_eq!(
        after.inference_reuses - before.inference_reuses,
        old.len() as u64 - 1
    );
    for current in published_results(&session) {
        if current.module != "main" || current.name != "change" {
            let previous = old
                .iter()
                .find(|previous| previous.identity == current.identity)
                .unwrap();
            assert_eq!(previous.reach_identity, current.reach_identity);
            assert_eq!(previous.determinism_identity, current.determinism_identity);
        } else {
            let previous = old
                .iter()
                .find(|previous| previous.module == "main" && previous.name == "change")
                .unwrap();
            assert_ne!(previous.reach_identity, current.reach_identity);
        }
        let reused = old
            .iter()
            .any(|previous| previous.identity == current.identity);
        assert_eq!(
            reused,
            !(current.module == "main" && current.name == "change"),
            "{}::{}",
            current.module,
            current.name
        );
        if current.linearity_identity.is_some() {
            assert_eq!(
                old.iter()
                    .any(|previous| previous.linearity_identity == current.linearity_identity),
                reused
            );
        }
        if current.effect_identity.is_some() {
            assert_eq!(
                old.iter()
                    .any(|previous| previous.effect_identity == current.effect_identity),
                reused
            );
        }
    }
}

#[test]
fn recursive_effect_components_shrink_and_stop_at_unchanged_summaries() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/recursive_effect_components_shrink_and_stop_at_unchanged_summaries-01.wzi"
    );
    let second = first.replace("print(\"called\")\n ", "");
    let mut session = fresh_session(first);
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let after = session.semantic_query_counts();
    let current = published_results(&session);
    assert_eq!(
        after.inference_executions - before.inference_executions,
        1,
        "changed inference owners: {:?}",
        current
            .iter()
            .filter(|current| !old.iter().any(|old| old.identity == current.identity))
            .map(|current| (&current.module, &current.name))
            .collect::<Vec<_>>()
    );
    assert_eq!(after.effect_executions - before.effect_executions, 3);
    assert_eq!(
        after.effect_component_solves - before.effect_component_solves,
        2
    );
    for current in published_results(&session)
        .iter()
        .filter(|result| result.module == "main")
    {
        let prior = prior_of(&old, current);
        assert_eq!(
            prior.effect_identity == current.effect_identity,
            !["a", "b", "caller"].contains(&current.name.as_str())
        );
        if ["a", "b", "caller"].contains(&current.name.as_str()) {
            let index = session
                .checked
                .world()
                .fns
                .iter()
                .position(|info| info.name == current.name)
                .unwrap();
            assert!(session.checked.effects().fns[index].ground.is_empty());
        }
    }
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    let third = second.replace("a(n - 1)", "()");
    session.edit("main.wzi", &third).unwrap();
    let fresh = fresh_session(&third);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let after = session.semantic_query_counts();
    assert_eq!(after.effect_executions - before.effect_executions, 1);
    assert_eq!(
        after.effect_component_solves - before.effect_component_solves,
        1
    );
    for current in published_results(&session)
        .iter()
        .filter(|result| result.module == "main")
    {
        let prior = prior_of(&old, current);
        assert_eq!(
            prior.effect_identity == current.effect_identity,
            current.name != "b"
        );
    }
}

#[test]
fn effect_dependencies_compare_facets_and_stop_when_full_summaries_match() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/effect_dependencies_compare_facets_and_stop_when_full_summaries_match-01.wzi"
    );
    let second = first.replacen("let _ = io.read_line()", "print(\"leaf\")", 1);
    let mut session = fresh_session(first);
    let previous = std::sync::Arc::clone(&session.checked);
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let leaf = session
        .checked
        .world()
        .fns
        .iter()
        .position(|info| info.name == "leaf")
        .unwrap();
    assert_eq!(
        previous.effects().fns[leaf].ground,
        session.checked.effects().fns[leaf].ground
    );
    let suspend = wizc::check::effects::BehaviorFacet::Suspend;
    assert!(previous.effects().fns[leaf].facets.contains(suspend));
    assert!(!session.checked.effects().fns[leaf].facets.contains(suspend));
    let after = session.semantic_query_counts();
    assert_eq!(after.effect_executions - before.effect_executions, 3);
    assert_eq!(
        after.effect_component_solves - before.effect_component_solves,
        3
    );
    let current = published_results(&session);
    for current in current.iter().filter(|result| result.module == "main") {
        let prior = prior_of(&old, current);
        assert_eq!(
            prior.effect_identity == current.effect_identity,
            !["leaf", "caller", "barrier"].contains(&current.name.as_str())
        );
    }
}

#[test]
fn shrinking_polymorphic_defaults_remove_obsolete_recursive_edges() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/shrinking_polymorphic_defaults_remove_obsolete_recursive_edges-01.wzi"
    );
    let second = first.replace("fn leaf(f: fn()) { f() }", "fn leaf(f: fn()) {}");
    let mut session = fresh_session(first);
    assert!(session.diagnostics().unwrap().is_empty());
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let after = session.semantic_query_counts();
    assert_eq!(after.inference_executions - before.inference_executions, 1);
    assert_eq!(after.effect_executions - before.effect_executions, 3);
    assert_eq!(
        after.effect_component_solves - before.effect_component_solves,
        6
    );
}

#[test]
fn nominal_resource_property_invalidates_real_linearity_results() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/nominal_resource_property_invalidates_real_linearity_results-01.wzi"
    );
    let second = first.replacen("struct Marker", "resource Marker", 1);
    let mut session = fresh_session(first);
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert!(
        session.checked.module_tables()[0]
            .drops
            .values()
            .flatten()
            .any(|drop| matches!(drop.ty, wizc::check::types::Ty::Struct(_, _)))
    );
    assert_eq!(
        session.semantic_query_counts().linearity_executions - before.linearity_executions,
        2
    );
    let current = published_results(&session);
    for result in current.iter().filter(|result| result.module == "main") {
        let prior = old
            .iter()
            .find(|prior| prior.module == "main" && prior.name == result.name)
            .unwrap();
        assert_eq!(
            prior.linearity_identity == result.linearity_identity,
            result.name != "close" && result.name != "use_it"
        );
    }
}

#[test]
fn reused_inout_calls_rebind_source_modes_and_failed_writeback_facts() {
    use wizc::check::types::{StructId, Ty};
    use wizc::check::{InoutMode, InoutSource};
    let body = include_str!(
        "fixtures/embedded/layout-inputs/incremental/reused_inout_calls_rebind_source_modes_and_failed_writeback_facts-01.wzi"
    );
    let first = format!("{body}\nfn independent() -> Int {{ 1 }}\n");
    let second = format!(
        include_str!(
            "fixtures/embedded/templates/incremental/reused_inout_calls_rebind_source_modes_and_failed_writeback_facts-02.wzi"
        ),
        body = body
    );
    let mut session = fresh_session(&first);
    assert!(session.diagnostics().unwrap().is_empty());
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_summaries_match_fresh(&session, &fresh);
    assert!(fresh.diagnostics().unwrap().is_empty());
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_eq!(
        session.semantic_query_counts().inference_executions - before.inference_executions,
        1
    );
    let tables = &session.checked.module_tables()[0];
    let (call, resolution) = tables
        .call_resolutions
        .iter()
        .find(|(_, call)| call.inout_sources.len() == 2)
        .unwrap();
    let marker = StructId(
        session
            .checked
            .world()
            .structs
            .iter()
            .position(|info| info.name == "Marker")
            .unwrap() as u32,
    );
    let prior_marker = StructId(
        fresh_session(&first)
            .checked
            .world()
            .structs
            .iter()
            .position(|info| info.name == "Marker")
            .unwrap() as u32,
    );
    assert_ne!(marker, prior_marker);
    assert_eq!(
        resolution.inout_sources,
        [
            InoutSource {
                param: 0,
                mode: InoutMode::Copy,
                ty: Ty::Int,
            },
            InoutSource {
                param: 1,
                mode: InoutMode::Move,
                ty: Ty::Struct(marker, Vec::new()),
            },
        ]
    );
    for ordinal in [0, 1] {
        assert!(tables.writeback_drops.contains_key(&(*call, ordinal)));
    }
    let current = published_results(&session);
    for result in current.iter().filter(|result| result.module == "main") {
        let previous = old
            .iter()
            .find(|previous| previous.module == "main" && previous.name == result.name)
            .unwrap();
        assert_eq!(
            result.identity == previous.identity,
            result.name != "independent"
        );
        assert_eq!(
            result.effect_identity == previous.effect_identity,
            result.name != "independent"
        );
    }
}

#[test]
fn nonescaping_body_summary_edit_rechecks_callers_and_matches_fresh_batch() {
    use std::sync::Arc;
    use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/nonescaping_body_summary_edit_rechecks_callers_and_matches_fresh_batch-01.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/layout-inputs/incremental/nonescaping_body_summary_edit_rechecks_callers_and_matches_fresh_batch-02.wzi"
    );
    let mut session = fresh_session(first);
    assert!(
        session
            .checked
            .world()
            .fns
            .iter()
            .find(|info| info.name == "apply")
            .unwrap()
            .params[0]
            .nonescaping
    );
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let old = published_results(&session);
    let published = Arc::clone(&session.checked);
    let before = session.semantic_query_counts();
    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = session
        .prepare_edit_with_request(&request, "main.wzi", second)
        .unwrap()
        .unwrap();
    assert!(request.cancel_handle().cancel());
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    drop(prepared);
    assert!(Arc::ptr_eq(&published, &session.checked));
    assert_eq!(session.modules[0].source, first);
    session.edit("main.wzi", second).unwrap();
    let fresh = fresh_session(second);
    assert_summaries_match_fresh(&session, &fresh);
    assert!(
        !fresh
            .checked
            .world()
            .fns
            .iter()
            .find(|info| info.name == "apply")
            .unwrap()
            .params[0]
            .nonescaping
    );
    assert!(!fresh.diagnostics().unwrap().is_empty());
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_eq!(
        session.semantic_query_counts().inference_executions - before.inference_executions,
        2
    );
    let current = published_results(&session);
    for result in current.iter().filter(|result| result.module == "main") {
        let prior = old
            .iter()
            .find(|prior| prior.module == "main" && prior.name == result.name)
            .unwrap();
        assert_eq!(
            prior.identity == result.identity,
            result.name != "apply" && result.name != "use_it"
        );
    }
}

#[test]
fn a_bare_pattern_name_follows_the_variants_in_scope() {
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_bare_pattern_name_follows_the_variants_in_scope-01.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/programs/incremental/a_bare_pattern_name_follows_the_variants_in_scope-02.wzi"
    );
    let third = include_str!(
        "fixtures/embedded/programs/incremental/a_bare_pattern_name_follows_the_variants_in_scope-03.wzi"
    );
    let fourth = include_str!(
        "fixtures/embedded/programs/incremental/a_bare_pattern_name_follows_the_variants_in_scope-04.wzi"
    );
    for (from, to, ambiguous) in [
        (first, second, true),
        (second, first, false),
        (third, fourth, false),
        (fourth, third, true),
    ] {
        let mut session = fresh_session(from);
        session.edit("main.wzi", to).unwrap();
        let fresh = fresh_session(to);
        assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(
            session
                .diagnostics()
                .unwrap()
                .iter()
                .any(|diagnostic| diagnostic.diagnostic.code == "ambiguous-variant"),
            ambiguous
        );
    }
}

#[test]
fn a_shifted_determinism_diagnostic_names_its_sites_where_they_sit() {
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_shifted_determinism_diagnostic_names_its_sites_where_they_sit-01.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/programs/incremental/a_shifted_determinism_diagnostic_names_its_sites_where_they_sit-02.wzi"
    );
    let mut session = fresh_session(first);
    session.edit("main.wzi", second).unwrap();
    let diagnostics = session.diagnostics().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "nondeterministic-channel")
    );
    assert_eq!(diagnostics, fresh_session(second).diagnostics().unwrap());
}

#[test]
fn constant_results_reuse_resolved_types_and_invalidate_consumers_on_type_change() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/constant_results_reuse_resolved_types_and_invalidate_consumers_on_type_change-01.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/layout-inputs/incremental/constant_results_reuse_resolved_types_and_invalidate_consumers_on_type_change-02.wzi"
    );
    let third = include_str!(
        "fixtures/embedded/layout-inputs/incremental/constant_results_reuse_resolved_types_and_invalidate_consumers_on_type_change-03.wzi"
    );
    let mut session = fresh_session(first);
    let previous = std::sync::Arc::clone(&session.checked);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", second).unwrap();
    assert!(!std::ptr::eq(previous.world(), session.checked.world()));
    assert_eq!(
        session.semantic_query_counts().inference_executions - before.inference_executions,
        1
    );
    let fresh = fresh_session(second);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let previous = std::sync::Arc::clone(&session.checked);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", third).unwrap();
    assert!(!std::ptr::eq(previous.world(), session.checked.world()));
    assert_eq!(
        session.semantic_query_counts().inference_executions - before.inference_executions,
        3
    );
    let fresh = fresh_session(third);
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
}

#[test]
fn missing_lookup_and_exported_layout_edits_match_fresh_batch() {
    for (first, second) in [
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-01.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-02.wzi"
            ),
        ),
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-03.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-04.wzi"
            ),
        ),
    ] {
        let mut session = fresh_session(first);
        let before = session.semantic_query_counts();
        session.edit("main.wzi", second).unwrap();
        let fresh = fresh_session(second);
        assert_summaries_match_fresh(&session, &fresh);
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert!(session.semantic_query_counts().inference_reuses > before.inference_reuses);
    }
}

#[test]
fn a_pattern_name_depends_on_what_it_resolves_to() {
    for (first, second) in [
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-01.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-02.wzi"
            ),
        ),
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-03.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-04.wzi"
            ),
        ),
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-05.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-06.wzi"
            ),
        ),
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-07.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-08.wzi"
            ),
        ),
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-09.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/a_pattern_name_depends_on_what_it_resolves_to-10.wzi"
            ),
        ),
    ] {
        let mut session = fresh_session(first);
        session.edit("main.wzi", second).unwrap();
        let fresh = fresh_session(second);
        assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
    }
}

#[test]
fn a_call_follows_the_members_of_its_imported_module() {
    let main = include_str!(
        "fixtures/embedded/programs/incremental/a_call_follows_the_members_of_its_imported_module-01.wzi"
    );
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_call_follows_the_members_of_its_imported_module-02.wzi"
    );
    let second = include_str!(
        "fixtures/embedded/programs/incremental/a_call_follows_the_members_of_its_imported_module-03.wzi"
    );
    let session = |imported: &str| {
        Session::from_modules(
            vec![
                analyze_source("main", "main.wzi", main.to_string()).unwrap(),
                analyze_source("s", "s.wzi", imported.to_string()).unwrap(),
            ],
            0,
        )
        .unwrap()
    };
    for (from, to) in [(first, second), (second, first)] {
        let mut edited = session(from);
        edited.diagnostics().unwrap();
        edited.edit("s.wzi", to).unwrap();
        assert_eq!(
            edited.diagnostics().unwrap(),
            session(to).diagnostics().unwrap()
        );
    }
}

#[test]
fn refused_inference_candidates_preserve_published_results() {
    use std::sync::Arc;
    use wizc::compiler_control::{CompilerError, CompilerLimits};
    for (first, second) in [
        (
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/refused_inference_candidates_preserve_published_results-01.wzi"
            ),
            include_str!(
                "fixtures/embedded/layout-inputs/incremental/refused_inference_candidates_preserve_published_results-02.wzi"
            ),
        ),
        (
            include_str!("fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"),
            include_str!("fixtures/embedded/programs/incremental/unchanged_module_assembly-02.wzi"),
        ),
    ] {
        let mut measured = fresh_session(first);
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = measured
            .prepare_edit_with_request(&request, "main.wzi", second)
            .unwrap()
            .unwrap();
        let usage = request.usage();
        request.try_publish().unwrap();
        drop(prepared);
        for (work, storage, success) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let mut session = fresh_session(first);
            let published = Arc::clone(&session.checked);
            let identities = results(&session);
            let request = CompilerRequest::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let outcome = session.prepare_edit_with_request(&request, "main.wzi", second);
            if success {
                let prepared = outcome.unwrap().unwrap();
                assert_eq!(request.usage(), usage);
                assert!(request.cancel_handle().cancel());
                assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
                drop(prepared);
            } else {
                assert!(matches!(outcome, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert!(Arc::ptr_eq(&session.checked, &published));
            assert_eq!(session.source("main.wzi").unwrap(), Some(first));
            assert_eq!(session.revision("main.wzi").unwrap(), Some(0));
            assert_eq!(
                changed(&identities, &results(&session), true),
                <[Vec<String>; 5]>::default()
            );
        }
    }
}

#[test]
fn changed_signature_revalidation_has_a_reproducible_exact_budget() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
    fn session() -> Session {
        Session::from_modules(
            vec![
                analyze_source(
                    "main",
                    "main.wzi",
                    include_str!("fixtures/embedded/layout-inputs/incremental/changed_signature_revalidation_has_a_reproducible_exact_budget-01.wzi").into(),
                )
                .unwrap(),
                analyze_source(
                    "values",
                    "values.wzi",
                    include_str!("fixtures/embedded/layout-inputs/incremental/changed_signature_revalidation_has_a_reproducible_exact_budget-02.wzi").into(),
                )
                .unwrap(),
            ],
            0,
        )
        .unwrap()
    }
    let replacement = include_str!(
        "fixtures/embedded/layout-inputs/incremental/changed_signature_revalidation_has_a_reproducible_exact_budget-03.wzi"
    );
    let mut measured = session();
    let request = CompilerRequest::new(CompilerProfile::default());
    let candidate = measured
        .prepare_edit_with_request(&request, "values.wzi", replacement)
        .unwrap();
    let usage = request.usage();
    request.try_publish().unwrap();
    drop(candidate);
    for _ in 0..24 {
        for success in [true, false] {
            let mut session = session();
            let request = CompilerRequest::new(
                CompilerLimits {
                    work: usage.work - u64::from(!success),
                    storage: usage.storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let candidate = session.prepare_edit_with_request(&request, "values.wzi", replacement);
            if success {
                assert!(candidate.unwrap().is_some());
                assert_eq!(request.usage(), usage);
                request.try_publish().unwrap();
            } else {
                assert!(matches!(
                    candidate,
                    Err(CompilerError::BudgetExceeded { .. })
                ));
            }
            assert_eq!(
                session.source("values.wzi").unwrap(),
                Some(include_str!(
                    "fixtures/embedded/layout-inputs/incremental/changed_signature_revalidation_has_a_reproducible_exact_budget-04.wzi"
                ))
            );
        }
    }
}

#[test]
fn a_broken_edit_and_revert_match_fresh_compilation() {
    let mut session = fresh_session(VALID_MODULE);
    let original = frontend_snapshot(&session);
    assert_eq!(original, frontend_snapshot(&fresh_session(VALID_MODULE)));

    assert!(session.edit("main.wzi", BROKEN_MODULE).unwrap());
    let broken = frontend_snapshot(&session);
    assert_eq!(broken, frontend_snapshot(&fresh_session(BROKEN_MODULE)));
    assert_ne!(broken, original);

    assert!(session.edit("main.wzi", VALID_MODULE).unwrap());
    assert_eq!(frontend_snapshot(&session), original);
}

#[test]
fn a_session_routes_edits_through_the_query_spine() {
    let mut session = Session::from_modules(
        vec![analyze_source("main", "main.wzi", SESSION_FIRST.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let opened = session.query_counts();

    assert!(session.edit("main.wzi", SESSION_FIRST).unwrap());
    assert_eq!(
        session.query_counts(),
        opened,
        "a no-op edit recomputed queries"
    );

    assert!(session.edit("main.wzi", SESSION_SECOND).unwrap());
    assert_eq!(
        delta(session.query_counts(), opened),
        QueryCounts {
            lex: 1,
            parse: 1,
            lower: 1,
            analyze: 1,
            check: 1,
        }
    );

    let fresh = Session::from_modules(
        vec![analyze_source("main", "main.wzi", SESSION_SECOND.to_string()).unwrap()],
        0,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(session.diagnostics().unwrap()).expect("incremental diagnostics"),
        serde_json::to_value(fresh.diagnostics().unwrap()).expect("fresh diagnostics")
    );
}

#[test]
fn an_imported_module_edit_invalidates_only_its_frontend_queries() {
    let mut session = Session::from_modules(
        vec![
            analyze_source("main", "main.wzi", IMPORTING.to_string()).unwrap(),
            analyze_source("values", "values.wzi", IMPORTED_FIRST.to_string()).unwrap(),
        ],
        0,
    )
    .unwrap();
    let opened = session.query_counts();
    assert!(session.edit("values.wzi", IMPORTED_SECOND).unwrap());
    assert_eq!(
        delta(session.query_counts(), opened),
        QueryCounts {
            lex: 1,
            parse: 1,
            lower: 1,
            analyze: 1,
            check: 1,
        },
        "the global checker reruns, but unchanged modules must not be re-analyzed"
    );
    let fresh = Session::from_modules(
        vec![
            analyze_source("main", "main.wzi", IMPORTING.to_string()).unwrap(),
            analyze_source("values", "values.wzi", IMPORTED_SECOND.to_string()).unwrap(),
        ],
        0,
    )
    .unwrap();
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
}

#[test]
fn unfinished_programs_still_return_semantic_diagnostics() {
    let session = Session::from_modules(
        vec![analyze_source("main", "main.wzi", UNFINISHED.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let codes: Vec<_> = session
        .diagnostics()
        .unwrap()
        .into_iter()
        .map(|diagnostic| diagnostic.diagnostic.code)
        .collect();

    assert!(codes.contains(&"unknown-module"));
    assert!(codes.contains(&"expected-expression"));
    assert!(codes.contains(&"hole"));
}

#[test]
fn speculative_queries_finish_without_mutating_the_live_database() {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let session = Session::from_modules(
            vec![analyze_source("main", "main.wzi", CURSOR_HOLE.to_string()).unwrap()],
            0,
        )
        .unwrap();
        let counts = session.query_counts();
        let at = (CURSOR_HOLE
            .find("let n: Int = ")
            .expect("fixture has typed gap")
            + "let n: Int = ".len()) as u32;
        let imports = session
            .local_imports_after_edit("main.wzi", &format!("{CURSOR_HOLE}\n"))
            .unwrap();
        let expected = session.expected_type("main.wzi", at).unwrap();
        let fits = session
            .fits("main.wzi", at)
            .unwrap()
            .map(|answer| answer.expected);
        send.send((imports, expected, fits, session.query_counts() == counts))
            .expect("test receiver remains");
    });

    // A query that waits on the live clone never answers, so the bound is the property.
    let (imports, expected_type, fits, unchanged) = receive
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("speculative queries must not wait on a live database clone");
    assert_eq!(imports, Some(Vec::new()));
    assert_eq!(expected_type.as_deref(), Some("Int"));
    assert_eq!(fits.as_deref(), Some("Int"));
    assert!(unchanged, "speculation changed live query counters");
}

#[test]
fn deterministic_scope_reach_shrinks_with_real_body_result_reuse() {
    let first = include_str!(
        "fixtures/embedded/layout-inputs/incremental/deterministic_scope_reach_shrinks_with_real_body_result_reuse-01.wzi"
    );
    let second = first.replace("scope deterministic {}", "scope {}");
    let mut session = fresh_session(first);
    assert!(session.diagnostics().unwrap().is_empty());
    let old = published_results(&session);
    let before = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_summaries_match_fresh(&session, &fresh);
    let after = session.semantic_query_counts();
    assert_eq!(after.reach_executions - before.reach_executions, 1);
    let new = published_results(&session);
    for name in ["a", "unrelated", "main"] {
        let previous = old
            .iter()
            .find(|result| result.module == "main" && result.name == name)
            .unwrap();
        let current = new
            .iter()
            .find(|result| result.module == "main" && result.name == name)
            .unwrap();
        assert!(previous.reach_identity.is_some());
        assert_eq!(previous.reach_identity, current.reach_identity);
    }
}

#[test]
fn contextual_channel_results_invalidate_actual_determinism_consumers() {
    let helper = include_str!("fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi").split("fn main()").next().unwrap();
    let first = format!(
        "{helper}\nfn select(a: Channel<Int>, b: Channel<Int>) -> (Channel<Int>, Channel<Int>) {{ (a, b) }}\nfn main() {{\nlet c: Channel<Int> = channel(2)\nlet d: Channel<Int> = channel(2)\nlet (selected, _) = select(c, d)\nhelper(selected, c)\n}}\n"
    );
    let second = first.replace("{ (a, b) }", "{ (b, a) }");
    let mut session = fresh_session(&first);
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "deterministic-channel-aliased")
    );
    let old = published_results(&session);
    session.edit("main.wzi", &second).unwrap();
    let fresh = fresh_session(&second);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert!(
        !session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "deterministic-channel-aliased")
    );
    let new = published_results(&session);
    let before = old
        .iter()
        .find(|result| result.module == "main" && result.name == "main")
        .unwrap();
    let after = new
        .iter()
        .find(|result| result.module == "main" && result.name == "main")
        .unwrap();
    assert_eq!(before.identity, after.identity);
    assert_ne!(before.determinism_identity, after.determinism_identity);
}

#[test]
fn determinism_diagnostics_rebind_without_executing_unchanged_bodies() {
    let first = include_str!(
        "fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi"
    );
    let second = format!(
        include_str!(
            "fixtures/embedded/templates/incremental/determinism_diagnostics_rebind_without_executing_unchanged_bodies-01.wzi"
        ),
        first = first
    );
    let mut session = fresh_session(first);
    let old = published_results(&session);
    let counts = session.semantic_query_counts();
    session.edit("main.wzi", &second).unwrap();
    assert_eq!(
        session.semantic_query_counts().determinism_executions - counts.determinism_executions,
        1
    );
    let fresh = fresh_session(&second);
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    let new = published_results(&session);
    for name in ["helper", "main"] {
        let before = old
            .iter()
            .find(|result| result.module == "main" && result.name == name)
            .unwrap();
        let after = new
            .iter()
            .find(|result| result.module == "main" && result.name == name)
            .unwrap();
        assert_eq!(before.determinism_identity, after.determinism_identity);
    }
}

#[test]
fn cross_module_determinism_outputs_keep_their_module_and_rebound_spans() {
    fn session(main: &str, helpers: &str) -> Session {
        Session::from_modules(
            vec![
                analyze_source("main", "main.wzi", main.to_owned()).unwrap(),
                analyze_source("helpers", "helpers.wzi", helpers.to_owned()).unwrap(),
            ],
            0,
        )
        .unwrap()
    }
    let main = include_str!(
        "fixtures/embedded/layout-inputs/incremental/cross_module_determinism_outputs_keep_their_module_and_rebound_spans-01.wzi"
    );
    let first = include_str!("fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi").replace("fn helper", "pub fn helper").replace("fn main", "pub fn probe");
    let second = format!(
        include_str!(
            "fixtures/embedded/templates/incremental/cross_module_determinism_outputs_keep_their_module_and_rebound_spans-02.wzi"
        ),
        first = first
    );
    let mut reused = session(main, &first);
    let old = published_results(&reused);
    reused.edit("helpers.wzi", &second).unwrap();
    let fresh = session(main, &second);
    assert_eq!(
        reused.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(reused.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert!(
        reused
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "deterministic-channel-aliased")
    );
    let new = published_results(&reused);
    let old = old
        .iter()
        .find(|result| result.module == "helpers" && result.name == "probe")
        .unwrap();
    let new = new
        .iter()
        .find(|result| result.module == "helpers" && result.name == "probe")
        .unwrap();
    assert_eq!(old.determinism_identity, new.determinism_identity);
}

#[test]
fn transitive_nominal_channel_shape_edits_invalidate_contextual_diagnostics() {
    fn session(shapes: &str) -> Session {
        Session::from_modules(
            vec![
                analyze_source(
                    "main",
                    "main.wzi",
                    include_str!("fixtures/embedded/layout-inputs/incremental/transitive_nominal_channel_shape_edits_invalidate_contextual_diagnostics-01.wzi")
                        .to_owned(),
                )
                .unwrap(),
                analyze_source(
                    "bridge",
                    "bridge.wzi",
                    include_str!("fixtures/embedded/layout-inputs/incremental/transitive_nominal_channel_shape_edits_invalidate_contextual_diagnostics-02.wzi")
                        .to_owned(),
                )
                .unwrap(),
                analyze_source("shapes", "shapes.wzi", shapes.to_owned()).unwrap(),
            ],
            0,
        )
        .unwrap()
    }
    for recursive in [false, true] {
        let tail = if recursive {
            ", next: List<Root<T>>"
        } else {
            ""
        };
        let first = format!(
            include_str!(
                "fixtures/embedded/templates/incremental/transitive_nominal_channel_shape_edits_invalidate_contextual_diagnostics-03.wzi"
            ),
            tail = tail
        );
        let second = first.replace("payload: Int", "payload: Channel<Int>");
        let mut reused = session(&first);
        assert!(reused.diagnostics().unwrap().is_empty());
        let old = published_results(&reused);
        reused.edit("shapes.wzi", &second).unwrap();
        let fresh = session(&second);
        assert!(fresh.diagnostics().unwrap().is_empty());
        assert_eq!(
            reused.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(reused.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert_summaries_match_fresh(&reused, &fresh);
        let new = published_results(&reused);
        let before = old
            .iter()
            .find(|result| result.module == "main" && result.name == "probe")
            .unwrap();
        let after = new
            .iter()
            .find(|result| result.module == "main" && result.name == "probe")
            .unwrap();
        assert_ne!(before.identity, after.identity);
        assert!(before.determinism_identity.is_some());
        assert!(after.determinism_identity.is_some());
        assert_ne!(before.determinism_identity, after.determinism_identity);
    }
}

#[test]
fn same_width_conformance_body_edit_matches_fresh_assembly() {
    let first =
        include_str!("fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi");
    let second =
        include_str!("fixtures/embedded/programs/incremental/unchanged_module_assembly-02.wzi");
    assert_eq!(first.len(), second.len());
    let mut session = fresh_session(first);
    let metadata = session.retained().semantic;
    assert!(metadata.linearity_retirement_bills > 0);
    assert_eq!(
        metadata.linearity_retirement_bills,
        metadata.linearity_results
    );
    assert!(metadata.effect_retirement_bills > 0);
    assert_eq!(metadata.effect_retirement_bills, metadata.effect_results);
    assert!(metadata.reach_retirement_bills > 0);
    assert_eq!(metadata.reach_retirement_bills, metadata.reach_results);
    assert!(metadata.determinism_retirement_bills > 0);
    assert_eq!(
        metadata.determinism_retirement_bills,
        metadata.determinism_results
    );
    assert!(metadata.inference_retirement_bills > 0);
    assert_eq!(
        metadata.inference_retirement_bills,
        metadata.inference_bodies
    );
    assert!(
        !session.checked.has_errors(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let old = results(&session);
    let counts = session.query_counts();
    let semantic = session.semantic_query_counts();
    session.edit("main.wzi", second).unwrap();
    let executed = executions(session.semantic_query_counts(), semantic);
    let metadata = session.retained().semantic;
    assert!(metadata.linearity_retirement_bills > 0);
    assert_eq!(
        metadata.linearity_retirement_bills,
        metadata.linearity_results
    );
    assert!(metadata.effect_retirement_bills > 0);
    assert_eq!(metadata.effect_retirement_bills, metadata.effect_results);
    assert!(metadata.reach_retirement_bills > 0);
    assert_eq!(metadata.reach_retirement_bills, metadata.reach_results);
    assert!(metadata.determinism_retirement_bills > 0);
    assert_eq!(
        metadata.determinism_retirement_bills,
        metadata.determinism_results
    );
    assert_eq!(
        metadata.inference_retirement_bills,
        metadata.inference_bodies
    );
    assert_eq!(metadata.inference_retirement_bills, metadata.frozen_bodies);
    let fresh = fresh_session(second);
    assert!(
        !fresh.checked.has_errors(),
        "{:?}",
        fresh.diagnostics().unwrap()
    );
    assert_eq!(
        session.checked.module_tables(),
        fresh.checked.module_tables()
    );
    assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
    assert_summaries_match_fresh(&session, &fresh);
    assert_eq!(
        delta(session.query_counts(), counts),
        QueryCounts {
            lex: 1,
            parse: 1,
            lower: 1,
            analyze: 1,
            check: 1
        }
    );
    assert_eq!(executed, [1; 5]);
    assert_eq!(
        changed(&old, &results(&session), true),
        std::array::from_fn::<_, 5, _>(|_| vec!["measure"])
    );
}

#[test]
fn a_changed_function_signature_rechecks_only_its_callers() {
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_changed_function_signature_rechecks_only_its_callers-01.wzi"
    );
    let second = first.replace(
        "answer() -> Int {\n    41",
        "answer() -> String {\n    \"x\"",
    );
    let mut session = fresh_session(first);
    assert!(session.diagnostics().unwrap().is_empty());
    assert_evidence(
        edit_evidence(&mut session, &second),
        [2; 5],
        [&["answer", "caller"]; 5],
    );
}

#[test]
fn a_changed_cleanup_summary_reruns_the_effect_results_of_its_callers() {
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_changed_cleanup_summary_reruns_the_effect_results_of_its_callers-01.wzi"
    );
    let second = first.replace(
        "pass<T>(value: T) -> T {\n    value",
        "pass<T>(value: T) -> T {\n    if false {\n        panic(\"never\")\n    }\n    value",
    );
    let forwards_cleanup = |session: &Session, name: &str| {
        let index = session
            .checked
            .world()
            .fns
            .iter()
            .position(|info| info.name == name)
            .unwrap();
        !session.checked.effects().fns[index]
            .cleanup_params
            .is_empty()
    };
    let mut session = fresh_session(first);
    assert!(session.diagnostics().unwrap().is_empty());
    assert!(!forwards_cleanup(&session, "pass"));
    assert!(!forwards_cleanup(&session, "forward"));
    let evidence = edit_evidence(&mut session, &second);
    assert!(forwards_cleanup(&session, "pass"));
    assert!(forwards_cleanup(&session, "forward"));
    assert_evidence(
        evidence,
        [1, 1, 3, 1, 3],
        [
            &["pass"],
            &["pass"],
            &["pass", "forward", "outer"],
            &["pass"],
            &["pass", "forward", "outer"],
        ],
    );
}

#[test]
fn conformance_edits_invalidate_their_dependents_and_match_fresh_batch() {
    let first =
        include_str!("fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi");
    let first = first.replace("let _: Int = Record", "let _ = Record");
    let removed = first.replace(
        "}\n\nconform Record to Measure {\n    fn measure(value: Record) -> Int {\n        value.value + 1\n    }\n}\n",
        "}\n",
    );
    let retyped = first
        .replace(
            "fn measure(value: Self) -> Int",
            "fn measure(value: Self) -> String",
        )
        .replace(
            "measure(value: Record) -> Int {\n        value.value + 1",
            "measure(value: Record) -> String {\n        \"measured\"",
        );
    assert_ne!(first, removed);
    assert_ne!(first, retyped);
    let mut session = fresh_session(&first);
    assert!(session.diagnostics().unwrap().is_empty());
    assert_evidence(
        edit_evidence(&mut session, &removed),
        [1, 0, 20, 0, 0],
        [
            &["main"],
            &["independent", "main"],
            &["independent", "main"],
            &["independent", "main"],
            &["independent", "main"],
        ],
    );
    for (label, present) in presence(&results(&session)) {
        assert_eq!(present, [true, false, false, false, false], "{label}");
    }
    let mut session = fresh_session(&first);
    assert_evidence(
        edit_evidence(&mut session, &retyped),
        [2; 5],
        [&["measure", "main"]; 5],
    );
}

#[test]
fn a_conformance_body_edit_within_the_requirement_ceiling_stops_at_the_bounded_caller() {
    let first = format!(
        "{}\nfn direct(mailer: inout RecordingMailer) -> Bool {{\n    mailer.send(\"a\", \"b\")\n}}\n",
        include_str!(
            "fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi"
        )
    );
    let neutral = first.replace(
        "mailer.sent.push(\"{to}: {body}\")",
        "mailer.sent.push(\"{body}: {to}\")",
    );
    let loud = first
        .replace(
            "to: String, body: String) -> Bool {\n        mailer.sent",
            "to: String, body: String) -> Bool uses io {\n        print(\"recorded\")\n        mailer.sent",
        )
        .replace("RecordingMailer) -> Bool {\n    mailer.send", "RecordingMailer) -> Bool uses io {\n    mailer.send");
    let mut session = fresh_session(&first);
    assert!(session.diagnostics().unwrap().is_empty());
    assert_evidence(
        edit_evidence(&mut session, &neutral),
        [1; 5],
        [&["send#2"]; 5],
    );
    let mut session = fresh_session(&first);
    assert_evidence(
        edit_evidence(&mut session, &loud),
        [4, 4, 4, 3, 4],
        [
            &["send#2", "main", "welcome mails every user", "direct"],
            &["send#2", "main", "welcome mails every user", "direct"],
            &["send#2", "main", "welcome mails every user", "direct"],
            &["send#2", "main", "direct"],
            &["send#2", "main", "welcome mails every user", "direct"],
        ],
    );
}

#[test]
fn a_conformance_method_in_a_recursive_component_shrinks_with_its_summary() {
    let first = include_str!(
        "fixtures/embedded/programs/incremental/a_conformance_method_in_a_recursive_component_shrinks_with_its_summary-01.wzi"
    );
    let second = first.replace("        print(\"touched\")\n", "");
    assert_ne!(first, second);
    let mut session = fresh_session(first);
    assert!(session.diagnostics().unwrap().is_empty());
    let ground_is_empty = |session: &Session, name: &str| {
        let index = session
            .checked
            .world()
            .fns
            .iter()
            .position(|info| info.name == name)
            .unwrap();
        session.checked.effects().fns[index].ground.is_empty()
    };
    for name in ["touch", "ping", "caller"] {
        assert!(!ground_is_empty(&session, name));
    }
    let evidence = edit_evidence(&mut session, &second);
    for name in ["touch", "ping", "caller"] {
        assert!(ground_is_empty(&session, name));
    }
    assert_evidence(
        evidence,
        [1, 1, 3, 1, 3],
        [
            &["touch"],
            &["touch"],
            &["ping", "touch", "caller"],
            &["touch"],
            &["ping", "touch", "caller"],
        ],
    );
}

#[test]
fn an_edit_loads_and_drops_the_standard_modules_its_imports_name() {
    let plain = include_str!(
        "fixtures/embedded/programs/incremental/an_edit_loads_and_drops_the_standard_modules_its_imports_name-01.wzi"
    );
    let importing = include_str!(
        "fixtures/embedded/programs/incremental/an_edit_loads_and_drops_the_standard_modules_its_imports_name-02.wzi"
    );
    let names = |session: &Session| {
        session
            .modules
            .iter()
            .map(|module| module.name.clone())
            .collect::<Vec<_>>()
    };
    for (from, to) in [(plain, importing), (importing, plain)] {
        let mut session = fresh_session(from);
        assert!(session.edit("main.wzi", to).unwrap());
        let fresh = fresh_session(to);
        assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert_eq!(names(&session), names(&fresh));
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_summaries_match_fresh(&session, &fresh);
        assert_eq!(session.revision("main.wzi").unwrap(), Some(1));
        let later = format!(
            "{to}
// a later edit
"
        );
        assert!(session.edit("main.wzi", &later).unwrap());
        let fresh = fresh_session(&later);
        assert_eq!(names(&session), names(&fresh));
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_summaries_match_fresh(&session, &fresh);

        let mut measured = fresh_session(from);
        let request = CompilerRequest::new(CompilerProfile::default());
        measured
            .prepare_edit_with_request(&request, "main.wzi", to)
            .unwrap()
            .unwrap()
            .discard();
        let bill = request.usage().work;
        for work in [bill - 1, bill / 2] {
            let mut refused = fresh_session(from);
            let names_before = names(&refused);
            let limited = CompilerRequest::new(
                CompilerLimits {
                    work,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            assert!(
                refused
                    .prepare_edit_with_request(&limited, "main.wzi", to)
                    .is_err()
            );
            assert_eq!(names(&refused), names_before);
            assert_eq!(refused.source("main.wzi").unwrap(), Some(from));
            assert_eq!(refused.revision("main.wzi").unwrap(), Some(0));
        }
    }
}

#[test]
fn an_edit_past_the_import_edge_limit_is_refused_as_a_cold_check_is() {
    const FEWER: &str = "import helper\nfn main() { let _ = helper.value() }\n";
    const MORE: &str =
        "import helper\nimport other\nfn main() { let _ = helper.value() + other.value() }\n";
    fn modules(main: &str) -> Vec<wizc::project::ModuleData> {
        vec![
            analyze_source("main", "main.wzi", main.to_owned()).unwrap(),
            analyze_source(
                "helper",
                "helper.wzi",
                "pub fn value() -> Int { 1 }\n".to_owned(),
            )
            .unwrap(),
            analyze_source(
                "other",
                "other.wzi",
                "pub fn value() -> Int { 2 }\n".to_owned(),
            )
            .unwrap(),
        ]
    }
    let measured = CompilerRequest::new(CompilerProfile::default());
    Session::from_modules_with_request(&measured, modules(FEWER), 0).unwrap();
    let edges = measured.usage().import_edges;
    let profile = CompilerLimits {
        import_edges: edges,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap();

    let cold = CompilerRequest::new(profile);
    let Err(refused) = Session::from_modules_with_request(&cold, modules(MORE), 0) else {
        panic!("a cold check over the limit is refused");
    };
    assert_eq!(refused.code(), "compiler-program-limit");

    let opening = CompilerRequest::new(profile);
    let mut session = Session::from_modules_with_request(&opening, modules(FEWER), 0).unwrap();
    opening.try_publish().unwrap();
    let editing = CompilerRequest::new(profile);
    let Err(edited) = session.prepare_edit_with_request(&editing, "main.wzi", MORE) else {
        panic!("the same sources reached by an edit are refused");
    };
    assert_eq!(edited, refused);
    assert_eq!(session.source("main.wzi").unwrap(), Some(FEWER));
}
