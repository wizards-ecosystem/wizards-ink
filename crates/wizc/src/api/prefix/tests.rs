use super::*;
use crate::compiler_control::CompilerLimits;

fn session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

fn ask(session: &Session, offset: usize) -> PrefixTypability {
    let request = CompilerRequest::new(CompilerProfile::default());
    let answer = session
        .prefix_typability_with_request(&request, "main.wzi", offset as u32, 0)
        .unwrap()
        .unwrap();
    request.try_publish().unwrap();
    answer
}

fn after(source: &str, needle: &str) -> usize {
    source.find(needle).unwrap() + needle.len()
}

#[test]
fn a_dangling_operand_and_open_blocks_close_with_a_literal() {
    let source = "fn answer() -> Int {\n    let x = 1\n    x + 2\n}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "x + "));
    assert_eq!(
        answer.verdict,
        PrefixVerdict::Possible,
        "{:?}",
        answer.reason
    );
    assert_eq!(answer.witness.as_deref(), Some(" 0\n\n}"));
    assert_eq!(answer.scope.revision, 0);
    assert_eq!(answer.scope.offset as usize, after(source, "x + "));
}

#[test]
fn an_unused_prefix_binding_is_used_by_the_witness() {
    let source = "fn main() {\n    let count = 3\n    let other = count\n}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "let count = 3\n"));
    assert_eq!(
        answer.verdict,
        PrefixVerdict::Possible,
        "{:?}",
        answer.reason
    );
    assert_eq!(answer.witness.as_deref(), Some("\nlet _ = count\n\n}"));
}

#[test]
fn a_semicolon_before_the_last_newline_is_a_sound_negative() {
    let source = "fn main() {\n    let count = 3;\n    let _ = count\n}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "let count = 3;\n"));
    assert_eq!(answer.verdict, PrefixVerdict::Impossible);
    let argument = answer.argument.unwrap();
    assert_eq!(argument.diagnostic.diagnostic.code, "no-semicolons");
    assert_eq!(
        argument.diagnostic.start,
        At {
            line: 1,
            column: 17
        }
    );
}

#[test]
fn a_semicolon_at_the_end_of_the_prefix_proves_nothing() {
    let source = "fn main() {\n    let count = 3;\n}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "3;"));
    assert_ne!(answer.verdict, PrefixVerdict::Impossible);
}

#[test]
fn a_position_outside_a_body_is_unknown_with_its_reason() {
    let source = "struct Point {\n    x: Int\n}\n\nfn main() {}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "x: "));
    assert_eq!(answer.verdict, PrefixVerdict::Unknown);
    assert_eq!(answer.reason, Some(OUTSIDE_FRAGMENT));
}

#[test]
fn a_member_access_without_a_member_is_unknown() {
    let source = "struct Point {\n    x: Int\n}\n\nfn main() {\n    let p = Point(x: 1)\n    let _ = p.\n}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "p."));
    assert_eq!(
        answer.verdict,
        PrefixVerdict::Unknown,
        "{:?}",
        answer.witness
    );
}

#[test]
fn a_stale_revision_is_refused() {
    let source = "fn main() {\n}\n";
    let session = session(source);
    let request = CompilerRequest::new(CompilerProfile::default());
    let refused = session.prefix_typability_with_request(&request, "main.wzi", 11, 1);
    assert_eq!(refused.err(), Some(CompilerError::Invalidated));
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn budget_and_cancellation_refusals_publish_no_verdict() {
    let source = "fn answer() -> Int {
    1 +
}
";
    let offset = after(source, "1 +") as u32;
    let measured = CompilerRequest::new(CompilerProfile::default());
    let answer = session(source)
        .prefix_typability_with_request(&measured, "main.wzi", offset, 0)
        .unwrap()
        .unwrap();
    assert_eq!(answer.verdict, PrefixVerdict::Possible);
    answer.retire_with_request(&measured).unwrap();
    let work = measured.usage().work;
    measured.try_publish().unwrap();
    for limit in [1, work / 3, work / 2, work - 1] {
        let session = session(source);
        let short = CompilerRequest::new(
            CompilerLimits {
                work: limit,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let refused = session.prefix_typability_with_request(&short, "main.wzi", offset, 0);
        let refused = refused.and_then(|answer| {
            if let Some(answer) = answer {
                answer.retire_with_request(&short)?;
            }
            Ok(())
        });
        assert!(
            matches!(refused, Err(CompilerError::BudgetExceeded { .. })),
            "limit {limit}"
        );
        assert!(short.try_publish().is_err());
        assert_eq!(
            ask(&session, offset as usize).verdict,
            PrefixVerdict::Possible
        );
    }
    let session = session(source);
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        session
            .prefix_typability_with_request(&cancelled, "main.wzi", offset, 0)
            .err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ask(&session, offset as usize).verdict,
        PrefixVerdict::Possible
    );
}

#[test]
fn a_buffer_cut_off_inside_a_body_is_inside_the_fragment() {
    let source = "fn answer() -> Int {\n    let base = 2\n    base +";
    let session = session(source);
    let answer = ask(&session, source.len());
    assert_eq!(
        answer.verdict,
        PrefixVerdict::Possible,
        "{:?}",
        answer.reason
    );
    assert_eq!(answer.witness.as_deref(), Some(" 0\n\n}"));
}

#[test]
fn both_candidates_recheck_only_the_edited_body() {
    let mut source = String::new();
    for i in 0..40 {
        source.push_str(&format!("fn f{i}(x: Int) -> Int {{\n    x + {i}\n}}\n\n"));
    }
    source.push_str("fn last(x: Int) -> Int {\n    f1(x)\n}\n");
    let session = session(&source);
    let offset = source.rfind("f1(").unwrap() + 3;
    let before = session.semantic_query_counts();
    let answer = ask(&session, offset);
    let after = session.semantic_query_counts();
    assert_eq!(answer.verdict, PrefixVerdict::Possible);
    assert_eq!(answer.witness.as_deref(), Some(" 0)\n\n}"));
    for (executions, reuses) in [
        (
            after.inference_executions - before.inference_executions,
            after.inference_reuses - before.inference_reuses,
        ),
        (
            after.linearity_executions - before.linearity_executions,
            after.linearity_reuses - before.linearity_reuses,
        ),
        (
            after.effect_executions - before.effect_executions,
            after.effect_reuses - before.effect_reuses,
        ),
        (
            after.determinism_executions - before.determinism_executions,
            after.determinism_reuses - before.determinism_reuses,
        ),
    ] {
        assert_eq!(executions, 2, "one edited body per candidate");
        assert!(reuses >= 2 * 41, "every unrelated body reused: {reuses}");
    }
}
