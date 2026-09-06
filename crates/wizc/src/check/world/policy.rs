use crate::check::infer::TableStorage;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::types::materialize::{Controlled, Materializer, Ordinary};
use crate::compiler_control::diagnostics;
use crate::diagnostics::{Diagnostic, Severity};
use crate::naming::{self, NameClass};
use crate::span::Span;

pub(super) trait Policy: Materializer {
    type Diagnostics;

    fn diagnostic(
        &self,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &Self::Diagnostics,
        code: &'static str,
        span: Span,
        message: impl FnOnce() -> Result<String, Self::Error>,
    ) -> Result<(), Self::Error>;

    fn is_canonical(&self, name: &str, class: NameClass) -> Result<bool, Self::Error>;
    fn parse_trait(&self, name: &str) -> Result<Option<Trait>, Self::Error>;
    fn close_traits(&self, values: &[Trait]) -> Result<TraitSet, Self::Error>;
}

impl Policy for Controlled<'_> {
    type Diagnostics = TableStorage;

    fn diagnostic(
        &self,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &Self::Diagnostics,
        code: &'static str,
        span: Span,
        message: impl FnOnce() -> Result<String, Self::Error>,
    ) -> Result<(), Self::Error> {
        let diagnostic = diagnostics::new_with(self.0, Severity::Error, code, span, message)?;
        storage.append_diagnostic(self.0, diagnostics, diagnostic)
    }

    fn is_canonical(&self, name: &str, class: NameClass) -> Result<bool, Self::Error> {
        naming::is_canonical_in(self.0, name, class)
    }

    fn parse_trait(&self, name: &str) -> Result<Option<Trait>, Self::Error> {
        Trait::parse_in(self.0, name)
    }

    fn close_traits(&self, values: &[Trait]) -> Result<TraitSet, Self::Error> {
        traits::close_in(self.0, values)
    }
}

impl Policy for Ordinary {
    type Diagnostics = ();

    fn diagnostic(
        &self,
        diagnostics: &mut Vec<Diagnostic>,
        _: &Self::Diagnostics,
        code: &'static str,
        span: Span,
        message: impl FnOnce() -> Result<String, Self::Error>,
    ) -> Result<(), Self::Error> {
        diagnostics.push(Diagnostic::error(code, span, message()?));
        Ok(())
    }

    fn is_canonical(&self, name: &str, class: NameClass) -> Result<bool, Self::Error> {
        Ok(naming::is_canonical(name, class))
    }

    fn parse_trait(&self, name: &str) -> Result<Option<Trait>, Self::Error> {
        Ok(Trait::parse(name))
    }

    fn close_traits(&self, values: &[Trait]) -> Result<TraitSet, Self::Error> {
        Ok(traits::close(values.iter().copied()))
    }
}

#[cfg(test)]
mod tests;
