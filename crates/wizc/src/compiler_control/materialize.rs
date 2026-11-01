use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher, Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{
    CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES, canonical_sort_work,
    logical_capacity_growth,
};

pub(crate) const AGGREGATE_RETIREMENT_WORK: u64 = 1;
pub(crate) const COLLECTION_ELEMENT_RETIREMENT_WORK: u64 = 1;
pub(crate) const COLLECTION_SHELL_RETIREMENT_WORK: u64 = 1;
pub(crate) const TEXT_RETIREMENT_WORK: u64 = 1;

pub(crate) trait Budget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError>;
    fn poll(&self) -> Result<(), CompilerError>;
    fn stop_error(&self, error: CompilerError) -> CompilerError;
    fn overflow_error(&self) -> CompilerError;

    fn work(&self, work: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            work,
            ..CompilerUsage::default()
        })
    }

    /// Prepays bounded retirement before its owner exists.
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.work(work)
    }

    fn storage(&self, storage: u64) -> Result<(), CompilerError> {
        self.charge(CompilerUsage {
            storage,
            ..CompilerUsage::default()
        })
    }

    fn nodes(&self, count: u64) -> Result<(), CompilerError> {
        self.storage(
            count
                .checked_mul(LOGICAL_NODE_BYTES)
                .ok_or_else(|| self.overflow_error())?,
        )
    }

    fn lookup(&self, key_bytes: u64) -> Result<(), CompilerError> {
        self.work(
            key_bytes
                .checked_add(1)
                .ok_or_else(|| self.overflow_error())?,
        )
    }

    fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.work(canonical_sort_work(items, key_bytes).ok_or_else(|| self.overflow_error())?)
    }
}

#[must_use]
pub(crate) struct RetirementPermit(());

impl RetirementPermit {
    pub(crate) fn new(meter: &(impl Budget + ?Sized), work: u64) -> Result<Self, CompilerError> {
        meter.admit_retirement(work)?;
        meter.poll()?;
        Ok(Self(()))
    }

    pub(crate) fn create<T>(self, make: impl FnOnce() -> T) -> Prepaid<T> {
        Prepaid(make())
    }

    pub(crate) fn try_create<T, E>(
        self,
        make: impl FnOnce() -> Result<T, E>,
    ) -> Result<Prepaid<T>, E> {
        make().map(Prepaid)
    }
}

#[must_use]
pub(crate) struct Prepaid<T>(T);

impl<T> Prepaid<T> {
    pub(crate) fn as_ref(&self) -> &T {
        &self.0
    }

    pub(crate) fn as_mut(&mut self) -> &mut T {
        &mut self.0
    }

    pub(crate) fn into_inner(self) -> T {
        self.0
    }
}

pub(super) struct InvalidateOnDrop<'meter, M: Budget + ?Sized> {
    meter: &'meter M,
    armed: bool,
}

impl<'meter, M: Budget + ?Sized> InvalidateOnDrop<'meter, M> {
    pub(super) fn new(meter: &'meter M) -> Self {
        Self { meter, armed: true }
    }

    pub(super) fn disarm(mut self) {
        self.armed = false;
    }
}

impl<M: Budget + ?Sized> Drop for InvalidateOnDrop<'_, M> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| {
            self.meter.stop_error(CompilerError::Invalidated);
        }));
    }
}

#[derive(Default)]
pub(crate) struct PrepaidTextBuffer {
    value: String,
    logical_capacity: u64,
}

impl PrepaidTextBuffer {
    pub(crate) fn append(
        &mut self,
        meter: &(impl Budget + ?Sized),
        text: &str,
    ) -> Result<(), CompilerError> {
        append_prepaid_text(meter, &mut self.value, &mut self.logical_capacity, text)
    }

    pub(crate) fn append_format(
        &mut self,
        meter: &(impl Budget + ?Sized),
        arguments: fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        meter.poll()?;
        let mut output = PrepaidTextBufferWriter {
            meter,
            output: self,
            error: None,
        };
        let formatted = run_external_callback(meter, || fmt::write(&mut output, arguments));
        finish_format(meter, formatted, output.error.as_ref())
    }

    pub(crate) fn into_inner(self) -> String {
        self.value
    }
}

struct PrepaidTextBufferWriter<'meter, M: ?Sized> {
    meter: &'meter M,
    output: &'meter mut PrepaidTextBuffer,
    error: Option<CompilerError>,
}

impl<M: Budget + ?Sized> fmt::Write for PrepaidTextBufferWriter<'_, M> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.error.is_some() {
            return Err(fmt::Error);
        }
        match self.output.append(self.meter, text) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.error = Some(error);
                Err(fmt::Error)
            }
        }
    }
}

struct TextWriter<'meter, M: ?Sized> {
    meter: &'meter M,
    output: &'meter mut String,
    logical_capacity: &'meter mut u64,
    error: Option<CompilerError>,
}

