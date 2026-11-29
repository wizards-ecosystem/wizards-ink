use std::collections::{HashMap, HashSet};

use crate::ast::ExprId;
use crate::check::ModuleTables;
use crate::check::infer::TableStorage;
use crate::check::transaction::PreparedMapCapacity;
use crate::check::transaction::retire::{self, PreparedDiagnosticBatch, add, admit};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_set, reserve_vec};
use crate::span::Span;

use super::storage::{ModuleOutput, PlanMap, Result, TempPlan};
use super::{CallDrops, Drops, WritebackDrops, owned_vec, storage};

const MAP_ENTRY_COMMIT_WORK: u64 = 1;

const BODY_PATCH_COMMIT_WORK: u64 = 3;

const MAP_CAPACITY_COMMITS: u64 = 5;

const MAP_BATCH_COMMITS: u64 = 5;

const BODY_BATCH_COMMIT: u64 = 1;

struct PreparedModule<'diagnostics> {
    diagnostics: PreparedDiagnosticBatch<'diagnostics>,
    temp_capacity: PreparedMapCapacity<'diagnostics>,
    drop_capacity: PreparedMapCapacity<'diagnostics>,
    unwind_capacity: PreparedMapCapacity<'diagnostics>,
    pre_call_capacity: PreparedMapCapacity<'diagnostics>,
    writeback_capacity: PreparedMapCapacity<'diagnostics>,
    target_temps: &'diagnostics mut HashMap<ExprId, u32>,
    target_drops: &'diagnostics mut Drops,
    target_unwind: &'diagnostics mut Drops,
    target_pre_call: &'diagnostics mut CallDrops,
    target_writeback: &'diagnostics mut WritebackDrops,
    target_bodies: &'diagnostics mut HashMap<ExprId, crate::check::BodyInfo>,
    temps: TempPlan,
    drops: PlanMap<(ExprId, Span)>,
    unwind: PlanMap<(ExprId, Span)>,
    pre_call: PlanMap<ExprId>,
    writeback: PlanMap<(ExprId, u32)>,
}

struct PreparedEntries {
    additional: usize,
    terminal_work: u64,
}

pub(super) fn publish(
    budget: &dyn Budget,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    plans: Vec<ModuleOutput>,
) -> Result<()> {
    budget.work(1)?;
    if tables.len() != storage.len() || tables.len() != plans.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let mut prepared = owned_vec(budget)?;
    let mut prepared_capacity = 0;
    reserve_vec(budget, &mut prepared, &mut prepared_capacity, plans.len())?;
    let mut plans = plans.into_iter();
    for (table, storage) in tables.iter_mut().zip(storage) {
        budget.work(1)?;
        let module = plans
            .next()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        prepared.push(prepare_module(budget, table, storage, module)?);
    }
    budget.work(2)?;
    budget.poll()?;
    drop(plans);
    budget.poll()?;
    for module in prepared {
        commit_module(module);
    }
    Ok(())
}

fn prepare_module<'diagnostics>(
    budget: &'diagnostics dyn Budget,
    table: &'diagnostics mut ModuleTables,
    storage: &'diagnostics TableStorage,
    module_plan: ModuleOutput,
) -> Result<PreparedModule<'diagnostics>> {
    let ModuleOutput {
        temps,
        diagnostics,
        drops,
        unwind_drops,
        pre_call_drops,
        writeback_drops,
    } = module_plan;
    let ModuleTables {
        diagnostics: target_diagnostics,
        linear_temps: target_temps,
        drops: target_drops,
        unwind_drops: target_unwind,
        pre_call_drops: target_pre_call,
        writeback_drops: target_writeback,
        bodies: target_bodies,
        ..
    } = table;
    validate_body_patch_keys(budget, &temps.bodies)?;
    let temp_entries = prepare_entries(budget, &temps.values, target_temps, 4)?;
    let drop_entries = prepare_entries(budget, &drops.values, target_drops, 12)?;
    let unwind_entries = prepare_entries(budget, &unwind_drops.values, target_unwind, 12)?;
    let pre_call_entries = prepare_entries(budget, &pre_call_drops.values, target_pre_call, 4)?;
    let writeback_entries = prepare_entries(budget, &writeback_drops.values, target_writeback, 8)?;
    let writeback_capacity = storage.writeback_drops.prepare_reserve_insertions(
        budget,
        target_writeback,
        writeback_entries.additional,
    )?;
    let temp_capacity = storage.linear_temps.prepare_reserve_insertions(
        budget,
        target_temps,
        temp_entries.additional,
    )?;
    let drop_capacity =
        storage
            .drops
            .prepare_reserve_insertions(budget, target_drops, drop_entries.additional)?;
    let unwind_capacity = storage.unwind_drops.prepare_reserve_insertions(
        budget,
        target_unwind,
        unwind_entries.additional,
    )?;
    let pre_call_capacity = storage.pre_call_drops.prepare_reserve_insertions(
        budget,
        target_pre_call,
        pre_call_entries.additional,
    )?;
    let body_work = prepare_body_capacity(budget, target_bodies, &temps.bodies)?;
    let mut terminal_work = fixed_terminal_work(budget)?;
    for entries in [
        &temp_entries,
        &drop_entries,
        &unwind_entries,
        &pre_call_entries,
        &writeback_entries,
    ] {
        terminal_work = add(budget, terminal_work, entries.terminal_work)?;
    }
    terminal_work = add(budget, terminal_work, body_work)?;
    let diagnostic_permit = RetirementPermit::new(budget, 1)?;
    let diagnostics =
        storage.prepare_diagnostic_batch(budget, target_diagnostics, diagnostics.finish())?;
    budget.work(1)?;
    budget.nodes(1)?;
    let module = diagnostic_permit
        .create(|| PreparedModule {
            diagnostics,
            temp_capacity,
            drop_capacity,
            unwind_capacity,
            pre_call_capacity,
            writeback_capacity,
            target_temps,
            target_drops,
            target_unwind,
            target_pre_call,
            target_writeback,
            target_bodies,
            temps,
            drops,
            unwind: unwind_drops,
            pre_call: pre_call_drops,
            writeback: writeback_drops,
        })
        .into_inner();
    budget.work(terminal_work)?;
    budget.poll()?;
    Ok(module)
}

