use std::fmt;

use crate::compiler_control::{CompilerError, materialize};

use super::PhaseMeter;

impl PhaseMeter<'_> {
    pub(crate) fn copy_text(&self, text: &str) -> Result<String, CompilerError> {
        materialize::copy_text(self, text)
    }

    pub(crate) fn format_text(
        &self,
        arguments: fmt::Arguments<'_>,
    ) -> Result<String, CompilerError> {
        materialize::format_text(self, arguments)
    }
}
