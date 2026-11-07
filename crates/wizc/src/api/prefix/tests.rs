use super::*;

use crate::compiler_control::{CompilerLimits, CompilerProfile};

/// A later function with a warning, so the published module is not clean and
/// predicts nothing.
const FLAGGED: &str = "\nfn spare() {\n    let idle = 1\n}\n";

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
    // The answer holds a diagnostic only in its argument, and that is all it is charged.
    assert_eq!(
        request.usage().diagnostics,
        u64::from(answer.argument.is_some())
    );
    request.try_publish().unwrap();
    answer
}

fn after(source: &str, needle: &str) -> usize {
    source.find(needle).unwrap() + needle.len()
}

fn refusals_publish_no_verdict(source: &str, offset: u32) {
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

/// The answer, and how many definition bodies its candidates inferred.
fn ask_counting(session: &Session, offset: usize) -> (PrefixTypability, u64) {
    let before = session.semantic_query_counts().inference_executions;
    let answer = ask(session, offset);
    let after = session.semantic_query_counts().inference_executions;
    (answer, after - before)
}

fn assert_witness_checks(source: &str, offset: usize, answer: &PrefixTypability) {
    let witness = answer.witness.as_deref().expect("a witness");
    let completed = format!("{}{witness}", &source[..offset]);
    let checked = session(&completed);
    assert!(checked.diagnostics().unwrap().is_empty(), "{completed}");
    assert!(checked.holes().unwrap().is_empty(), "{completed}");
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

    let source = "fn main() uses io {\n    print(\"a\")\n}\n";
    let answer = ask(&self::session(source), after(source, "print(\"a"));
    assert_eq!(
        answer.verdict,
        PrefixVerdict::Possible,
        "{:?}",
        answer.reason
    );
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
    let source = "fn main() {\n    let count = 3;\n    let more = count;\n    let _ = more\n}\n";
    let session = session(source);
    let answer = ask(&session, after(source, "let more = count;\n"));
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
    let skeleton = "fn answer() -> Int {
    1 +
}
";
    refusals_publish_no_verdict(skeleton, after(skeleton, "1 +") as u32);
    let predicted = "fn answer() -> Int {\n    1 + 2\n}\n";
    refusals_publish_no_verdict(predicted, after(predicted, "1 + ") as u32);
    let rejected = "fn count() -> Int {\n    let xs = [1, 2]\n    xs.len()\n}\n";
    refusals_publish_no_verdict(rejected, after(rejected, "let xs = ") as u32);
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
fn a_clean_program_predicts_its_witness_and_checks_one_candidate() {
    let clean = "fn answer() -> Int {\n    let base = 2\n    base + 3\n}\n";
    let offset = after(clean, "base + ");
    for (source, checks) in [(clean.to_string(), 1), (format!("{clean}{FLAGGED}"), 2)] {
        let (answer, checked) = ask_counting(&session(&source), offset);
        assert_eq!(
            answer.verdict,
            PrefixVerdict::Possible,
            "{:?}",
            answer.reason
        );
        assert_eq!(answer.witness.as_deref(), Some(" 0\n\n}"));
        assert_eq!(checked, checks, "{source}");
        assert_witness_checks(&source, offset, &answer);
    }
}

#[test]
fn a_binding_an_arm_scopes_is_used_by_the_dangling_operand() {
    let clean = "fn names(value: Option<String>) -> List<String> {\n    var lines = [\"start\"]\n    match value {\n        Some(found) => lines.push(\"{found}\")\n        None => lines.push(\"none\")\n    }\n    lines\n}\n";
    let offset = after(clean, "Some(found) => lines.push(");
    for (source, checks) in [(clean.to_string(), 1), (format!("{clean}{FLAGGED}"), 2)] {
        let (answer, checked) = ask_counting(&session(&source), offset);
        assert_eq!(
            answer.verdict,
            PrefixVerdict::Possible,
            "{:?}",
            answer.reason
        );
        assert_eq!(
            answer.witness.as_deref(),
            Some(" found)\n_ => ()\n}\n[]\n}")
        );
        assert_eq!(checked, checks, "{source}");
        assert_witness_checks(&source, offset, &answer);
    }
}

#[test]
fn a_rejected_prediction_falls_back_to_the_skeleton() {
    let source = "fn count() -> Int {\n    let xs = [1, 2]\n    xs.len()\n}\n";
    let offset = after(source, "let xs = ");
    let (answer, checked) = ask_counting(&session(source), offset);
    assert_eq!(
        answer.verdict,
        PrefixVerdict::Possible,
        "{:?}",
        answer.reason
    );
    assert_eq!(answer.witness.as_deref(), Some(" 0\nlet _ = xs\n0\n}"));
    assert_eq!(checked, 3);
    assert_witness_checks(source, offset, &answer);
}

#[test]
fn a_skeleton_plan_equal_to_the_rejected_prediction_is_not_checked_again() {
    let source = "fn main() uses io {\n    let port = 80\n    print(\"port {port}\")\n}\n";
    let (answer, checked) = ask_counting(&session(source), after(source, "let port = "));
    assert_eq!(answer.verdict, PrefixVerdict::Unknown);
    assert_eq!(answer.reason, Some(WITNESS_FAILED));
    assert_eq!(checked, 2);
}

#[test]
fn a_body_behind_a_broken_header_or_import_is_unknown_with_its_reason() {
    for (source, reason) in [
        (
            "fn main(count: ) {\n    let other = 1\n}\n",
            INCOMPLETE_HEADER,
        ),
        (
            "import nowhere\n\nfn main() {\n    let other = 1\n}\n",
            UNRESOLVED_IMPORTS,
        ),
        (
            "fn main() {\n    let other = 1\n}\n\nimport std.json\n",
            DROPPED_IMPORT,
        ),
    ] {
        let session = session(source);
        let answer = ask(&session, after(source, "let other = 1\n"));
        assert_eq!(answer.verdict, PrefixVerdict::Unknown, "{source:?}");
        assert_eq!(answer.reason, Some(reason), "{source:?}");
        assert!(answer.witness.is_none() && answer.argument.is_none());
    }
}
