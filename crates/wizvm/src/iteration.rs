use wizexec::interp::value::{Value, iter_advance, iter_element, iter_len, take_iter_element};
use wizir::code::{Mode, Reg};

use super::{Panic, Site, Slot, Trap, Vm};

impl Vm<'_> {
    pub(super) fn iteration_length(&self, base: usize, source: Reg, site: Site) -> Trap<i64> {
        #[cfg(not(target_family = "wasm"))]
        if let Slot::Native(wizexec::native::NativeObject::IntList(list)) =
            self.resolved_slot(base + source as usize)
        {
            return Ok(list.values().len() as i64);
        }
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
            #[cfg(not(target_family = "wasm"))]
            if let Slot::Native(wizexec::native::NativeObject::IntList(list)) =
                self.resolved_slot(base + source as usize)
            {
                return list
                    .values()
                    .get(at)
                    .copied()
                    .map(Value::Int)
                    .ok_or_else(|| self.iteration_position_failure(site));
            }
            let value = self.read_checked(base, source, site)?;
            return live_position(&value, at)
                .then(|| iter_element(&value, at))
                .ok_or_else(|| self.iteration_position_failure(site));
        }

        let slot = base + source as usize;
        #[cfg(not(target_family = "wasm"))]
        if matches!(self.regs[slot], Slot::Native(_)) {
            let value = self.move_reg(base, source);
            self.regs[slot] = Slot::Direct(self.materialize(value));
        }
        let value = match &mut self.regs[slot] {
            Slot::Direct(value) => take_at(value, at),
            Slot::Cell(cell) => take_at(&mut cell.borrow_mut(), at),
            _ => None,
        };
        value.ok_or_else(|| self.iteration_position_failure(site))
    }

    fn iteration_index(&self, base: usize, cursor: Reg, site: Site) -> Trap<usize> {
        usize::try_from(self.read_checked_int(base, cursor, site)?)
            .map_err(|_| self.iteration_position_failure(site))
    }

    fn iteration_position_failure(&self, site: Site) -> Box<Panic> {
        self.raise_boxed(
            site.module,
            site.span,
            "invalid WIR iterator position".into(),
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

fn live_position(value: &Value, at: usize) -> bool {
    collection_len(value).is_some_and(|len| at < len) && iter_advance(value, at) == at
}

fn take_at(value: &mut Value, at: usize) -> Option<Value> {
    live_position(value, at).then(|| take_iter_element(value, at))
}
