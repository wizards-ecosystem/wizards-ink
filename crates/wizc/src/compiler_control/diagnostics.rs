use std::fmt;

use crate::diagnostics::{Applicability, Diagnostic, FixIt, Label, Severity, TextEdit};
use crate::span::Span;

use super::materialize::{Budget, Prepaid, RetirementPermit, copy_text, format_text, reserve_vec};
use super::{CompilerError, CompilerUsage, LOGICAL_NODE_BYTES};

pub(crate) const EMPTY_DIAGNOSTIC_RETIREMENT: u64 = 4;
const LABEL_RETIREMENT: u64 = 2;
const EDIT_LIST_RETIREMENT: u64 = 1;
const TEXT_EDIT_RETIREMENT: u64 = 2;
const FIXIT_RECORD_AND_MESSAGE_RETIREMENT: u64 = 2;

pub(crate) fn copy(
    meter: &(impl Budget + ?Sized),
    diagnostic: &Diagnostic,
) -> Result<Diagnostic, CompilerError> {
    record(meter)?;
    let mut copied =
        RetirementPermit::new(meter, EMPTY_DIAGNOSTIC_RETIREMENT)?.try_create(|| {
            Ok::<_, CompilerError>(Diagnostic {
                code: diagnostic.code,
                severity: diagnostic.severity,
                span: diagnostic.span,
                message: copy_text(meter, &diagnostic.message)?,
                labels: Vec::new(),
                fixits: Vec::new(),
            })
        })?;
    let mut label_capacity = 0;
    for label in &diagnostic.labels {
        push_label(
            meter,
            copied.as_mut(),
            &mut label_capacity,
            label.span,
            format_args!("{}", label.message),
        )?;
    }
    let mut fixit_capacity = 0;
    for fixit in &diagnostic.fixits {
        let mut edits = new_edits(meter)?;
        let mut edit_capacity = 0;
        for edit in &fixit.edits {
            push_edit(
                meter,
                &mut edits,
                &mut edit_capacity,
                edit.span,
                format_args!("{}", edit.replacement),
            )?;
        }
        push_fixit(
            meter,
            copied.as_mut(),
            &mut fixit_capacity,
            format_args!("{}", fixit.message),
            edits,
            fixit.applicability,
        )?;
    }
    meter.poll()?;
    Ok(copied.into_inner())
}

pub(crate) fn new_edits(
    meter: &(impl Budget + ?Sized),
) -> Result<Prepaid<Vec<TextEdit>>, CompilerError> {
    Ok(RetirementPermit::new(meter, EDIT_LIST_RETIREMENT)?.create(Vec::new))
}

pub(crate) fn push_edit(
    meter: &(impl Budget + ?Sized),
    edits: &mut Prepaid<Vec<TextEdit>>,
    capacity: &mut u64,
    span: Span,
    replacement: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let required = edits
        .as_mut()
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    let mut next_capacity = *capacity;
    reserve_vec(meter, edits.as_mut(), &mut next_capacity, required)?;
    record(meter)?;
    let edit = match RetirementPermit::new(meter, TEXT_EDIT_RETIREMENT)?.try_create(|| {
        Ok::<_, CompilerError>(TextEdit {
            span,
            replacement: format_text(meter, replacement)?,
        })
    }) {
        Ok(edit) => edit,
        Err(error) => {
            meter.poll()?;
            return Err(error);
        }
    };
    meter.poll()?;
    edits.as_mut().push(edit.into_inner());
    *capacity = next_capacity;
    Ok(())
}

pub(crate) fn push_label(
    meter: &(impl Budget + ?Sized),
    diagnostic: &mut Diagnostic,
    capacity: &mut u64,
    span: Span,
    message: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let required = diagnostic
        .labels
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    let mut next_capacity = *capacity;
    reserve_vec(meter, &mut diagnostic.labels, &mut next_capacity, required)?;
    record(meter)?;
    let label = match RetirementPermit::new(meter, LABEL_RETIREMENT)?.try_create(|| {
        Ok::<_, CompilerError>(Label {
            span,
            message: format_text(meter, message)?,
        })
    }) {
        Ok(label) => label,
        Err(error) => {
            meter.poll()?;
            return Err(error);
        }
    };
    meter.poll()?;
    diagnostic.labels.push(label.into_inner());
    *capacity = next_capacity;
    Ok(())
}

pub(crate) fn push_fixit(
    meter: &(impl Budget + ?Sized),
    diagnostic: &mut Diagnostic,
    capacity: &mut u64,
    message: fmt::Arguments<'_>,
    edits: Prepaid<Vec<TextEdit>>,
    applicability: Applicability,
) -> Result<(), CompilerError> {
    let required = diagnostic
        .fixits
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    let mut next_capacity = *capacity;
    reserve_vec(meter, &mut diagnostic.fixits, &mut next_capacity, required)?;
    record(meter)?;
    let fixit =
        match RetirementPermit::new(meter, FIXIT_RECORD_AND_MESSAGE_RETIREMENT)?.try_create(|| {
            Ok::<_, CompilerError>(FixIt {
                message: format_text(meter, message)?,
                edits: edits.into_inner(),
                applicability,
            })
        }) {
            Ok(fixit) => fixit,
            Err(error) => {
                meter.poll()?;
                return Err(error);
            }
        };
    meter.poll()?;
    diagnostic.fixits.push(fixit.into_inner());
    *capacity = next_capacity;
    Ok(())
}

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
    let diagnostic =
        match RetirementPermit::new(meter, EMPTY_DIAGNOSTIC_RETIREMENT)?.try_create(|| {
            Ok::<_, CompilerError>(Diagnostic {
                code,
                severity,
                span,
                message: message()?,
                labels: Vec::new(),
                fixits: Vec::new(),
            })
        }) {
            Ok(diagnostic) => diagnostic,
            Err(error) => {
                meter.poll()?;
                return Err(error);
            }
        };
    meter.poll()?;
    Ok(diagnostic.into_inner())
}

fn record(meter: &(impl Budget + ?Sized)) -> Result<(), CompilerError> {
    meter.charge(CompilerUsage {
        work: 1,
        storage: LOGICAL_NODE_BYTES,
        ..CompilerUsage::default()
    })
}

#[cfg(test)]
mod tests;
