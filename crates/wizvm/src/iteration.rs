use wizexec::execution::{GuestMemory, INVALID_ITERATOR, MemoryLimit, TaskKey};
use wizexec::interp::value::{
    Value, iter_advance, iter_len, live_iteration_position, try_iter_element, try_take_iter_element,
};
use wizir::code::{Mode, Reg};

use super::{Panic, Site, Slot, Trap, Vm};

impl Vm<'_> {
    pub(super) fn iteration_length(&self, base: usize, source: Reg, site: Site) -> Trap<i64> {
        let value = self.read_checked(base, source, site)?;
        collection_len(&value).map(|len| len as i64).ok_or_else(|| {
            self.raise_boxed(
                site.module,
                site.span,
                "invalid WIR value: expected an iterable collection".into(),
            )
        })
    }

    pub(super) fn advance_iteration(
        &self,
        base: usize,
        source: Reg,
        cursor: Reg,
        site: Site,
    ) -> Trap<i64> {
        let value = self.read_checked(base, source, site)?;
        if !matches!(value, Value::Map(_) | Value::Set(_)) {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "invalid WIR value: expected Map or Set".into(),
            ));
        }
        let at = self.iteration_index(base, cursor, site)?;
        if at > iter_len(&value) {
            return Err(self.iteration_position_failure(site));
        }
        Ok(iter_advance(&value, at) as i64)
    }

    pub(super) fn read_iteration_element(
        &mut self,
        base: usize,
        source: Reg,
        cursor: Reg,
        mode: Mode,
        site: Site,
    ) -> Trap<Value> {
        let at = self.iteration_index(base, cursor, site)?;
        if mode == Mode::Copy {
            let value = self.read_checked(base, source, site)?;
            if !live_iteration_position(&value, at) {
                return Err(self.iteration_position_failure(site));
            }
            return try_iter_element(&value, at, |bytes| {
                self.memory.reserve(self.current_key(), bytes).map(Some)
            })
            .map_err(|limit| self.allocation_failure(limit, site));
        }

        let slot = base + source as usize;
        let task = self.current_key();
        let value = match &mut self.regs[slot] {
            Slot::Direct(value) => take_at(value, at, &self.memory, task),
            Slot::Cell(cell) => take_at(&mut cell.borrow_mut(), at, &self.memory, task),
            _ => Ok(None),
        };
        value
            .map_err(|limit| self.allocation_failure(limit, site))?
            .ok_or_else(|| self.iteration_position_failure(site))
    }

    fn iteration_index(&self, base: usize, cursor: Reg, site: Site) -> Trap<usize> {
        usize::try_from(self.read_checked_int(base, cursor, site)?)
            .map_err(|_| self.iteration_position_failure(site))
    }

    fn iteration_position_failure(&self, site: Site) -> Box<Panic> {
        self.raise_boxed(
            site.module,
            site.span,
            INVALID_ITERATOR.into(),
        )
    }
}

fn collection_len(value: &Value) -> Option<usize> {
    matches!(
        value,
        Value::List(_) | Value::Map(_) | Value::Set(_) | Value::Deque(_) | Value::Bytes(_)
    )
    .then(|| iter_len(value))
}

fn take_at(
    value: &mut Value,
    at: usize,
    memory: &GuestMemory,
    task: TaskKey,
) -> Result<Option<Value>, MemoryLimit> {
    if !live_iteration_position(value, at) {
        return Ok(None);
    }
    let reserve = |bytes| memory.reserve(task, bytes).map(Some);
    match value {
        Value::Deque(_) => value.prepare_queue(0, reserve)?,
        Value::Map(map) => map.prepare_write(0, reserve)?,
        Value::List(items) if items.flat().is_none() => items.prepare_write(0, None, reserve)?,
        _ => {}
    }
    try_take_iter_element(value, at, reserve).map(Some)
}
