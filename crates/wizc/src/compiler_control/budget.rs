use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::diagnostics::{Applicability, Diagnostic, FixIt, Severity, TextEdit};
use crate::span::Span;

use super::{CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, canonical_sort_work};

/// How many speculations are open. While one is, a diagnostic is not charged: the outermost
/// commit charges what it keeps.
#[derive(Default)]
pub(crate) struct SpeculationDepth(AtomicU32);

pub(crate) trait Budget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError>;
    fn poll(&self) -> Result<(), CompilerError>;
    fn stop_error(&self, error: CompilerError) -> CompilerError;
    fn overflow_error(&self) -> CompilerError;
    /// The depth this budget's request keeps, or `None` for a budget that never speculates.
    fn speculation(&self) -> Option<&SpeculationDepth>;

    fn enter_speculation(&self) {
        self.speculation()
            .expect("a budget that speculates")
            .0
            .fetch_add(1, Ordering::Relaxed);
    }

    fn leave_speculation(&self) {
        self.speculation()
            .expect("a budget that speculates")
            .0
            .fetch_sub(1, Ordering::Relaxed);
    }

    fn speculating(&self) -> bool {
        self.speculation()
            .is_some_and(|depth| depth.0.load(Ordering::Relaxed) != 0)
    }

    /// Whether a speculation encloses the innermost open one, so what that one keeps is not yet the answer's.
    fn encloses_speculation(&self) -> bool {
        self.speculation()
            .is_some_and(|depth| depth.0.load(Ordering::Relaxed) > 1)
    }

    fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            work,
            ..CompilerUsage::default()
        })
    }

    /// Prepays bounded retirement before its owner exists.
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.work(work)
    }

    fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            storage,
            ..CompilerUsage::default()
        })
    }

    fn nodes(&self, count: u64) -> Result<(), CompilerError> {
        self.storage(
            count
                .checked_mul(LOGICAL_NODE_BYTES)
                .ok_or_else(|| self.overflow_error())?,
        )
    }

    fn lookup(&self, key_bytes: u64) -> Result<(), CompilerError> {
        self.work(
            key_bytes
                .checked_add(1)
                .ok_or_else(|| self.overflow_error())?,
        )
    }

    fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.work(canonical_sort_work(items, key_bytes).ok_or_else(|| self.overflow_error())?)
    }

    fn copy_text(&self, text: &str) -> Result<String, CompilerError> {
        super::materialize::copy_text(self, text)
    }

    fn format_text(&self, arguments: fmt::Arguments<'_>) -> Result<String, CompilerError> {
        super::materialize::format_text(self, arguments)
    }

    fn reserve_vec<T>(
        &self,
        values: &mut Vec<T>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError>
    where
        Self: Sized,
    {
        super::materialize::reserve_vec(self, values, logical_capacity, required)
    }

    fn diagnostic(
        &self,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<Diagnostic, CompilerError> {
        super::diagnostics::new(self, Severity::Error, code, span, message)
    }

    fn fixit(
        &self,
        diagnostic: &mut Diagnostic,
        logical_capacity: &mut u64,
        message: fmt::Arguments<'_>,
        edits: impl IntoIterator<Item = (Span, String)>,
        applicability: Applicability,
    ) -> Result<(), CompilerError>
    where
        Self: Sized,
    {
        self.nodes(1)?;
        let required = diagnostic
            .fixits
            .len()
            .checked_add(1)
            .ok_or_else(|| self.overflow_error())?;
        self.reserve_vec(&mut diagnostic.fixits, logical_capacity, required)?;
        let message = self.format_text(message)?;
        let mut values = Vec::new();
        let mut capacity = 0;
        for (span, replacement) in edits {
            self.work(1)?;
            self.nodes(1)?;
            let required = values
                .len()
                .checked_add(1)
                .ok_or_else(|| self.overflow_error())?;
            self.reserve_vec(&mut values, &mut capacity, required)?;
            values.push(TextEdit { span, replacement });
        }
        diagnostic.fixits.push(FixIt {
            message,
            edits: values,
            applicability,
        });
        self.poll()
    }
}
