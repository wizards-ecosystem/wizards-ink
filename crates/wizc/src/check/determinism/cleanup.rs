use crate::check::transaction::retire;
use crate::check::types::{FnId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::RetirementPermit;
use crate::span::Span;

use super::driver::{Frame, Traversal};
use super::storage::{CallableListId, Segment, TypeRef, UnknownKind, ValueId, ValueListId};
use super::structure::{BoundType, bind_type_arg};
use super::{Checker, Site};

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_cleanup(
        &mut self,
        at: Span,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.defer_unwind_drops(at, true, work)?;
        self.defer_normal_drops(at, work)?;
        self.budget.poll()
    }

    /// `after_normal` skips a slot the normal half at this span closes; the two halves of a
    /// `spawn`'s span belong to different tasks, so there it is off.
    pub(super) fn defer_unwind_drops(
        &mut self,
        at: Span,
        after_normal: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        self.budget.lookup(8)?;
        let unwind_len = self
            .tables(module)
            .unwind_drops
            .get(&at)
            .map_or(0, Vec::len);

        for index in (0..unwind_len).rev() {
            self.budget.work(1)?;
            self.budget.lookup(8)?;
            let Some(drop) = self
                .tables(module)
                .unwind_drops
                .get(&at)
                .and_then(|drops| drops.get(index))
            else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            let slot = drop.slot;
            let mut seen = false;
            if after_normal {
                self.budget.lookup(8)?;
                if let Some(normal) = self.tables(module).drops.get(&at) {
                    for candidate in normal {
                        self.budget.work(1)?;
                        if candidate.slot == slot {
                            seen = true;
                            break;
                        }
                    }
                }
            }
            if !seen {
                self.budget.lookup(8)?;
                if let Some(unwind) = self.tables(module).unwind_drops.get(&at) {
                    for candidate in &unwind[..index] {
                        self.budget.work(1)?;
                        if candidate.slot == slot {
                            seen = true;
                            break;
                        }
                    }
                }
            }
            let crossed = self
                .workspace
                .env_local_born(self.budget, work.env, slot)?
                .is_none_or(|born| work.state.suspensions > born);
            if !seen && crossed {
                work.defer(
                    self.budget,
                    Frame::DropCleanup {
                        at,
                        unwind: true,
                        index,
                    },
                )?;
            }
        }

        Ok(())
    }

    pub(super) fn defer_normal_drops(
        &mut self,
        at: Span,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(8)?;
        let normal_len = self.tables(work.module).drops.get(&at).map_or(0, Vec::len);
        for index in (0..normal_len).rev() {
            self.budget.work(1)?;
            work.defer(
                self.budget,
                Frame::DropCleanup {
                    at,
                    unwind: false,
                    index,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn enter_value_cleanup(
        &mut self,
        site: Site,
        ty: Ty,
        stored: ValueId,
        moved: &[Vec<u32>],
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let cleanup_params = self.world.cleanup_params_in(self.budget, &ty)?;
        let unresolved = !cleanup_params.is_empty();
        retire::finish(self.budget, cleanup_params, Ok(()))?;
        if unresolved {
            self.note_unknown(UnknownKind::Cleanup, site, work)?;
        }

        let leaves = self.cleanup_leaves(ty, moved)?;
        for index in (0..leaves.len).rev() {
            self.budget.work(1)?;
            work.defer(
                self.budget,
                Frame::LeafCleanup {
                    site,
                    leaves,
                    index,
                    stored,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn enter_leaf_cleanup(
        &mut self,
        site: Site,
        leaves: Segment,
        index: usize,
        stored: ValueId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let leaf = self.workspace.cleanup_leaf(leaves, index);
        let actual = if leaf.imprecise {
            self.workspace.value_unknown(self.budget)?
        } else {
            self.workspace
                .value_projected_path(self.budget, stored, leaf.path)?
        };
        let type_args = if leaf.imprecise {
            let start = self.workspace.begin_types();
            for _ in 0..self.world.fn_info(leaf.close).generics {
                self.budget.work(1)?;
                let permit = RetirementPermit::new(self.budget, 1)?;
                let ty = permit.create(|| Ty::Error).into_inner();
                self.workspace.push_type(self.budget, ty)?;
            }
            self.workspace.finish_types(self.budget, start)?
        } else {
            self.cleanup_type_args(leaf.close, leaf.ty)?
        };
        let actuals = self
            .workspace
            .value_list_push(self.budget, ValueListId::EMPTY, actual)?;
        self.enter_named(
            leaf.close,
            actuals,
            CallableListId::EMPTY,
            type_args,
            site,
            work,
        )
    }

    pub(super) fn enter_drop_cleanup(
        &mut self,
        at: Span,
        unwind: bool,
        index: usize,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        self.budget.lookup(8)?;
        let drop = if unwind {
            self.tables(module)
                .unwind_drops
                .get(&at)
                .and_then(|drops| drops.get(index))
        } else {
            self.tables(module)
                .drops
                .get(&at)
                .and_then(|drops| drops.get(index))
        }
        .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
        let slot = drop.slot;
        let args = self.workspace.type_stack_top(work.state.type_args);
        let ty = if args.len == 0 {
            drop.ty.copy_in(self.budget)?
        } else {
            drop.ty
                .instantiate_in(self.workspace.type_slice(args), self.budget)?
        };
        let value = match self.workspace.env_local(self.budget, work.env, slot)? {
            Some(value) => value,
            None if self.ty_may_hold_channel(&ty)? => self.workspace.value_unknown(self.budget)?,
            None => None,
        };
        self.enter_value_cleanup(Site::new(module, at), ty, value, &drop.moved, work)
    }

    fn cleanup_type_args(
        &mut self,
        close: FnId,
        actual: TypeRef<'budget>,
    ) -> Result<Segment, CompilerError> {
        let info = self.world.fn_info(close);
        let start = self.workspace.begin_types();
        for generic in 0..info.generics {
            self.budget.work(1)?;
            let bound = match info.params.first() {
                Some(param) => bind_type_arg(
                    self.budget,
                    &param.ty,
                    self.workspace.type_ref(actual),
                    generic,
                )?,
                None => BoundType::Missing,
            };
            let ty = match bound {
                BoundType::Exact(ty) => ty.copy_in(self.budget)?,
                BoundType::Missing | BoundType::Conflict => RetirementPermit::new(self.budget, 1)?
                    .create(|| Ty::Error)
                    .into_inner(),
            };
            self.workspace.push_type(self.budget, ty)?;
        }
        self.workspace.finish_types(self.budget, start)
    }
}
