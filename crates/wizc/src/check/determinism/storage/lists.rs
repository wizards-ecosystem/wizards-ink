use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{
    AggregateKind, CallableListEntry, CallableListId, CallableValueId, IndexKey, MapEntry,
    MapListId, Projection, TypeRef, ValueId, ValueListEntry, ValueListId, Workspace,
};

impl<'paths> Workspace<'paths> {
    pub(in crate::check::determinism) fn value_list_push(
        &mut self,
        budget: &dyn Budget,
        parent: ValueListId,
        value: ValueId,
    ) -> Result<ValueListId, CompilerError> {
        let len = parent
            .len
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let root =
            self.value_lists
                .insert(budget, parent.root, parent.len, ValueListEntry(value))?;
        Ok(ValueListId { root, len })
    }

    pub(in crate::check::determinism) fn value_list_len(&self, list: ValueListId) -> usize {
        list.len as usize
    }

    pub(in crate::check::determinism) fn value_list_get(
        &self,
        budget: &dyn Budget,
        list: ValueListId,
        index: usize,
    ) -> Result<Option<ValueId>, CompilerError> {
        let len = self.value_list_len(list);
        if index >= len {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        let key = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        let entry = self
            .value_lists
            .get(budget, list.root, key)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Some(entry.0))
    }

    pub(in crate::check::determinism) fn value_from_list(
        &mut self,
        budget: &dyn Budget,
        list: ValueListId,
        kind: AggregateKind,
    ) -> Result<ValueId, CompilerError> {
        let mut aggregate = self.begin_value();
        for index in 0..self.value_list_len(list) {
            let value = self
                .value_list_get(budget, list, index)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let projection = match kind {
                AggregateKind::Fields => {
                    Projection::Field(u32::try_from(index).map_err(|_| budget.overflow_error())?)
                }
                AggregateKind::Elements => {
                    Projection::Element(IndexKey::Int(crate::numeric::Exact::new(
                        false,
                        u128::try_from(index).map_err(|_| budget.overflow_error())?,
                    )))
                }
            };
            if let Some(record) = self.value_record(value) {
                for offset in 0..record.known.len {
                    budget.work(1)?;
                    let mut entry = self.known_channels.values[record.known.start + offset];
                    entry.path = self.path_prepend(budget, projection, entry.path)?;
                    self.append_built_known(budget, &mut aggregate, entry)?;
                }
                for offset in 0..record.unknown.len {
                    budget.work(1)?;
                    let path = self.unknown_paths.values[record.unknown.start + offset];
                    let path = self.path_prepend(budget, projection, path)?;
                    self.append_built_unknown(budget, &mut aggregate, path)?;
                }
            }
        }
        self.finish_value_build(budget, aggregate)
    }

    pub(in crate::check::determinism) fn callable_list_push(
        &mut self,
        budget: &dyn Budget,
        parent: CallableListId,
        value: CallableValueId,
    ) -> Result<CallableListId, CompilerError> {
        let len = parent
            .len
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let root = self.callable_lists.insert(
            budget,
            parent.root,
            parent.len,
            CallableListEntry(value),
        )?;
        Ok(CallableListId { root, len })
    }

    pub(in crate::check::determinism) fn callable_list_get(
        &self,
        budget: &dyn Budget,
        list: CallableListId,
        index: usize,
    ) -> Result<Option<CallableValueId>, CompilerError> {
        let len = list.len as usize;
        if index >= len {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        }
        let key = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        let entry = self
            .callable_lists
            .get(budget, list.root, key)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        Ok(Some(entry.0))
    }

    pub(in crate::check::determinism) fn map_push(
        &mut self,
        budget: &dyn Budget,
        parent: MapListId,
        key: IndexKey<'paths>,
        ty: Option<TypeRef<'paths>>,
        value: ValueId,
    ) -> Result<MapListId, CompilerError> {
        self.map_entries
            .push_shallow(budget, || MapEntry {
                key,
                ty,
                value,
                parent,
            })
            .map(Some)
    }

    pub(in crate::check::determinism) fn map_entry(
        &self,
        entry: MapListId,
    ) -> Option<(
        IndexKey<'paths>,
        Option<TypeRef<'paths>>,
        ValueId,
        MapListId,
    )> {
        entry.map(|entry| {
            let entry = self.map_entries.values[entry];
            (entry.key, entry.ty, entry.value, entry.parent)
        })
    }
}

#[cfg(test)]
mod tests;