impl<M: Budget + ?Sized> fmt::Write for TextWriter<'_, M> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.error.is_some() {
            return Err(fmt::Error);
        }
        match append_text(self.meter, self.output, self.logical_capacity, text) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.error = Some(error);
                Err(fmt::Error)
            }
        }
    }
}

pub(crate) fn hash_text(
    budget: &dyn Budget,
    state: &mut impl Hasher,
    text: &str,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    state.write_u64(u64_len(budget, text.len())?);
    for chunk in text.as_bytes().chunks(64) {
        budget.work(u64_len(budget, chunk.len())?)?;
        state.write(chunk);
    }
    Ok(())
}

pub(crate) fn u64_len(meter: &(impl Budget + ?Sized), length: usize) -> Result<u64, CompilerError> {
    u64::try_from(length).map_err(|_| meter.overflow_error())
}

pub(crate) fn push_admitting_shell<T>(
    meter: &(impl Budget + ?Sized),
    values: &mut Vec<T>,
    logical_capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let required = next_len(meter, values.len())?;
    admit_collection_growth(meter, *logical_capacity, required)?;
    push_after_shell_admitted_at(meter, values, logical_capacity, required, value)
}

pub(crate) fn admit_collection_growth(
    meter: &(impl Budget + ?Sized),
    logical_capacity: u64,
    required: usize,
) -> Result<(), CompilerError> {
    if logical_capacity == 0 && required != 0 {
        meter.work(COLLECTION_SHELL_RETIREMENT_WORK)?;
    }
    Ok(())
}

pub(crate) fn push_after_shell_admitted<T>(
    meter: &(impl Budget + ?Sized),
    values: &mut Vec<T>,
    logical_capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let required = next_len(meter, values.len())?;
    push_after_shell_admitted_at(meter, values, logical_capacity, required, value)
}

pub(crate) fn reserve_next<T>(
    meter: &(impl Budget + ?Sized),
    values: &mut Vec<T>,
    logical_capacity: &mut u64,
) -> Result<(), CompilerError> {
    let required = next_len(meter, values.len())?;
    reserve_vec(meter, values, logical_capacity, required)
}

pub(crate) fn reserve_vec<T>(
    meter: &(impl Budget + ?Sized),
    values: &mut Vec<T>,
    logical_capacity: &mut u64,
    required: usize,
) -> Result<(), CompilerError> {
    let (next, additional) = reserve(meter, values.len(), *logical_capacity, required)?;
    values
        .try_reserve_exact(additional)
        .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
    *logical_capacity = next;
    meter.poll()
}

pub(crate) fn next_len(
    meter: &(impl Budget + ?Sized),
    length: usize,
) -> Result<usize, CompilerError> {
    length.checked_add(1).ok_or_else(|| meter.overflow_error())
}

pub(crate) fn reserve_map<K: Eq + Hash, V>(
    meter: &(impl Budget + ?Sized),
    values: &mut HashMap<K, V>,
    logical_capacity: &mut u64,
    required: usize,
) -> Result<(), CompilerError> {
    let (next, additional) = reserve(meter, values.len(), *logical_capacity, required)?;
    values
        .try_reserve(additional)
        .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
    *logical_capacity = next;
    meter.poll()
}

pub(crate) fn reserve_set<T: Eq + Hash, S: BuildHasher>(
    meter: &(impl Budget + ?Sized),
    values: &mut HashSet<T, S>,
    logical_capacity: &mut u64,
    required: usize,
) -> Result<(), CompilerError> {
    let (next, additional) = reserve(meter, values.len(), *logical_capacity, required)?;
    values
        .try_reserve(additional)
        .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
    *logical_capacity = next;
    meter.poll()
}

pub(crate) fn append_prepaid_text(
    meter: &(impl Budget + ?Sized),
    output: &mut String,
    logical_capacity: &mut u64,
    text: &str,
) -> Result<(), CompilerError> {
    let retirement = CompilerUsage {
        work: if *logical_capacity == 0 && !text.is_empty() {
            TEXT_RETIREMENT_WORK
        } else {
            0
        },
        ..CompilerUsage::default()
    };
    append_text_with_charge(meter, output, logical_capacity, text, retirement)
}

pub(super) fn append_bytes_with_charge(
    meter: &(impl Budget + ?Sized),
    output: &mut Vec<u8>,
    logical_capacity: &mut u64,
    bytes: &[u8],
    charge: CompilerUsage,
) -> Result<(), CompilerError> {
    let (next, additional) =
        admit_append(meter, output.len(), *logical_capacity, bytes.len(), charge)?;
    output
        .try_reserve_exact(additional)
        .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
    *logical_capacity = next;
    output.extend_from_slice(bytes);
    meter.poll()
}

