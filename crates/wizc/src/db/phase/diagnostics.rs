use std::fmt;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;
use crate::span::Span;

use super::PhaseMeter;

impl PhaseMeter<'_> {
    pub(crate) fn diagnostic(
        &self,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<Diagnostic, CompilerError> {
        Budget::diagnostic(self, code, span, message)
    }
}
