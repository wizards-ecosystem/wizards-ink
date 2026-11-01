use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{IndexKey, MapEntry, MapListId, TypeRef, ValueId, Workspace};

impl<'paths> Workspace<'paths> {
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
