use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};

use super::retirement::retire_file_diagnostic;
use super::{At, FileDiagnostic, ProgramView};
use crate::compiler_control::materialize::{
    Budget, RetirementPermit, admit_collection_growth, reserve_map, reserve_vec, retire_collection,
    retire_owned_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Diagnostic;
use crate::project;
use crate::span::Span;

pub fn workspace_diagnostics_with_request<'a>(
    request: &CompilerRequest,
    programs: impl IntoIterator<Item = ProgramView<'a>>,
) -> Result<Vec<FileDiagnostic>, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    let mut found = Diagnostics::default();
    for program in programs {
        meter.work(1)?;
        let diagnostics = program.diagnostics_with_request(request)?;
        let has_shell = !diagnostics.is_empty();
        retire_collection(
            meter,
            diagnostics.into_iter(),
            has_shell,
            |meter, diagnostic| {
                let file = project::file_key_with_budget(meter, &diagnostic.file)?;
                let hash = fingerprint(meter, &file, &diagnostic)?;
                found.insert(meter, hash, file, diagnostic)
            },
        )?;
    }
    found.finish(meter)
}

#[derive(Default)]
struct Diagnostics {
    values: Vec<FileDiagnostic>,
    value_capacity: u64,
    files: Vec<String>,
    file_capacity: u64,
    buckets: HashMap<u64, Bucket>,
    bucket_capacity: u64,
}

#[derive(Default)]
struct Bucket {
    indices: Vec<usize>,
    capacity: u64,
}

