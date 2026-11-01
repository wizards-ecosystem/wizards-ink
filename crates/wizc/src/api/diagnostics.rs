use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};

use crate::compiler_control::materialize::{
    Budget, RetirementPermit, admit_collection_growth, reserve_map, reserve_vec, retire_collection,
    retire_owned_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Diagnostic;
use crate::project;
use crate::span::Span;

use super::retirement::retire_file_diagnostic;
use super::{At, FileDiagnostic, ProgramView};

#[derive(Default)]
struct Diagnostics {
    values: Vec<FileDiagnostic>,
    value_capacity: u64,
    files: Vec<String>,
    file_capacity: u64,
    buckets: HashMap<u64, Bucket>,
    bucket_capacity: u64,
}

impl Diagnostics {
    fn insert(
        &mut self,
        budget: &dyn Budget,
        hash: u64,
        file: String,
        diagnostic: FileDiagnostic,
    ) -> Result<(), CompilerError> {
        budget.lookup(8)?;
        if let Some(bucket) = self.buckets.get(&hash) {
            for index in &bucket.indices {
                budget.work(1)?;
                if same_identity(
                    budget,
                    &self.files[*index],
                    &self.values[*index],
                    &file,
                    &diagnostic,
                )? {
                    retire_owned_text(budget, file)?;
                    let retirement = retire_file_diagnostic(budget, &diagnostic);
                    drop(diagnostic);
                    retirement?;
                    return Ok(());
                }
            }
        }
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        admit_collection_growth(budget, self.value_capacity, required)?;
        reserve_vec(budget, &mut self.values, &mut self.value_capacity, required)?;
        admit_collection_growth(budget, self.file_capacity, required)?;
        reserve_vec(budget, &mut self.files, &mut self.file_capacity, required)?;
        budget.lookup(8)?;
        if !self.buckets.contains_key(&hash) {
            let required = self
                .buckets
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            admit_collection_growth(budget, self.bucket_capacity, required)?;
            reserve_map(
                budget,
                &mut self.buckets,
                &mut self.bucket_capacity,
                required,
            )?;
            budget.nodes(1)?;
            budget.lookup(8)?;
            let bucket = RetirementPermit::new(budget, 1)?.create(Bucket::default);
            self.buckets.insert(hash, bucket.into_inner());
        }
        budget.lookup(8)?;
        let bucket = self
            .buckets
            .get_mut(&hash)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let required = bucket
            .indices
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        admit_collection_growth(budget, bucket.capacity, required)?;
        reserve_vec(budget, &mut bucket.indices, &mut bucket.capacity, required)?;
        let index = self.values.len();
        let prepared = RetirementPermit::new(budget, 3)?.create(|| (file, diagnostic));
        let (file, diagnostic) = prepared.into_inner();
        bucket.indices.push(index);
        self.files.push(file);
        self.values.push(diagnostic);
        budget.poll()
    }

    fn finish(self, budget: &dyn Budget) -> Result<Vec<FileDiagnostic>, CompilerError> {
        let Self {
            values,
            value_capacity: _,
            files,
            file_capacity,
            buckets,
            bucket_capacity,
        } = self;
        retire_collection(
            budget,
            files.into_iter(),
            file_capacity != 0,
            |budget, file| retire_owned_text(budget, file),
        )?;
        retire_collection(
            budget,
            buckets.into_values(),
            bucket_capacity != 0,
            |budget, bucket| {
                retire_collection(
                    budget,
                    bucket.indices.into_iter(),
                    bucket.capacity != 0,
                    |_, _| Ok(()),
                )
            },
        )?;
        budget.poll()?;
        Ok(values)
    }
}

#[derive(Default)]
struct Bucket {
    indices: Vec<usize>,
    capacity: u64,
}

struct Fingerprint<'meter> {
    meter: &'meter dyn Budget,
    state: DefaultHasher,
}

impl Fingerprint<'_> {
    fn number(&mut self, value: u64) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        self.state.write_u64(value);
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), CompilerError> {
        self.number(u64::try_from(text.len()).map_err(|_| self.meter.overflow_error())?)?;
        for bytes in text.as_bytes().chunks(64) {
            self.meter.work(bytes.len() as u64)?;
            self.state.write(bytes);
        }
        Ok(())
    }

    fn span(&mut self, span: Span) -> Result<(), CompilerError> {
        self.number(u64::from(span.start))?;
        self.number(u64::from(span.end))
    }

    fn at(&mut self, at: At) -> Result<(), CompilerError> {
        self.number(u64::from(at.line))?;
        self.number(u64::from(at.column))
    }

    fn count(&mut self, count: usize) -> Result<(), CompilerError> {
        self.number(u64::try_from(count).map_err(|_| self.meter.overflow_error())?)
    }
}

