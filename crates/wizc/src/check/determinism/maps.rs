use crate::ast::{ExprId, ExprKind};
use crate::compiler_control::CompilerError;

use super::driver::{Frame, MapState, Traversal};
use super::storage::{IndexKey, MapListId, Projection, TypeRef, ValueId, index_keys_overlap};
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
                built: None,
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
                    built: state.built,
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
        let built = self
            .workspace
            .value_merge(self.budget, state.built, projected)?;
        work.defer(
            self.budget,
            Frame::MapValueDone {
                state: MapState { built, ..state },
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
        let mut built = state.built;
        let stored = work.value;
        if matches!(key, IndexKey::Any) {
            let projected =
                self.workspace
                    .value_prefixed(self.budget, stored, Projection::Element(key))?;
            built = self.workspace.value_merge(self.budget, built, projected)?;
        } else {
            let path = self
                .workspace
                .path_prepend(self.budget, Projection::Element(key), None)?;
            built = self
                .workspace
                .value_replace(self.budget, built, path, stored)?;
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
                built,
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
        built: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let Some((key, ty, stored, parent)) = self.workspace.map_entry(current) else {
            work.value = built;
            return Ok(());
        };
        let mut displaced = false;
        let mut later = entries;
        while later != current {
            self.budget.work(1)?;
            let Some((later_key, _, _, next)) = self.workspace.map_entry(later) else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            if index_keys_overlap(self.budget, key, later_key)? {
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
                built,
            },
        )?;
        if displaced && let Some(ty) = ty {
            let ty = self.workspace.type_ref(ty).copy_in(self.budget)?;
            self.enter_value_cleanup(at, ty, stored, &[], work)?;
        }
        Ok(())
    }
}