impl Diagnostics {
    fn insert(
        &mut self,
        meter: &dyn Budget,
        hash: u64,
        file: String,
        diagnostic: FileDiagnostic,
    ) -> Result<(), CompilerError> {
        meter.lookup(8)?;
        if let Some(bucket) = self.buckets.get(&hash) {
            for index in &bucket.indices {
                meter.work(1)?;
                if same_identity(
                    meter,
                    &self.files[*index],
                    &self.values[*index],
                    &file,
                    &diagnostic,
                )? {
                    retire_owned_text(meter, file)?;
                    let retirement = retire_file_diagnostic(meter, &diagnostic);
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
            .ok_or_else(|| meter.overflow_error())?;
        admit_collection_growth(meter, self.value_capacity, required)?;
        reserve_vec(meter, &mut self.values, &mut self.value_capacity, required)?;
        admit_collection_growth(meter, self.file_capacity, required)?;
        reserve_vec(meter, &mut self.files, &mut self.file_capacity, required)?;
        meter.lookup(8)?;
        if !self.buckets.contains_key(&hash) {
            let required = self
                .buckets
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, self.bucket_capacity, required)?;
            reserve_map(
                meter,
                &mut self.buckets,
                &mut self.bucket_capacity,
                required,
            )?;
            meter.nodes(1)?;
            meter.lookup(8)?;
            let bucket = RetirementPermit::new(meter, 1)?.create(Bucket::default);
            self.buckets.insert(hash, bucket.into_inner());
        }
        meter.lookup(8)?;
        let bucket = self
            .buckets
            .get_mut(&hash)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let required = bucket
            .indices
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        admit_collection_growth(meter, bucket.capacity, required)?;
        reserve_vec(meter, &mut bucket.indices, &mut bucket.capacity, required)?;
        let index = self.values.len();
        let prepared = RetirementPermit::new(meter, 3)?.create(|| (file, diagnostic));
        let (file, diagnostic) = prepared.into_inner();
        bucket.indices.push(index);
        self.files.push(file);
        self.values.push(diagnostic);
        meter.poll()
    }

    fn finish(self, meter: &dyn Budget) -> Result<Vec<FileDiagnostic>, CompilerError> {
        let Self {
            values,
            value_capacity: _,
            files,
            file_capacity,
            buckets,
            bucket_capacity,
        } = self;
        retire_collection(
            meter,
            files.into_iter(),
            file_capacity != 0,
            |meter, file| retire_owned_text(meter, file),
        )?;
        retire_collection(
            meter,
            buckets.into_values(),
            bucket_capacity != 0,
            |meter, bucket| {
                retire_collection(
                    meter,
                    bucket.indices.into_iter(),
                    bucket.capacity != 0,
                    |_, _| Ok(()),
                )
            },
        )?;
        meter.poll()?;
        Ok(values)
    }
}

struct Fingerprint<'a> {
    meter: &'a dyn Budget,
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

fn fingerprint(
    meter: &dyn Budget,
    file: &str,
    found: &FileDiagnostic,
) -> Result<u64, CompilerError> {
    meter.work(1)?;
    let mut hash = Fingerprint {
        meter,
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
        meter.work(1)?;
        hash.span(label.span)?;
        hash.text(&label.message)?;
    }
    hash.count(diagnostic.fixits.len())?;
    for fixit in &diagnostic.fixits {
        meter.work(1)?;
        hash.text(&fixit.message)?;
        hash.number(fixit.applicability as u64)?;
        hash.count(fixit.edits.len())?;
        for edit in &fixit.edits {
            meter.work(1)?;
            hash.span(edit.span)?;
            hash.text(&edit.replacement)?;
        }
    }
    meter.work(1)?;
    let value = hash.state.finish();
    meter.poll()?;
    Ok(value)
}

fn same_scalar<T: Eq>(meter: &dyn Budget, left: T, right: T) -> Result<bool, CompilerError> {
    meter.work(1)?;
    Ok(left == right)
}

fn same_span(meter: &dyn Budget, left: Span, right: Span) -> Result<bool, CompilerError> {
    Ok(same_scalar(meter, left.start, right.start)? && same_scalar(meter, left.end, right.end)?)
}

fn same_at(meter: &dyn Budget, left: At, right: At) -> Result<bool, CompilerError> {
    Ok(
        same_scalar(meter, left.line, right.line)?
            && same_scalar(meter, left.column, right.column)?,
    )
}

fn same_identity(
    meter: &dyn Budget,
    left_file: &str,
    left: &FileDiagnostic,
    right_file: &str,
    right: &FileDiagnostic,
) -> Result<bool, CompilerError> {
    Ok(text_eq(meter, left_file, right_file)?
        && same_at(meter, left.start, right.start)?
        && same_at(meter, left.end, right.end)?
        && same_diagnostic(meter, &left.diagnostic, &right.diagnostic)?)
}

fn same_diagnostic(
    meter: &dyn Budget,
    left: &Diagnostic,
    right: &Diagnostic,
) -> Result<bool, CompilerError> {
    if !text_eq(meter, left.code, right.code)?
        || !same_scalar(meter, left.severity, right.severity)?
        || !same_span(meter, left.span, right.span)?
        || !text_eq(meter, &left.message, &right.message)?
        || !same_scalar(meter, left.labels.len(), right.labels.len())?
    {
        return Ok(false);
    }
    for (left, right) in left.labels.iter().zip(&right.labels) {
        meter.work(1)?;
        if !same_span(meter, left.span, right.span)?
            || !text_eq(meter, &left.message, &right.message)?
        {
            return Ok(false);
        }
    }
    if !same_scalar(meter, left.fixits.len(), right.fixits.len())? {
        return Ok(false);
    }
    for (left, right) in left.fixits.iter().zip(&right.fixits) {
        meter.work(1)?;
        if !text_eq(meter, &left.message, &right.message)?
            || !same_scalar(meter, left.applicability, right.applicability)?
            || !same_scalar(meter, left.edits.len(), right.edits.len())?
        {
            return Ok(false);
        }
        for (left, right) in left.edits.iter().zip(&right.edits) {
            meter.work(1)?;
            if !same_span(meter, left.span, right.span)?
                || !text_eq(meter, &left.replacement, &right.replacement)?
            {
                return Ok(false);
            }
        }
    }
    meter.poll()?;
    Ok(true)
}

#[cfg(test)]
mod tests;
