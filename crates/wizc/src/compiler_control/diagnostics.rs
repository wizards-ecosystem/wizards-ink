use std::fmt;

use crate::diagnostics::{Applicability, Diagnostic, FixIt, Label, Severity, TextEdit};
use crate::span::Span;

use super::materialize::{Budget, copy_text, format_text, reserve_vec};
use super::{CompilerError, CompilerUsage, LOGICAL_NODE_BYTES};

pub(crate) fn new(
    meter: &(impl Budget + ?Sized),
    severity: Severity,
    code: &'static str,
    span: Span,
    message: fmt::Arguments<'_>,
) -> Result<Diagnostic, CompilerError> {
    new_with(meter, severity, code, span, || format_text(meter, message))
}

pub(crate) fn new_with(
    meter: &(impl Budget + ?Sized),
    severity: Severity,
    code: &'static str,
    span: Span,
    message: impl FnOnce() -> Result<String, CompilerError>,
) -> Result<Diagnostic, CompilerError> {
    meter.charge(CompilerUsage {
        work: 1,
        storage: LOGICAL_NODE_BYTES,
        diagnostics: 1,
        ..CompilerUsage::default()
    })?;
    let message = message()?;
    meter.poll()?;
    Ok(Diagnostic {
        code,
        severity,
        span,
        message,
        labels: Vec::new(),
        fixits: Vec::new(),
    })
}

fn record(meter: &(impl Budget + ?Sized)) -> Result<(), CompilerError> {
    meter.charge(CompilerUsage {
        work: 1,
        storage: LOGICAL_NODE_BYTES,
        ..CompilerUsage::default()
    })
}

pub(crate) fn text_edit(
    meter: &(impl Budget + ?Sized),
    span: Span,
    replacement: fmt::Arguments<'_>,
) -> Result<TextEdit, CompilerError> {
    record(meter)?;
    Ok(TextEdit {
        span,
        replacement: format_text(meter, replacement)?,
    })
}

pub(crate) fn push_fixit(
    meter: &(impl Budget + ?Sized),
    diagnostic: &mut Diagnostic,
    capacity: &mut u64,
    message: fmt::Arguments<'_>,
    edits: Vec<TextEdit>,
    applicability: Applicability,
) -> Result<(), CompilerError> {
    record(meter)?;
    let message = format_text(meter, message)?;
    let required = diagnostic
        .fixits
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    reserve_vec(meter, &mut diagnostic.fixits, capacity, required)?;
    diagnostic.fixits.push(FixIt {
        message,
        edits,
        applicability,
    });
    meter.poll()
}

pub(crate) fn copy(
    meter: &(impl Budget + ?Sized),
    diagnostic: &Diagnostic,
) -> Result<Diagnostic, CompilerError> {
    record(meter)?;
    let message = copy_text(meter, &diagnostic.message)?;
    let mut labels = Vec::new();
    let mut capacity = 0;
    reserve_vec(meter, &mut labels, &mut capacity, diagnostic.labels.len())?;
    for label in &diagnostic.labels {
        record(meter)?;
        labels.push(Label {
            span: label.span,
            message: copy_text(meter, &label.message)?,
        });
    }
    let mut fixits = Vec::new();
    let mut capacity = 0;
    reserve_vec(meter, &mut fixits, &mut capacity, diagnostic.fixits.len())?;
    for fixit in &diagnostic.fixits {
        record(meter)?;
        let message = copy_text(meter, &fixit.message)?;
        let mut edits = Vec::new();
        let mut capacity = 0;
        reserve_vec(meter, &mut edits, &mut capacity, fixit.edits.len())?;
        for edit in &fixit.edits {
            record(meter)?;
            edits.push(TextEdit {
                span: edit.span,
                replacement: copy_text(meter, &edit.replacement)?,
            });
        }
        fixits.push(FixIt {
            message,
            edits,
            applicability: fixit.applicability,
        });
    }
    meter.poll()?;
    Ok(Diagnostic {
        code: diagnostic.code,
        severity: diagnostic.severity,
        span: diagnostic.span,
        message,
        labels,
        fixits,
    })
}

#[cfg(test)]
mod tests;
