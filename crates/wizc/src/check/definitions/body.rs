use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use crate::check::infer::TableStorage;
use crate::check::transaction::MapStorage;
use crate::check::transaction::retire::{self, Transferred, prepare_frozen_work};
use crate::check::{ModuleTables, output};
use crate::compiler_control::CompilerError;
use crate::compiler_control::LOGICAL_SLOT_BYTES;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_set, reserve_vec};

use super::components::{BindingContext, BodySite};
use super::identity::{Identity, owned_text, source_slice};

pub(super) struct FrozenBodyResult {
    tables: ModuleTables,
}

impl FrozenBodyResult {
    #[cfg(test)]
    pub(super) fn rebound(
        &self,
        rebinding: &super::rebind::Rebinding<'_>,
    ) -> Result<BodyResult, CompilerError> {
        BodyResult::check(rebinding.budget, |mut tables, storage| {
            rebinding.tables(&self.tables, &mut tables, storage)?;
            Ok(((), tables))
        })
        .map(|((), result)| result)
    }
}

pub(in crate::check) struct BodyResult {
    tables: Transferred<ModuleTables>,
    storage: Transferred<TableStorage>,
}

impl BodyResult {
    pub(super) fn freeze(
        self,
        budget: &dyn Budget,
    ) -> Result<Arc<FrozenBodyResult>, CompilerError> {
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.work(1)?;
        budget.poll()?;
        let Self { tables, storage } = self;
        if let Err(error) = storage.retire_in(budget) {
            return Err(tables.reject_in(budget, error));
        }
        let result = record
            .create(|| FrozenBodyResult {
                tables: tables.into_inner(),
            })
            .into_inner();
        Ok(handle.create(|| Arc::new(result)).into_inner())
    }

    pub(in crate::check) fn check<R>(
        budget: &dyn Budget,
        check: impl FnOnce(ModuleTables, &mut TableStorage) -> Result<(R, ModuleTables), CompilerError>,
    ) -> Result<(R, Self), CompilerError> {
        let mut tables = output::module_table(budget)?;
        let mut storage = output::table_storage(budget)?;
        let result = output::with_module_table(budget, tables.as_mut(), |previous| {
            check(previous, storage.as_mut())
        });
        match result {
            Ok(value) => {
                budget.nodes(1)?;
                let result = retire::admit(budget, 1, || Self { tables, storage })?;
                Ok((value, result))
            }
            Err(error) => {
                let error = tables.reject_in(budget, error);
                Err(storage.reject_in(budget, error))
            }
        }
    }

    pub(in crate::check) fn assemble(
        self,
        budget: &dyn Budget,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let Self {
            mut tables,
            storage: source_storage,
        } = self;
        let result = assemble(budget, tables.as_mut(), target, storage);
        let result = tables.finish_in(budget, result);
        source_storage.finish_in(budget, result)
    }
}

pub(super) struct CheckedBody<'body> {
    pub(super) body: BodyResult,
    pub(super) events: Vec<super::dependencies::Lookup>,
    pub(super) constant_ty: Option<&'body crate::check::types::Ty>,
}

pub(super) struct StoredBody {
    key: Arc<super::identity::Identity>,
    source: String,
    module: usize,
    result: Arc<FrozenBodyResult>,
    projection: super::components::Projection,
    dependencies: Option<super::dependencies::Dependencies>,
    constant_ty: Option<crate::check::types::Ty>,
    retirement_work: u64,
}

