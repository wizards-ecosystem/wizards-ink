use std::fmt;

use crate::compiler_control::CompilerError;
use crate::diagnostics::{Applicability, Diagnostic, FixIt, Severity, TextEdit};
use crate::span::Span;

use super::PhaseMeter;

impl PhaseMeter<'_> {
    pub(crate) fn diagnostic(
        &self,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<Diagnostic, CompilerError> {
        crate::compiler_control::diagnostics::new(self, Severity::Error, code, span, message)
    }

    pub(crate) fn fixit(
        &self,
        diagnostic: &mut Diagnostic,
        logical_capacity: &mut u64,
        message: fmt::Arguments<'_>,
        edits: impl IntoIterator<Item = (Span, String)>,
        applicability: Applicability,
    ) -> Result<(), CompilerError> {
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
