use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::check::infer::TableStorage;
use crate::check::transaction::MapStorage;
use crate::check::transaction::retire::{self, Transferred};
use crate::check::{ModuleTables, output};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_set, reserve_vec};

pub(in crate::check) struct BodyResult {
    tables: Transferred<ModuleTables>,
    storage: Transferred<TableStorage>,
}

impl BodyResult {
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
            expr_tys,
            pat_tys
        ),
        sets(float_exprs),
        vectors(diagnostics, bindings, holes)
    );
    budget.poll()
}
