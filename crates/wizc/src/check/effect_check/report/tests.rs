use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[test]
fn joined_names_use_the_separator_between_entries_only() {
    let budget = CompilerControl::new(Default::default());
    assert_eq!(join_names(&budget, &[], ", ").unwrap(), "");
    assert_eq!(join_names(&budget, &["io"], ", ").unwrap(), "io");
    assert_eq!(
        join_names(&budget, &["fs.read", "io", "net"], " or ").unwrap(),
        "fs.read or io or net"
    );
}

#[test]
fn a_silent_walk_emits_nothing_and_a_reporting_walk_emits_one_diagnostic() {
    let budget = CompilerControl::new(Default::default());
    let mut output = Vec::new();
    let mut capacity = 0;
    let span = Span::new(2, 5);
    emit_with(
        &budget,
        false,
        &mut output,
        &mut capacity,
        "dead-effect",
        span,
        || panic!("a silent walk never renders a message"),
    )
    .unwrap();
    assert!(output.is_empty());
    assert_eq!(budget.usage().diagnostics, 0);

    emit_with(
        &budget,
        true,
        &mut output,
        &mut capacity,
        "dead-effect",
        span,
        || format_text(&budget, format_args!("`{}` claims io", "main")),
    )
    .unwrap();
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].code, "dead-effect");
    assert_eq!(output[0].severity, Severity::Error);
    assert_eq!(output[0].span, span);
    assert_eq!(output[0].message, "`main` claims io");
    assert_eq!(budget.usage().diagnostics, 1);
}

#[test]
fn the_diagnostic_limit_stops_a_reporting_walk_before_it_renders() {
    let budget = CompilerControl::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut output = Vec::new();
    let mut capacity = 0;
    let result = emit_with(
        &budget,
        true,
        &mut output,
        &mut capacity,
        "missing-effect",
        Span::new(0, 1),
        || panic!("the limit is charged before the message is rendered"),
    );
    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    assert!(output.is_empty());
}

#[test]
fn retiring_text_and_names_is_charged_and_stops_when_cancelled() {
    let budget = CompilerControl::new(Default::default());
    let before = budget.usage().work;
    retire_text(&budget, String::from("io")).unwrap();
    retire_names(&budget, vec!["io", "fs"]).unwrap();
    assert_eq!(budget.usage().work - before, 2 + 1 + 2 + 3);

    let cancelled = CompilerControl::new(Default::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        retire_names(&cancelled, vec!["io"]).err(),
        Some(CompilerError::Cancelled)
    );
}
