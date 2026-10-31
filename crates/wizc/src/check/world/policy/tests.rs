use super::*;

use std::fmt;

use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};

struct PanicMessage;

impl fmt::Display for PanicMessage {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        panic!("a refused diagnostic must not build its message")
    }
}

struct CancelMessage<'cancellation_handle>(
    &'cancellation_handle crate::compiler_control::CancellationHandle,
);

impl fmt::Display for CancelMessage<'_> {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.cancel();
        Ok(())
    }
}

fn control(work: u64, storage: u64, diagnostics: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            diagnostics,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn shared_diagnostic_bank_keeps_capacity_across_producers() {
    let budget = control(39, 404, 5);
    let meter = Controlled(&budget);
    let bank = TableStorage::default();
    let mut diagnostics = Vec::new();
    for index in 0..5 {
        meter
            .diagnostic(
                &mut diagnostics,
                &bank,
                "test",
                Span::new(index, index),
                format_args!("x"),
            )
            .unwrap();
    }
    assert_eq!(diagnostics.len(), 5);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 39,
            storage: 404,
            diagnostics: 5,
            ..CompilerUsage::default()
        }
    );
    let mut ordinary_diagnostics = Vec::new();
    Ordinary
        .diagnostic(
            &mut ordinary_diagnostics,
            &(),
            "test",
            Span::new(0, 0),
            format_args!("x"),
        )
        .unwrap();
    assert_eq!(ordinary_diagnostics[0], diagnostics[0]);
    for (work, storage) in [(38, 404), (39, 403)] {
        let limited = control(work, storage, 5);
        let meter = Controlled(&limited);
        let bank = TableStorage::default();
        let mut diagnostics = Vec::new();
        for index in 0..4 {
            meter
                .diagnostic(
                    &mut diagnostics,
                    &bank,
                    "test",
                    Span::new(index, index),
                    format_args!("x"),
                )
                .unwrap();
        }
        assert!(matches!(
            meter.diagnostic(
                &mut diagnostics,
                &bank,
                "test",
                Span::new(4, 4),
                format_args!("x")
            ),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(diagnostics.len(), 4);
    }
}

#[test]
fn diagnostic_quota_precedes_message_and_final_cancellation_precedes_append() {
    let budget = control(10, 100, 0);
    let mut diagnostics = Vec::new();
    let bank = TableStorage::default();
    assert!(matches!(
        Controlled(&budget).diagnostic(
            &mut diagnostics,
            &bank,
            "test",
            Span::new(0, 0),
            format_args!("{PanicMessage}"),
        ),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(budget.usage(), CompilerUsage::default());
    assert!(diagnostics.is_empty());

    let cancelled = control(10, 100, 1);
    let handle = cancelled.cancel_handle();
    assert!(matches!(
        Controlled(&cancelled).diagnostic(
            &mut diagnostics,
            &bank,
            "test",
            Span::new(0, 0),
            format_args!("{}", CancelMessage(&handle)),
        ),
        Err(CompilerError::Cancelled)
    ));
    assert!(diagnostics.is_empty());
    assert_eq!(
        cancelled.usage(),
        CompilerUsage {
            work: 6,
            storage: 96,
            diagnostics: 1,
            ..CompilerUsage::default()
        }
    );
}