pub(crate) fn copy_text(
    meter: &(impl Budget + ?Sized),
    text: &str,
) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut logical_capacity = 0;
    append_text(meter, &mut output, &mut logical_capacity, text)?;
    Ok(output)
}

pub(crate) fn append_text(
    meter: &(impl Budget + ?Sized),
    output: &mut String,
    logical_capacity: &mut u64,
    text: &str,
) -> Result<(), CompilerError> {
    append_text_with_charge(
        meter,
        output,
        logical_capacity,
        text,
        CompilerUsage::default(),
    )
}

pub(super) fn append_text_with_charge(
    meter: &(impl Budget + ?Sized),
    output: &mut String,
    logical_capacity: &mut u64,
    text: &str,
    charge: CompilerUsage,
) -> Result<(), CompilerError> {
    let (next, additional) =
        admit_append(meter, output.len(), *logical_capacity, text.len(), charge)?;
    output
        .try_reserve_exact(additional)
        .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
    *logical_capacity = next;
    output.push_str(text);
    meter.poll()
}

pub(crate) fn copy_prepaid_text(
    meter: &(impl Budget + ?Sized),
    text: &str,
) -> Result<String, CompilerError> {
    let mut output = PrepaidTextBuffer::default();
    output.append(meter, text)?;
    Ok(output.into_inner())
}

pub(crate) fn format_prepaid_text(
    meter: &(impl Budget + ?Sized),
    arguments: fmt::Arguments<'_>,
) -> Result<String, CompilerError> {
    let mut output = PrepaidTextBuffer::default();
    output.append_format(meter, arguments)?;
    Ok(output.into_inner())
}

pub(crate) fn retire_owned_text(
    meter: &(impl Budget + ?Sized),
    text: String,
) -> Result<(), CompilerError> {
    let retirement = retire_text(meter, &text);
    drop(text);
    retirement
}

pub(crate) fn retire_text(meter: &(impl Budget + ?Sized), text: &str) -> Result<(), CompilerError> {
    if !text.is_empty() {
        meter.work(TEXT_RETIREMENT_WORK)?;
    }
    meter.poll()
}

pub(crate) fn admit_aggregate_owner(meter: &(impl Budget + ?Sized)) -> Result<(), CompilerError> {
    meter.work(AGGREGATE_RETIREMENT_WORK)?;
    meter.nodes(1)
}