pub fn workspace_diagnostics_with_request<'programs>(
    request: &CompilerRequest,
    programs: impl IntoIterator<Item = ProgramView<'programs>>,
) -> Result<Vec<FileDiagnostic>, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    let mut merged = Diagnostics::default();
    for program in programs {
        meter.work(1)?;
        let diagnostics = program.diagnostics_with_request(request)?;
        let allocated = !diagnostics.is_empty();
        retire_collection(
            meter,
            diagnostics.into_iter(),
            allocated,
            |budget, diagnostic| {
                let file = project::file_key_with_budget(budget, &diagnostic.file)?;
                let hash = fingerprint(budget, &file, &diagnostic)?;
                merged.insert(budget, hash, file, diagnostic)
            },
        )?;
    }
    merged.finish(meter)
}

fn same_identity(
    budget: &dyn Budget,
    left_file: &str,
    left: &FileDiagnostic,
    right_file: &str,
    right: &FileDiagnostic,
) -> Result<bool, CompilerError> {
    Ok(text_eq(budget, left_file, right_file)?
        && same_at(budget, left.start, right.start)?
        && same_at(budget, left.end, right.end)?
        && same_diagnostic(budget, &left.diagnostic, &right.diagnostic)?)
}

fn fingerprint(
    budget: &dyn Budget,
    file: &str,
    found: &FileDiagnostic,
) -> Result<u64, CompilerError> {
    budget.work(1)?;
    let mut hash = Fingerprint {
        meter: budget,
        state: DefaultHasher::new(),
    };
    hash.text(file)?;
    hash.at(found.start)?;
    hash.at(found.end)?;
    let diagnostic = &found.diagnostic;
    hash.text(diagnostic.code)?;
    hash.number(diagnostic.severity as u64)?;
    hash.span(diagnostic.span)?;
    hash.text(&diagnostic.message)?;
    hash.count(diagnostic.labels.len())?;
    for label in &diagnostic.labels {
        budget.work(1)?;
        hash.span(label.span)?;
        hash.text(&label.message)?;
    }
    hash.count(diagnostic.fixits.len())?;
    for fixit in &diagnostic.fixits {
        budget.work(1)?;
        hash.text(&fixit.message)?;
        hash.number(fixit.applicability as u64)?;
        hash.count(fixit.edits.len())?;
        for edit in &fixit.edits {
            budget.work(1)?;
            hash.span(edit.span)?;
            hash.text(&edit.replacement)?;
        }
    }
    budget.work(1)?;
    let value = hash.state.finish();
    budget.poll()?;
    Ok(value)
}

fn same_at(budget: &dyn Budget, left: At, right: At) -> Result<bool, CompilerError> {
    Ok(same_scalar(budget, left.line, right.line)?
        && same_scalar(budget, left.column, right.column)?)
}

fn same_diagnostic(
    budget: &dyn Budget,
    left: &Diagnostic,
    right: &Diagnostic,
) -> Result<bool, CompilerError> {
    if !text_eq(budget, left.code, right.code)?
        || !same_scalar(budget, left.severity, right.severity)?
        || !same_span(budget, left.span, right.span)?
        || !text_eq(budget, &left.message, &right.message)?
        || !same_scalar(budget, left.labels.len(), right.labels.len())?
    {
        return Ok(false);
    }
    for (left, right) in left.labels.iter().zip(&right.labels) {
        budget.work(1)?;
        if !same_span(budget, left.span, right.span)?
            || !text_eq(budget, &left.message, &right.message)?
        {
            return Ok(false);
        }
    }
    if !same_scalar(budget, left.fixits.len(), right.fixits.len())? {
        return Ok(false);
    }
    for (left, right) in left.fixits.iter().zip(&right.fixits) {
        budget.work(1)?;
        if !text_eq(budget, &left.message, &right.message)?
            || !same_scalar(budget, left.applicability, right.applicability)?
            || !same_scalar(budget, left.edits.len(), right.edits.len())?
        {
            return Ok(false);
        }
        for (left, right) in left.edits.iter().zip(&right.edits) {
            budget.work(1)?;
            if !same_span(budget, left.span, right.span)?
                || !text_eq(budget, &left.replacement, &right.replacement)?
            {
                return Ok(false);
            }
        }
    }
    budget.poll()?;
    Ok(true)
}

fn same_scalar<T: Copy + Eq>(
    budget: &dyn Budget,
    left: T,
    right: T,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    Ok(left == right)
}

fn same_span(budget: &dyn Budget, left: Span, right: Span) -> Result<bool, CompilerError> {
    Ok(same_scalar(budget, left.start, right.start)? && same_scalar(budget, left.end, right.end)?)
}

#[cfg(test)]
mod tests;
