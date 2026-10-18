use super::driver::Traversal;
use super::*;

impl<'a> Checker<'a, '_> {
    pub(super) fn enter_cleanup(
        &mut self,
        at: Span,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        self.budget.lookup(8)?;
        let normal_len = self.tables(module).drops.get(&at).map_or(0, Vec::len);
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
                self.enter_drop_cleanup(module, at, true, index, work)?;
            }
        }

        for index in (0..normal_len).rev() {
            self.budget.work(1)?;
            self.enter_drop_cleanup(module, at, false, index, work)?;
        }
        self.budget.poll()
    }

    fn enter_drop_cleanup(
        &mut self,
        module: ModuleId,
        at: Span,
        unwind: bool,
        index: usize,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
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
        self.enter_value_cleanup(Site::new(module, at), ty, value, &drop.moved, unwind, work)
    }

    pub(super) fn enter_value_cleanup(
        &mut self,
        site: Site,
        ty: Ty,
        stored: ValueId,
        moved: &[Vec<u32>],
        cancelled: bool,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        let cleanup_params = self.world.cleanup_params_in(self.budget, &ty)?;
        let unresolved = !cleanup_params.is_empty();
        retire::finish(self.budget, cleanup_params, Ok(()))?;
        if unresolved && let Some(mut facts) = work.state.facts {
            self.workspace
                .fact_unknown(self.budget, &mut facts, UnknownKind::Cleanup, site)?;
            work.state.facts = Some(facts);
        }

        let leaves = self.cleanup_leaves(ty, moved)?;
        for index in (0..leaves.len).rev() {
            self.budget.work(1)?;
            let leaf = self.workspace.cleanup_leaf(leaves, index);
            if !leaf.imprecise
                && self.workspace.path_crosses_task(self.budget, leaf.path)?
                && self.record_abandoned(site, leaf.close, cancelled, work)?
            {
                continue;
            }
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
            let actuals =
                self.workspace
                    .value_list_push(self.budget, ValueListId::EMPTY, actual)?;
            self.enter_named(
                leaf.close,
                actuals,
                CallableListId::EMPTY,
                type_args,
                site,
                work,
            )?;
        }
        Ok(())
    }

    fn cleanup_type_args(
        &mut self,
        close: FnId,
        actual: TypeRef<'a>,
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