impl StoredBody {
    pub(super) fn key(&self) -> &Arc<super::identity::Identity> {
        &self.key
    }

    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut super::RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        super::count_owner(budget, &mut counts.inference_bodies)?;
        super::count_owner(budget, &mut counts.inference_retirement_bills)?;
        super::count_owner(budget, &mut counts.frozen_bodies)?;
        self.projection.retained_owners(budget, counts)?;
        budget.work(1)?;
        budget.poll()?;
        if let Some(dependencies) = &self.dependencies {
            dependencies.retained_owners(budget, counts)?;
        }
        Ok(())
    }

    pub(super) fn prepare(
        budget: &dyn Budget,
        site: BodySite<'_>,
        source: &str,
        checked: CheckedBody<'_>,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<Arc<Self>, CompilerError> {
        let CheckedBody {
            body,
            events,
            constant_ty,
        } = checked;
        let BodySite { key, span, .. } = site;
        let result = body.freeze(budget)?;
        let (constant_ty, projection) = site.observed(budget, |rebinding| {
            rebinding.tables(&result.tables, target, storage)?;
            let type_owner = RetirementPermit::new(budget, 1)?;
            let constant_ty = constant_ty.map(|ty| rebinding.ty(ty)).transpose()?;
            Ok(type_owner.create(|| constant_ty).into_inner())
        })?;
        budget.nodes(1)?;
        let mut keys = retire::admit(budget, 1, Vec::new)?;
        let needed = projection
            .key_count()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut keys, &mut 0, needed)?;
        for dependency in projection.keys().chain(std::iter::once(key)) {
            budget.work(1)?;
            if key.kind == super::identity::Kind::Constant && Arc::ptr_eq(dependency, key) {
                continue;
            }
            budget.nodes(1)?;
            keys.push(retire::admit(budget, 1, || dependency)?);
        }
        let dependency_owner = RetirementPermit::new(budget, 1)?;
        let dependencies = super::dependencies::Dependencies::capture(
            budget,
            site.context.world,
            site.context.catalog,
            events,
            &keys,
        );
        let dependencies = match dependencies {
            Ok(dependencies) => {
                retire::finish(budget, keys, Ok(()))?;
                dependencies
            }
            Err(error) => return Err(retire::reject_owner(budget, keys, error)),
        };
        let dependencies = dependency_owner.create(|| dependencies).into_inner();
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        let key = Identity::share(budget, key)?;
        // A generated body lies beyond the program text and keeps none of it.
        let text = if span.start as usize >= source.len() {
            ""
        } else {
            source_slice(budget, source, span)?
        };
        let source = owned_text(budget, text)?;
        let retirement_work = prepare_frozen_work(
            budget,
            [
                &key,
                &source,
                &result,
                &projection,
                &dependencies,
                &constant_ty,
            ],
        )?;
        budget.poll()?;
        let body = record
            .create(|| Self {
                key,
                source,
                module: site.module,
                result,
                projection,
                dependencies,
                constant_ty,
                retirement_work,
            })
            .into_inner();
        Ok(handle.create(|| Arc::new(body)).into_inner())
    }

    #[expect(
        clippy::option_option,
        reason = "the outer layer says the body was reused, the inner holds a constant's type"
    )]
    pub(super) fn reuse(
        &self,
        budget: &dyn Budget,
        context: BindingContext<'_>,
        source: &str,
        span: crate::span::Span,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<Option<Option<crate::check::types::PrepaidTy>>, CompilerError> {
        let Some(dependencies) = &self.dependencies else {
            return Ok(None);
        };
        if !crate::compiler_control::materialize::text_eq(
            budget,
            &self.source,
            source_slice(budget, source, span)?,
        )? || !dependencies.valid(budget, context.world, context.catalog)?
        {
            return Ok(None);
        }
        context.rebound(budget, &self.projection, self.module, |rebinding| {
            rebinding.tables(&self.result.tables, target, storage)?;
            self.constant_ty
                .as_ref()
                .map(|ty| rebinding.ty_prepaid(ty))
                .transpose()
        })
    }

    pub(super) fn share(budget: &dyn Budget, body: &Arc<Self>) -> Result<Arc<Self>, CompilerError> {
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::clone(body)).into_inner())
    }
}

impl retire::Retirement for StoredBody {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::frozen_work(budget, self.retirement_work)
    }
}

impl retire::Retirement for Arc<FrozenBodyResult> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, retire::record(budget, [&self.tables])?)
    }
}

impl retire::Retirement for Arc<StoredBody> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

fn assemble(
    budget: &dyn Budget,
    source: &mut ModuleTables,
    target: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    macro_rules! fields {
        (maps($($map:ident),*), sets($($set:ident),*), vectors($($vector:ident),*)) => {
            let ModuleTables { $($map,)* $($set,)* $($vector,)* } = source;
            $(merge_map(budget, $map, &mut target.$map, &storage.$map)?;)*
            $(merge_set(budget, $set, &mut target.$set, &storage.$set)?;)*
            $(merge_vec(budget, $vector, &mut target.$vector, &storage.$vector)?;)*
        };
    }
    fields!(
        maps(
            name_resolutions,
            marked_names,
            storage_roots,
            call_resolutions,
            call_type_args,
            dictionaries,
            field_resolutions,
            index_kind,
            pattern_resolutions,
            iter_slots,
            bodies,
            closures,
            opt_flatten,
            linear_exprs,
            linear_temps,
            linear_pats,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
            fn_flows,
            expr_tys,
            pat_tys
        ),
        sets(float_exprs, hole_owed),
        vectors(diagnostics, bindings, holes)
    );
    budget.poll()
}

fn merge_map<K: Copy + Eq + Hash, V>(
    budget: &dyn Budget,
    source: &mut HashMap<K, V>,
    target: &mut HashMap<K, V>,
    storage: &MapStorage,
) -> Result<(), CompilerError> {
    for key in source.keys() {
        budget.lookup(std::mem::size_of::<K>() as u64)?;
        if target.contains_key(key) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    let capacity = storage.prepare_reserve_insertions(budget, target, source.len())?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    capacity.commit();
    target.extend(source.drain());
    Ok(())
}

fn merge_set<K: Copy + Eq + Hash>(
    budget: &dyn Budget,
    source: &mut HashSet<K>,
    target: &mut HashSet<K>,
    capacity: &Cell<u64>,
) -> Result<(), CompilerError> {
    let required = target
        .len()
        .checked_add(source.len())
        .ok_or_else(|| budget.overflow_error())?;
    let mut next = capacity.get();
    reserve_set(budget, target, &mut next, required)?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    capacity.set(next);
    target.extend(source.drain());
    Ok(())
}

fn merge_vec<T>(
    budget: &dyn Budget,
    source: &mut Vec<T>,
    target: &mut Vec<T>,
    capacity: &Cell<u64>,
) -> Result<(), CompilerError> {
    let required = target
        .len()
        .checked_add(source.len())
        .ok_or_else(|| budget.overflow_error())?;
    let mut next = capacity.get();
    reserve_vec(budget, target, &mut next, required)?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    capacity.set(next);
    target.append(source);
    Ok(())
}

#[cfg(test)]
mod tests;