pub(crate) fn retire_aggregate_owner(meter: &(impl Budget + ?Sized)) -> Result<(), CompilerError> {
    meter.work(AGGREGATE_RETIREMENT_WORK)?;
    meter.poll()
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
pub(crate) fn retire_collection_shell_owner(
    meter: &(impl Budget + ?Sized),
) -> Result<(), CompilerError> {
    meter.work(COLLECTION_SHELL_RETIREMENT_WORK)?;
    meter.poll()
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
pub(crate) fn retire_collection_element_owner(
    meter: &(impl Budget + ?Sized),
) -> Result<(), CompilerError> {
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    meter.poll()
}

pub(crate) fn admit_collection_shell(meter: &(impl Budget + ?Sized)) -> Result<(), CompilerError> {
    meter.work(COLLECTION_SHELL_RETIREMENT_WORK)
}

pub(crate) fn finish_collection<R, T>(
    budget: &dyn Budget,
    values: Vec<T>,
    allocated: bool,
    result: Result<R, CompilerError>,
    retire: impl FnMut(&dyn Budget, &T) -> Result<(), CompilerError>,
) -> Result<R, CompilerError> {
    finish_owned(budget, values, result, |budget, values| {
        retire_collection(budget, values.iter(), allocated, retire)
    })
}

pub(crate) fn retire_collection<I>(
    budget: &dyn Budget,
    values: I,
    allocated: bool,
    mut retire: impl FnMut(&dyn Budget, I::Item) -> Result<(), CompilerError>,
) -> Result<(), CompilerError>
where
    I: ExactSizeIterator,
{
    if !allocated && values.len() != 0 {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    if !allocated {
        return budget.poll();
    }
    retire_admitted_collection(
        values,
        |work| budget.work(work),
        |value| retire(budget, value),
        || budget.poll(),
    )
}

pub(crate) fn retire_admitted_collection<I, E>(
    values: I,
    mut charge: impl FnMut(u64) -> Result<(), E>,
    mut retire: impl FnMut(I::Item) -> Result<(), E>,
    mut poll: impl FnMut() -> Result<(), E>,
) -> Result<(), E>
where
    I: Iterator,
{
    charge(COLLECTION_SHELL_RETIREMENT_WORK)?;
    for value in values {
        charge(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        retire(value)?;
    }
    poll()
}

pub(crate) fn finish_owned<R, T, E>(
    budget: &dyn Budget,
    value: T,
    result: Result<R, E>,
    retire: impl FnOnce(&dyn Budget, &T) -> Result<(), CompilerError>,
) -> Result<R, E>
where
    E: From<CompilerError>,
{
    let retirement = budget.poll().and_then(|()| retire(budget, &value));
    drop(value);
    retirement.map_err(E::from)?;
    result
}

pub(crate) fn text_eq(
    meter: &(impl Budget + ?Sized),
    left: &str,
    right: &str,
) -> Result<bool, CompilerError> {
    meter.charge(CompilerUsage {
        work: 1,
        ..CompilerUsage::default()
    })?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for index in 0..left.len() {
        meter.charge(CompilerUsage {
            work: 2,
            ..CompilerUsage::default()
        })?;
        if left.as_bytes()[index] != right.as_bytes()[index] {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn format_text(
    meter: &(impl Budget + ?Sized),
    arguments: fmt::Arguments<'_>,
) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut logical_capacity = 0;
    append_format(meter, &mut output, &mut logical_capacity, arguments)?;
    Ok(output)
}

pub(crate) fn append_format(
    meter: &(impl Budget + ?Sized),
    output: &mut String,
    logical_capacity: &mut u64,
    arguments: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    meter.poll()?;
    let mut output = TextWriter {
        meter,
        output,
        logical_capacity,
        error: None,
    };
    let formatted = run_external_callback(meter, || fmt::write(&mut output, arguments));
    finish_format(meter, formatted, output.error.as_ref())
}

pub(crate) fn run_external_callback<M: Budget + ?Sized, R>(
    meter: &M,
    callback: impl FnOnce() -> R,
) -> R {
    let guard = InvalidateOnDrop::new(meter);
    let returned = callback();
    guard.disarm();
    returned
}

pub(super) fn finish_format(
    meter: &(impl Budget + ?Sized),
    result: fmt::Result,
    writer_error: Option<&CompilerError>,
) -> Result<(), CompilerError> {
    if let Some(error) = writer_error {
        return Err(error.clone());
    }
    match result {
        Ok(()) => meter.poll(),
        Err(_) => Err(meter.stop_error(CompilerError::Invalidated)),
    }
}

fn push_after_shell_admitted_at<T>(
    meter: &(impl Budget + ?Sized),
    values: &mut Vec<T>,
    logical_capacity: &mut u64,
    required: usize,
    value: T,
) -> Result<(), CompilerError> {
    meter.work(1)?;
    reserve_vec(meter, values, logical_capacity, required)?;
    values.push(value);
    meter.poll()
}

fn reserve(
    meter: &(impl Budget + ?Sized),
    length: usize,
    logical_capacity: u64,
    required: usize,
) -> Result<(u64, usize), CompilerError> {
    let required = u64::try_from(required).map_err(|_| meter.overflow_error())?;
    let next = logical_capacity_growth(logical_capacity, required)
        .ok_or_else(|| meter.overflow_error())?;
    let storage = (next - logical_capacity)
        .checked_mul(LOGICAL_SLOT_BYTES)
        .ok_or_else(|| meter.overflow_error())?;
    let capacity = usize::try_from(next).map_err(|_| meter.overflow_error())?;
    let additional = capacity
        .checked_sub(length)
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
    meter.charge(CompilerUsage {
        work: if next > logical_capacity {
            u64::try_from(length).map_err(|_| meter.overflow_error())?
        } else {
            0
        },
        storage,
        ..CompilerUsage::default()
    })?;
    Ok((next, additional))
}

fn admit_append(
    meter: &(impl Budget + ?Sized),
    length: usize,
    logical_capacity: u64,
    appended: usize,
    charge: CompilerUsage,
) -> Result<(u64, usize), CompilerError> {
    let required = length
        .checked_add(appended)
        .ok_or_else(|| meter.overflow_error())?;
    let required = u64::try_from(required).map_err(|_| meter.overflow_error())?;
    let next = logical_capacity_growth(logical_capacity, required)
        .ok_or_else(|| meter.overflow_error())?;
    let capacity = usize::try_from(next).map_err(|_| meter.overflow_error())?;
    let additional = capacity
        .checked_sub(length)
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
    let copied = if next > logical_capacity {
        length
            .checked_add(appended)
            .ok_or_else(|| meter.overflow_error())?
    } else {
        appended
    };
    let materialization = CompilerUsage {
        work: u64::try_from(copied).map_err(|_| meter.overflow_error())?,
        storage: next - logical_capacity,
        ..CompilerUsage::default()
    };
    meter.charge(
        charge
            .checked_add(materialization)
            .ok_or_else(|| meter.overflow_error())?,
    )?;
    Ok((next, additional))
}

#[cfg(test)]
pub(crate) mod doubles;

#[cfg(test)]
mod tests;
