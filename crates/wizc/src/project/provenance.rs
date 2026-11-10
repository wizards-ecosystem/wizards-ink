use std::fmt;
use std::sync::Arc;

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::text_eq;
use crate::lower::Lowered;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::ModuleData;

pub(crate) struct AnalysisIdentity {
    name: Arc<str>,
    path: Arc<str>,
    source: Arc<str>,
    lexed: Arc<Lexed>,
    parsed: Arc<Parsed>,
    lowered: Arc<Lowered>,
}

impl AnalysisIdentity {
    pub(crate) fn new(
        name: Arc<str>,
        path: Arc<str>,
        source: Arc<str>,
        lexed: Arc<Lexed>,
        parsed: Arc<Parsed>,
        lowered: Arc<Lowered>,
    ) -> Self {
        Self {
            name,
            path,
            source,
            lexed,
            parsed,
            lowered,
        }
    }
}

impl fmt::Debug for AnalysisIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<analyzed module>")
    }
}

impl ModuleData {
    pub(crate) fn from_analysis(
        name: String,
        path: String,
        source: String,
        identity: AnalysisIdentity,
        standard: Option<&'static crate::standard::StandardSource>,
    ) -> Self {
        Self {
            name,
            path,
            source,
            lexed: Arc::clone(&identity.lexed),
            parsed: Arc::clone(&identity.parsed),
            lowered: Arc::clone(&identity.lowered),
            execution_identity: Arc::new(identity),
            standard,
            package: None,
        }
    }

    pub(super) fn validate_analysis(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        budget.work(1)?;
        let original = &self.execution_identity;
        if !text_eq(budget, &self.name, &original.name)?
            || !text_eq(budget, &self.path, &original.path)?
            || !text_eq(budget, &self.source, &original.source)?
        {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.work(3)?;
        let roots_match = Arc::ptr_eq(&self.lexed, &original.lexed)
            & Arc::ptr_eq(&self.parsed, &original.parsed)
            & Arc::ptr_eq(&self.lowered, &original.lowered);
        if !roots_match {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()
    }
}

#[cfg(test)]
mod tests;