fn commit_module(mut module: PreparedModule<'_>) {
    module.diagnostics.commit_after_poll();
    module.temp_capacity.commit();
    module.drop_capacity.commit();
    module.unwind_capacity.commit();
    module.pre_call_capacity.commit();
    module.writeback_capacity.commit();
    module.target_temps.extend(module.temps.values.drain());
    for (key, drops) in module.drops.values.drain() {
        module.target_drops.insert(key, drops.into_values());
    }
    for (key, drops) in module.unwind.values.drain() {
        module.target_unwind.insert(key, drops.into_values());
    }
    for (key, drops) in module.pre_call.values.drain() {
        module.target_pre_call.insert(key, drops.into_values());
    }
    for (key, drops) in module.writeback.values.drain() {
        module.target_writeback.insert(key, drops.into_values());
    }
    for mut patch in module.temps.bodies.drain(..) {
        let body = module
            .target_bodies
            .get_mut(&patch.key)
            .expect("prepared linear body");
        body.slots += patch.slots.len() as u32;
        body.slot_tys.append(&mut patch.slots);
        body.entry_captures.append(&mut patch.captures);
    }
}

fn validate_body_patch_keys(budget: &dyn Budget, patches: &[storage::BodyPatch]) -> Result<()> {
    budget.nodes(1)?;
    let mut seen = admit(budget, 1, HashSet::new)?;
    let mut capacity = 0;
    let result = (|| {
        reserve_set(budget, &mut seen, &mut capacity, patches.len())?;
        for patch in patches {
            budget.work(1)?;
            budget.lookup(4)?;
            if seen.contains(&patch.key) {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            budget.nodes(1)?;
            let key = retire::admit_fixed(budget, || patch.key)?;
            budget.lookup(4)?;
            budget.poll()?;
            assert!(seen.insert(key), "validated unique linear body key");
        }
        Ok(())
    })();
    retire::finish(budget, seen, result)
}

fn prepare_entries<K: Eq + std::hash::Hash, Staged, Target>(
    budget: &dyn Budget,
    staged: &HashMap<K, Staged>,
    target: &HashMap<K, Target>,
    key_bytes: u64,
) -> Result<PreparedEntries> {
    let mut terminal_work = 0;
    for key in staged.keys() {
        budget.work(1)?;
        budget.lookup(key_bytes)?;
        if target.contains_key(key) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.lookup(key_bytes)?;
        terminal_work = add(budget, terminal_work, MAP_ENTRY_COMMIT_WORK)?;
    }
    Ok(PreparedEntries {
        additional: staged.len(),
        terminal_work,
    })
}

fn prepare_body_capacity(
    budget: &dyn Budget,
    bodies: &mut HashMap<ExprId, crate::check::BodyInfo>,
    patches: &[storage::BodyPatch],
) -> Result<u64> {
    let mut terminal_work = 0;
    for patch in patches {
        budget.work(1)?;
        budget.lookup(4)?;
        let body = bodies
            .get_mut(&patch.key)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let added = u32::try_from(patch.slots.len()).map_err(|_| budget.overflow_error())?;
        body.slots
            .checked_add(added)
            .ok_or_else(|| budget.overflow_error())?;
        let required = body
            .slot_tys
            .len()
            .checked_add(patch.slots.len())
            .ok_or_else(|| budget.overflow_error())?;
        let current = u64::try_from(body.slot_tys.len()).map_err(|_| budget.overflow_error())?;
        let mut logical = crate::compiler_control::logical_capacity_growth(0, current)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut body.slot_tys, &mut logical, required)?;
        if !patch.captures.is_empty() {
            let required = body
                .entry_captures
                .len()
                .checked_add(patch.captures.len())
                .ok_or_else(|| budget.overflow_error())?;
            let current =
                u64::try_from(body.entry_captures.len()).map_err(|_| budget.overflow_error())?;
            let mut logical = crate::compiler_control::logical_capacity_growth(0, current)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut body.entry_captures, &mut logical, required)?;
        }
        budget.lookup(4)?;
        let slots = u64::try_from(patch.slots.len()).map_err(|_| budget.overflow_error())?;
        terminal_work = add(
            budget,
            terminal_work,
            add(budget, BODY_PATCH_COMMIT_WORK, slots)?,
        )?;
    }
    Ok(terminal_work)
}

fn fixed_terminal_work(budget: &dyn Budget) -> Result<u64> {
    let work = add(budget, MAP_CAPACITY_COMMITS, MAP_BATCH_COMMITS)?;
    add(budget, work, BODY_BATCH_COMMIT)
}
