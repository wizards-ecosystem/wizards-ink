use crate::ast::{ExprId, ExprKind};
use crate::compiler_control::CompilerError;

use super::driver::{Frame, MapState, Traversal};
use super::storage::{IndexKey, MapListId, Projection, TypeRef, ValueId};
use super::{Checker, Site};

impl<'budget> Checker<'budget, '_> {
    pub(super) fn start_map(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.defer(
            self.budget,
            Frame::MapNext(MapState {
                expr,
                index: 0,
                found: None,
                entries: None,
            }),
        )
    }

    pub(super) fn next_map_entry(
        &mut self,
        state: MapState,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let ExprKind::MapLit(items) = &self.ast(work.module).expr(state.expr).kind else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some((key, value)) = items.get(state.index).copied() else {
            work.defer(
                self.budget,
                Frame::MapCleanupNext {
                    entries: state.entries,
                    current: state.entries,
                    at: Site::new(work.module, self.ast(work.module).expr(state.expr).span),
                    found: state.found,
                },
            )?;
            return Ok(());
        };
        work.defer(self.budget, Frame::MapKeyDone { state, key, value })?;
        work.expr(self.budget, key)
    }

    pub(super) fn finish_map_key(
        &mut self,
        state: MapState,
        key_expr: ExprId,
        value_expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let key = self.index_key(work.module, key_expr);
        let projected =
            self.workspace
                .value_prefixed(self.budget, work.value, Projection::MapKey(key))?;
        let found = self
            .workspace
            .value_merge(self.budget, state.found, projected)?;
        work.defer(
            self.budget,
            Frame::MapValueDone {
                state: MapState { found, ..state },
                key,
                value: value_expr,
            },
        )?;
        work.expr(self.budget, value_expr)
    }

    pub(super) fn finish_map_value(
        &mut self,
        state: MapState,
        key: IndexKey<'budget>,
        value_expr: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let mut found = state.found;
        let stored = work.value;
        if matches!(key, IndexKey::Any) {
            let projected =
                self.workspace
                    .value_prefixed(self.budget, stored, Projection::Element(key))?;
            found = self.workspace.value_merge(self.budget, found, projected)?;
        } else {
            let path = self
                .workspace
                .path_prepend(self.budget, Projection::Element(key), None)?;
            found = self
                .workspace
                .value_replace(self.budget, found, path, stored)?;
        }

        self.budget.lookup(4)?;
        let ty = match self.tables(work.module).expr_tys.get(&value_expr) {
            Some(ty) if self.workspace.type_stack_top(work.state.type_args).len == 0 => {
                Some(TypeRef::Borrowed(ty))
            }
            Some(ty) => {
                let args = self.workspace.type_stack_top(work.state.type_args);
                let ty = ty.instantiate_in(self.workspace.type_slice(args), self.budget)?;
                let stored = self.workspace.push_type(self.budget, ty)?;
                Some(TypeRef::Stored(stored))
            }
            None => None,
        };
        let entries = self
            .workspace
            .map_push(self.budget, state.entries, key, ty, stored)?;
        let next = state
            .index
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        work.defer(
            self.budget,
            Frame::MapNext(MapState {
                index: next,
                found,
                entries,
                ..state
            }),
        )
    }

    pub(super) fn next_map_cleanup(
        &mut self,
        entries: MapListId,
        current: MapListId,
        at: Site,
        found: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let Some((key, ty, stored, parent)) = self.workspace.map_entry(current) else {
            work.value = found;
            return Ok(());
        };
        let mut displaced = false;
        let mut later = entries;
        while later != current {
            self.budget.work(1)?;
            let Some((later_key, _, _, next)) = self.workspace.map_entry(later) else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            if self
                .workspace
                .index_keys_overlap(self.budget, key, later_key)?
            {
                displaced = true;
                break;
            }
            later = next;
        }
        work.defer(
            self.budget,
            Frame::MapCleanupNext {
                entries,
                current: parent,
                at,
                found,
            },
        )?;
        if displaced && let Some(ty) = ty {
            let ty = self.workspace.type_ref(ty).copy_in(self.budget)?;
            self.enter_value_cleanup(at, ty, stored, &[], work)?;
        }
        Ok(())
    }
}
