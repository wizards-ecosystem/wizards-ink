use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher, Hash};

#[cfg(test)]
mod tests;

use super::{
    CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES, canonical_sort_work,
    logical_capacity_growth,
};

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

pub(crate) fn append_text(
    meter: &(impl Budget + ?Sized),
    output: &mut String,
    logical_capacity: &mut u64,
    text: &str,
) -> Result<(), CompilerError> {
    let required = output
        .len()
        .checked_add(text.len())
        .ok_or_else(|| meter.overflow_error())?;
    let required = u64::try_from(required).map_err(|_| meter.overflow_error())?;
    let next = logical_capacity_growth(*logical_capacity, required)
        .ok_or_else(|| meter.overflow_error())?;
    let capacity = usize::try_from(next).map_err(|_| meter.overflow_error())?;
    let additional = capacity
        .checked_sub(output.len())
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
    let copied = if next > *logical_capacity {
        output
            .len()
            .checked_add(text.len())
            .ok_or_else(|| meter.overflow_error())?
    } else {
        text.len()
    };
    meter.charge(CompilerUsage {
        work: u64::try_from(copied).map_err(|_| meter.overflow_error())?,
        storage: next - *logical_capacity,
        ..CompilerUsage::default()
    })?;
    output
        .try_reserve_exact(additional)
        .map_err(|_| meter.stop_error(CompilerError::AllocationFailed))?;
    *logical_capacity = next;
    output.push_str(text);
    meter.poll()
}

pub(crate) fn copy_text(
    meter: &(impl Budget + ?Sized),
    text: &str,
) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    append_text(meter, &mut output, &mut capacity, text)?;
    Ok(output)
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

struct Text<'meter, M: ?Sized> {
    meter: &'meter M,
    output: &'meter mut String,
    capacity: &'meter mut u64,
    error: Option<CompilerError>,
}

impl<M: Budget + ?Sized> fmt::Write for Text<'_, M> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.error.is_some() {
            return Err(fmt::Error);
        }
        match append_text(self.meter, self.output, self.capacity, text) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.error = Some(error);
                Err(fmt::Error)
            }
        }
    }
}

pub(crate) fn append_format(
    meter: &(impl Budget + ?Sized),
    output: &mut String,
    capacity: &mut u64,
    arguments: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    meter.poll()?;
    let mut output = Text {
        meter,
        output,
        capacity,
        error: None,
    };
    let result = fmt::write(&mut output, arguments);
    if let Some(error) = output.error {
        return Err(error);
    }
    result.expect("compiler formatting failed without a control stop");
    meter.poll()
}

pub(crate) fn format_text(
    meter: &(impl Budget + ?Sized),
    arguments: fmt::Arguments<'_>,
) -> Result<String, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    append_format(meter, &mut output, &mut capacity, arguments)?;
    Ok(output)
}
