use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{self};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Segment {
    pub(super) start: usize,
    pub(super) len: usize,
}

impl Segment {
    pub(super) const EMPTY: Self = Self { start: 0, len: 0 };

    pub(super) fn end(self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        self.start
            .checked_add(self.len)
            .ok_or_else(|| budget.overflow_error())
    }
}

pub(super) struct Arena<T> {
    pub(super) values: Vec<T>,
    pub(super) capacity: u64,
}

impl<T> Arena<T> {
    pub(super) fn new() -> Self {
        Self {
            values: Vec::new(),
            capacity: 0,
        }
    }

    pub(super) fn prepare_slot(&mut self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        budget.work(1)?;
        let index = self.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        Ok(index)
    }

    pub(super) fn reserve_tail(
        &mut self,
        budget: &dyn Budget,
        additional: usize,
    ) -> Result<(usize, u64), CompilerError> {
        let start = self.values.len();
        let required = start
            .checked_add(additional)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.capacity;
        if additional != 0 {
            materialize::reserve_vec(budget, &mut self.values, &mut capacity, required)?;
        }
        Ok((start, capacity))
    }

    pub(super) fn push_shallow(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> T,
    ) -> Result<usize, CompilerError> {
        let index = self.prepare_slot(budget)?;
        budget.nodes(1)?;
        let value = retire::admit(budget, 1, make)?;
        debug_assert_eq!(self.values.len(), index);
        self.values.push(value);
        Ok(index)
    }

    pub(super) fn push_tail_segment(
        &mut self,
        budget: &dyn Budget,
        segment: &mut Segment,
        make: impl FnOnce() -> T,
    ) -> Result<(), CompilerError> {
        let end = segment.end(budget)?;
        if end != self.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let next_len = segment
            .len
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let index = self.push_shallow(budget, make)?;
        debug_assert_eq!(index, end);
        segment.len = next_len;
        Ok(())
    }

    pub(super) fn pop_shallow(&mut self, budget: &dyn Budget) -> Result<Option<T>, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(self.values.pop())
    }

    pub(super) fn segment_from(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        let len = self
            .values
            .len()
            .checked_sub(start)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Segment { start, len })
    }

    pub(super) fn push_owned(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> Result<T, CompilerError>,
    ) -> Result<usize, CompilerError> {
        let index = self.prepare_slot(budget)?;
        let value = make()?;
        debug_assert_eq!(self.values.len(), index);
        self.values.push(value);
        Ok(index)
    }

    pub(super) fn pop_transferred(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<retire::Transferred<T>>, CompilerError>
    where
        T: retire::Retirement,
    {
        budget.work(1)?;
        if self.values.is_empty() {
            budget.poll()?;
            return Ok(None);
        }
        let producer = retire::prepare_transfer_with(budget, 1)?;
        Ok(Some(producer.create(|| {
            self.values.pop().expect("a prepared arena value")
        })?))
    }

    pub(super) fn clear_shallow(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let count = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(count)?;
        budget.poll()?;
        self.values.clear();
        Ok(())
    }

    pub(super) fn truncate_shallow(
        &mut self,
        budget: &dyn Budget,
        length: usize,
    ) -> Result<(), CompilerError> {
        let count = self
            .values
            .len()
            .checked_sub(length)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(count).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.values.truncate(length);
        Ok(())
    }
}
