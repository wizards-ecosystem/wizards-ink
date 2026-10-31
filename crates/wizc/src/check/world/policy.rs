use crate::check::infer::TableStorage;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{PreparedDiagnosticBatch, prepare_diagnostic};
use crate::check::types::materialize::Producer;
use crate::check::types::materialize::{Controlled, Ordinary};
use crate::check::types::{Ty, TypeNames};
use crate::diagnostics::{Applicability, Diagnostic, Label, Severity};
use crate::naming::{self, NameClass};
use crate::span::Span;
use std::fmt;

pub(super) struct OrdinaryDiagnosticBatch<'diagnostics> {
    diagnostics: &'diagnostics mut Vec<Diagnostic>,
    staged: Vec<Diagnostic>,
}

pub(super) trait Policy: Producer {
    type Diagnostics;
    type DiagnosticStaging;
    type PreparedDiagnostics<'policy>
    where
        Self: 'policy;

    fn diagnostic_staging(&self) -> Result<Self::DiagnosticStaging, Self::Error>;

    fn prepare_diagnostics<'policy>(
        &'policy self,
        diagnostics: &'policy mut Vec<Diagnostic>,
        storage: &'policy Self::Diagnostics,
        staged: Self::DiagnosticStaging,
    ) -> Result<Self::PreparedDiagnostics<'policy>, Self::Error>;

    fn commit_diagnostics<'policy>(
        &'policy self,
        prepared: Self::PreparedDiagnostics<'policy>,
    ) -> Result<(), Self::Error>;

    fn finish_diagnostic_staging<R: Copy>(
        &self,
        diagnostics: Self::DiagnosticStaging,
        result: Result<R, Self::Error>,
    ) -> Result<R, Self::Error>;

    fn reject_diagnostic_staging(
        &self,
        diagnostics: Self::DiagnosticStaging,
        error: Self::Error,
    ) -> Self::Error;

    fn staged_diagnostic(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error>;

    fn staged_diagnostic_with_fixit(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
        help: fmt::Arguments<'_>,
        applicability: Applicability,
    ) -> Result<(), Self::Error>;

    #[expect(
        clippy::too_many_arguments,
        reason = "diagnostic fields stay explicit across the policy boundary"
    )]
    fn staged_diagnostic_with_fixit_and_label(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
        help: fmt::Arguments<'_>,
        applicability: Applicability,
        label_span: Span,
        label: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error>;

    fn diagnostic(
        &self,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &Self::Diagnostics,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error>;

    fn missing_name_key(&self, start: u32) -> Result<String, Self::Error>;

    fn is_canonical(&self, name: &str, class: NameClass) -> Result<bool, Self::Error>;
    fn parse_trait(&self, name: &str) -> Result<Option<Trait>, Self::Error>;
    fn close_traits(&self, values: &[Trait]) -> Result<TraitSet, Self::Error>;

    fn holds_trait(
        &self,
        world: &super::World,
        from: crate::check::types::ModuleId,
        ty: &Ty,
        wanted: Trait,
        bounds: &[TraitSet],
    ) -> Result<bool, Self::Error>;

    fn type_text(&self, ty: &Ty, names: &dyn TypeNames) -> Result<String, Self::Error>;
}

pub(super) fn with_diagnostic_batch<M: Policy, R>(
    meter: &M,
    diagnostics: &mut Vec<Diagnostic>,
    storage: &M::Diagnostics,
    build: impl FnOnce(&mut M::DiagnosticStaging) -> Result<R, M::Error>,
) -> Result<R, M::Error> {
    let mut staged = meter.diagnostic_staging()?;
    let result = match build(&mut staged) {
        Ok(result) => result,
        Err(error) => return Err(meter.reject_diagnostic_staging(staged, error)),
    };
    let prepared = meter.prepare_diagnostics(diagnostics, storage, staged)?;
    meter.commit_diagnostics(prepared)?;
    Ok(result)
}

impl Policy for Controlled<'_> {
    type Diagnostics = TableStorage;
    type DiagnosticStaging = TransferredVec<Diagnostic>;
    type PreparedDiagnostics<'prepared_diagnostic_batch>
        = PreparedDiagnosticBatch<'prepared_diagnostic_batch>
    where
        Self: 'prepared_diagnostic_batch;

    fn diagnostic_staging(&self) -> Result<Self::DiagnosticStaging, Self::Error> {
        TransferredVec::new(self.0)
    }

    fn prepare_diagnostics<'controlled>(
        &'controlled self,
        diagnostics: &'controlled mut Vec<Diagnostic>,
        storage: &'controlled Self::Diagnostics,
        staged: Self::DiagnosticStaging,
    ) -> Result<Self::PreparedDiagnostics<'controlled>, Self::Error> {
        storage.prepare_diagnostic_batch(self.0, diagnostics, staged.finish())
    }

    fn commit_diagnostics<'controlled>(
        &'controlled self,
        prepared: Self::PreparedDiagnostics<'controlled>,
    ) -> Result<(), Self::Error> {
        prepared.commit()
    }

    fn finish_diagnostic_staging<R: Copy>(
        &self,
        diagnostics: Self::DiagnosticStaging,
        result: Result<R, Self::Error>,
    ) -> Result<R, Self::Error> {
        diagnostics.finish().finish_in(self.0, result)
    }

    fn reject_diagnostic_staging(
        &self,
        diagnostics: Self::DiagnosticStaging,
        error: Self::Error,
    ) -> Self::Error {
        diagnostics.finish().reject_in(self.0, error)
    }

    fn staged_diagnostic(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error> {
        let producer = prepare_diagnostic(self.0, Severity::Error, code, span)?;
        diagnostics.try_push_with(self.0, || producer.create(message))
    }

    fn staged_diagnostic_with_fixit(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
        help: fmt::Arguments<'_>,
        applicability: Applicability,
    ) -> Result<(), Self::Error> {
        let diagnostic =
            prepare_diagnostic(self.0, Severity::Error, code, span)?.create(message)?;
        let mut fixit_capacity = 0;
        let diagnostic = diagnostic.try_continue(self.0, |diagnostic| {
            let edits = crate::compiler_control::diagnostics::new_edits(self.0)?;
            crate::compiler_control::diagnostics::push_fixit(
                self.0,
                diagnostic,
                &mut fixit_capacity,
                help,
                edits,
                applicability,
            )
        })?;
        diagnostics.push(self.0, diagnostic)
    }

    fn staged_diagnostic_with_fixit_and_label(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
        help: fmt::Arguments<'_>,
        applicability: Applicability,
        label_span: Span,
        label: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error> {
        let diagnostic =
            prepare_diagnostic(self.0, Severity::Error, code, span)?.create(message)?;
        let mut fixit_capacity = 0;
        let mut label_capacity = 0;
        let diagnostic = diagnostic.try_continue(self.0, |diagnostic| {
            let edits = crate::compiler_control::diagnostics::new_edits(self.0)?;
            crate::compiler_control::diagnostics::push_fixit(
                self.0,
                diagnostic,
                &mut fixit_capacity,
                help,
                edits,
                applicability,
            )?;
            crate::compiler_control::diagnostics::push_label(
                self.0,
                diagnostic,
                &mut label_capacity,
                label_span,
                label,
            )
        })?;
        diagnostics.push(self.0, diagnostic)
    }

    fn diagnostic(
        &self,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &Self::Diagnostics,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error> {
        let producer = prepare_diagnostic(self.0, Severity::Error, code, span)?;
        let prepared = storage.prepare_diagnostic(self.0, diagnostics)?;
        prepared.publish(producer.create(message)?)
    }

    fn missing_name_key(&self, start: u32) -> Result<String, Self::Error> {
        crate::compiler_control::materialize::format_text(self.0, format_args!("\0{start}"))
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

    fn holds_trait(
        &self,
        world: &super::World,
        from: crate::check::types::ModuleId,
        ty: &Ty,
        wanted: Trait,
        bounds: &[TraitSet],
    ) -> Result<bool, Self::Error> {
        traits::holds_from_in(self.0, world, from, ty, wanted, bounds)
    }

    fn type_text(&self, ty: &Ty, names: &dyn TypeNames) -> Result<String, Self::Error> {
        crate::check::types::with_display_in(ty, names, self.0, |shown| {
            crate::compiler_control::materialize::copy_text(self.0, shown)
        })
    }
}

impl Policy for Ordinary {
    type Diagnostics = ();
    type DiagnosticStaging = Vec<Diagnostic>;
    type PreparedDiagnostics<'ordinary_diagnostic_batch>
        = OrdinaryDiagnosticBatch<'ordinary_diagnostic_batch>
    where
        Self: 'ordinary_diagnostic_batch;

    fn diagnostic_staging(&self) -> Result<Self::DiagnosticStaging, Self::Error> {
        Ok(Vec::new())
    }

    fn prepare_diagnostics<'ordinary>(
        &'ordinary self,
        diagnostics: &'ordinary mut Vec<Diagnostic>,
        _: &'ordinary Self::Diagnostics,
        staged: Self::DiagnosticStaging,
    ) -> Result<Self::PreparedDiagnostics<'ordinary>, Self::Error> {
        diagnostics.reserve(staged.len());
        Ok(OrdinaryDiagnosticBatch {
            diagnostics,
            staged,
        })
    }

    fn commit_diagnostics<'ordinary>(
        &'ordinary self,
        mut prepared: Self::PreparedDiagnostics<'ordinary>,
    ) -> Result<(), Self::Error> {
        prepared.diagnostics.append(&mut prepared.staged);
        Ok(())
    }

    fn finish_diagnostic_staging<R: Copy>(
        &self,
        diagnostics: Self::DiagnosticStaging,
        result: Result<R, Self::Error>,
    ) -> Result<R, Self::Error> {
        drop(diagnostics);
        result
    }

    fn reject_diagnostic_staging(
        &self,
        diagnostics: Self::DiagnosticStaging,
        error: Self::Error,
    ) -> Self::Error {
        drop(diagnostics);
        match error {}
    }

    fn staged_diagnostic(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error> {
        diagnostics.push(Diagnostic::error(code, span, fmt::format(message)));
        Ok(())
    }

    fn staged_diagnostic_with_fixit(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
        help: fmt::Arguments<'_>,
        applicability: Applicability,
    ) -> Result<(), Self::Error> {
        diagnostics.push(
            Diagnostic::error(code, span, fmt::format(message)).with_fixit(
                fmt::format(help),
                Vec::new(),
                applicability,
            ),
        );
        Ok(())
    }

    fn staged_diagnostic_with_fixit_and_label(
        &self,
        diagnostics: &mut Self::DiagnosticStaging,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
        help: fmt::Arguments<'_>,
        applicability: Applicability,
        label_span: Span,
        label: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error> {
        let mut diagnostic = Diagnostic::error(code, span, fmt::format(message)).with_fixit(
            fmt::format(help),
            Vec::new(),
            applicability,
        );
        diagnostic.labels.push(Label {
            span: label_span,
            message: fmt::format(label),
        });
        diagnostics.push(diagnostic);
        Ok(())
    }

    fn diagnostic(
        &self,
        diagnostics: &mut Vec<Diagnostic>,
        _: &Self::Diagnostics,
        code: &'static str,
        span: Span,
        message: fmt::Arguments<'_>,
    ) -> Result<(), Self::Error> {
        diagnostics.push(Diagnostic::error(code, span, fmt::format(message)));
        Ok(())
    }

    fn missing_name_key(&self, start: u32) -> Result<String, Self::Error> {
        Ok(fmt::format(format_args!("\0{start}")))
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

    fn holds_trait(
        &self,
        world: &super::World,
        from: crate::check::types::ModuleId,
        ty: &Ty,
        wanted: Trait,
        bounds: &[TraitSet],
    ) -> Result<bool, Self::Error> {
        Ok(traits::holds_from_ordinary(world, from, ty, wanted, bounds))
    }

    fn type_text(&self, ty: &Ty, names: &dyn TypeNames) -> Result<String, Self::Error> {
        Ok(crate::check::types::display(ty, names))
    }
}

#[cfg(test)]
mod tests;
