use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use crate::check::infer::TableStorage;
use crate::check::transaction::MapStorage;
use crate::check::transaction::retire::{
    self, Transferred, prepare_frozen_work as prepare_retirement_work,
};
use crate::check::{ModuleTables, output};
use crate::compiler_control::CompilerError;
use crate::compiler_control::LOGICAL_SLOT_BYTES;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_set, reserve_vec};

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
        .map(|(_, result)| result)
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

    #[expect(clippy::too_many_arguments)]
    pub(super) fn prepare(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        coordinates: &super::components::Coordinates,
        identity: &super::rebind::Bindings,
        module: usize,
        key: &Arc<super::identity::Identity>,
        span: crate::span::Span,
        source: &str,
        body: BodyResult,
        events: Vec<super::dependencies::Lookup>,
        constant_ty: Option<&crate::check::types::Ty>,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<Arc<Self>, CompilerError> {
        use super::components::BindingCollector;
        use super::identity::{Identity, owned_text, source_slice};
        let result = body.freeze(budget)?;
        let collector = BindingCollector::new(budget)?;
        let observer = |value| collector.observe(budget, value);
        let rebinding = super::rebind::Rebinding {
            budget,
            bindings: identity,
            module,
            observer: Some(&observer),
        };
        rebinding.tables(&result.tables, target, storage)?;
        let type_owner = RetirementPermit::new(budget, 1)?;
        let constant_ty = constant_ty.map(|ty| rebinding.ty(ty)).transpose()?;
        let constant_ty = type_owner.create(|| constant_ty).into_inner();
        let projection = collector.finish(budget, world, catalog, coordinates, key, span)?;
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
        let dependencies =
            super::dependencies::Dependencies::capture(budget, world, catalog, events, &keys);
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
        let source = owned_text(budget, source_slice(budget, source, span)?)?;
        let retirement_work = prepare_retirement_work(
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
                module,
                result,
                projection,
                dependencies,
                constant_ty,
                retirement_work,
            })
            .into_inner();
        Ok(handle.create(|| Arc::new(body)).into_inner())
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn reuse(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        coordinates: &super::components::Coordinates,
        current_identity: &super::rebind::Bindings,
        source: &str,
        span: crate::span::Span,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<Option<Option<crate::check::types::PrepaidTy>>, CompilerError> {
        use super::identity::source_slice;
        let Some(dependencies) = &self.dependencies else {
            return Ok(None);
        };
        if !crate::compiler_control::materialize::text_eq(
            budget,
            &self.source,
            source_slice(budget, source, span)?,
        )? || !dependencies.valid(budget, world, catalog)?
        {
            return Ok(None);
        }
        let Some(bindings) = self.projection.resolve_bindings(
            budget,
            world,
            catalog,
            coordinates,
            current_identity,
        )?
        else {
            return Ok(None);
        };
        let rebinding = super::rebind::Rebinding {
            budget,
            bindings: &bindings,
            module: self.module,
            observer: None,
        };
        let assembly = rebinding
            .tables(&self.result.tables, target, storage)
            .and_then(|()| {
                self.constant_ty
                    .as_ref()
                    .map(|ty| rebinding.ty_prepaid(ty))
                    .transpose()
            });
        match assembly {
            Ok(assembly) => {
                retire::finish(budget, bindings, Ok(()))?;
                Ok(Some(assembly))
            }
            Err(error) => Err(retire::reject_owner(budget, bindings, error)),
        }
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
        retire::frozen_work(budget, &self.retirement_work)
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

pub(super) fn merge_vec<T>(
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
            name_res,
            marked_names,
            storage_roots,
            call_res,
            call_type_args,
            dictionaries,
            field_res,
            index_kind,
            pat_res,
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

#[cfg(test)]
mod tests;
