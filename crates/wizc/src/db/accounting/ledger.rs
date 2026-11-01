use std::collections::HashMap;
use std::sync::Arc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    Prepaid, RetirementPermit, next_len, reserve_map, reserve_vec,
};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerUsage};

use super::plan::{GraphPlan, PlanTarget};
use super::{CompletedPhase, MAP_KEY_BYTES, MAX_PHASE_NODES, PhaseKey, RoleHandle, invalid};

#[derive(Clone, Copy)]
pub(super) struct NewRecord {
    key: PhaseKey,
    index: usize,
}

pub(super) enum PreparedIndexes {
    ExistingRole {
        role: RoleHandle,
        capacity: u64,
        records: [Option<Prepaid<NewRecord>>; MAX_PHASE_NODES],
        len: usize,
    },
    NewRole {
        role: RoleHandle,
        roles_capacity: u64,
        entry: Prepaid<RoleEntry>,
    },
}

impl PreparedIndexes {
    fn commit_map_operations(&self) -> usize {
        match self {
            Self::ExistingRole { len, .. } => 1 + len,
            Self::NewRole { .. } => 1,
        }
    }
}

enum PreparedEntry {
    Existing {
        index: usize,
        exclusive: CompilerUsage,
        completed: Prepaid<Arc<CompletedPhase>>,
    },
    New(Prepaid<Entry>),
}

struct PreparedEntries {
    entries: [Option<PreparedEntry>; MAX_PHASE_NODES],
    records: [Option<NewRecord>; MAX_PHASE_NODES],
    record_len: usize,
}

enum PreparedResult {
    Incoming,
    Retained(Prepaid<Arc<CompletedPhase>>),
}

struct PreparedAdmission {
    entries: [Option<PreparedEntry>; MAX_PHASE_NODES],
    entry_len: usize,
    entries_capacity: u64,
    indexes: Option<PreparedIndexes>,
    result: PreparedResult,
}

#[expect(clippy::allow_attributes)]
#[allow(
    clippy::large_enum_variant,
    reason = "variants retain one bounded, precharged publication plan"
)]
pub(super) enum PreparedBegin {
    Existing {
        account: PhaseAccount,
        index: usize,
    },
    New {
        account: PhaseAccount,
        entry: Prepaid<Entry>,
        entries_capacity: u64,
        indexes: PreparedIndexes,
    },
}

impl Ledger {
    pub(in crate::db) fn new(control: CompilerControl) -> Self {
        Self {
            control,
            roles: HashMap::new(),
            roles_capacity: 0,
            entries: Vec::new(),
            entries_capacity: 0,
            brand: Arc::new(()),
        }
    }

    pub(in crate::db) fn lookup(
        &self,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        self.lookup_with(&self.control, role, key)
    }

    pub(in crate::db) fn begin(
        &mut self,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<PhaseAccount, CompilerError> {
        let meter = self.control.clone();
        let prepared = self.prepare_begin(&meter, role, key)?;
        Ok(self.commit_begin(prepared))
    }

    #[cfg(test)]
    pub(in crate::db) fn precharge(
        &mut self,
        account: &PhaseAccount,
        usage: CompilerUsage,
    ) -> Result<(), CompilerError> {
        let meter = self.control.clone();
        self.precharge_with(&meter, account, usage)
    }

    #[inline]
    pub(in crate::db) fn precharge_with(
        &mut self,
        meter: &impl Budget,
        account: &PhaseAccount,
        usage: CompilerUsage,
    ) -> Result<(), CompilerError> {
        self.precharge_update_with(
            meter,
            account,
            |current| current.checked_add(usage),
            || meter.charge(usage),
        )
    }

    pub(in crate::db) fn precharge_work_with(
        &mut self,
        meter: &impl Budget,
        account: &PhaseAccount,
        work: u64,
    ) -> Result<(), CompilerError> {
        self.precharge_update_with(
            meter,
            account,
            |mut current| {
                current.work = current.work.checked_add(work)?;
                Some(current)
            },
            || meter.work(work),
        )
    }

    pub(in crate::db) fn precharge_storage_with(
        &mut self,
        meter: &impl Budget,
        account: &PhaseAccount,
        storage: u64,
    ) -> Result<(), CompilerError> {
        self.precharge_update_with(
            meter,
            account,
            |mut current| {
                current.storage = current.storage.checked_add(storage)?;
                Some(current)
            },
            || meter.storage(storage),
        )
    }

    pub(in crate::db) fn charged_with(
        &self,
        meter: &impl Budget,
        account: &PhaseAccount,
    ) -> Result<CompilerUsage, CompilerError> {
        meter.poll()?;
        if !self.owns_open_entry(account) {
            return invalid(meter);
        }
        Ok(self.entries[account.index].charged)
    }

    pub(in crate::db) fn admit(
        &mut self,
        role: RoleHandle,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let meter = self.control.clone();
        self.admit_with(&meter, role, root)
    }

    pub(super) fn prepare_begin(
        &mut self,
        budget: &dyn Budget,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<PreparedBegin, CompilerError> {
        budget.poll()?;
        let existing = match self.role_entry(budget, role)? {
            Some(entry) => Self::phase_index(budget, entry, key)?,
            None => None,
        };
        let account = PhaseAccount {
            brand: Arc::clone(&self.brand),
            index: existing.unwrap_or(self.entries.len()),
        };
        if let Some(index) = existing {
            budget.work(1)?;
            let Some(entry) = self.entries.get(index) else {
                return invalid(budget);
            };
            if entry.begun || entry.completed.is_some() {
                return invalid(budget);
            }
            budget.poll()?;
            return Ok(PreparedBegin::Existing { account, index });
        }

        let required = next_len(budget, self.entries.len())?;
        let mut entries_capacity = self.entries_capacity;
        reserve_vec(budget, &mut self.entries, &mut entries_capacity, required)?;
        let entry = RetirementPermit::new(budget, 1)?.create(|| Entry {
            begun: true,
            ..Entry::default()
        });
        let records = [
            Some(NewRecord {
                key,
                index: self.entries.len(),
            }),
            None,
            None,
            None,
        ];
        let indexes = self
            .prepare_indexes(budget, role, &records, 1)?
            .expect("one new record prepares indexes");
        Self::prepay_commit_maps(budget, Some(&indexes))?;
        budget.poll()?;
        Ok(PreparedBegin::New {
            account,
            entry,
            entries_capacity,
            indexes,
        })
    }

    pub(super) fn commit_begin(&mut self, prepared: PreparedBegin) -> PhaseAccount {
        match prepared {
            PreparedBegin::Existing { account, index } => {
                self.entries[index].begun = true;
                account
            }
            PreparedBegin::New {
                account,
                entry,
                entries_capacity,
                indexes,
            } => {
                self.entries.push(entry.into_inner());
                self.entries_capacity = entries_capacity;
                self.commit_indexes(indexes);
                account
            }
        }
    }

    pub(super) fn admit_with(
        &mut self,
        budget: &dyn Budget,
        role: RoleHandle,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let prepared = self.prepare_admission(budget, role, &root)?;
        Ok(self.commit_admission(prepared).unwrap_or(root))
    }

    pub(super) fn phase_index(
        budget: &dyn Budget,
        entry: &RoleEntry,
        key: PhaseKey,
    ) -> Result<Option<usize>, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(entry.phases.get(&key).copied())
    }

    fn lookup_with(
        &self,
        budget: &dyn Budget,
        role: RoleHandle,
        key: PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        budget.poll()?;
        let Some(entry) = self.role_entry(budget, role)? else {
            budget.poll()?;
            return Ok(None);
        };
        let Some(index) = Self::phase_index(budget, entry, key)? else {
            budget.poll()?;
            return Ok(None);
        };
        budget.work(1)?;
        let Some(completed) = self.entries[index].completed.as_ref() else {
            budget.poll()?;
            return Ok(None);
        };
        let retained = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(completed));
        budget.poll()?;
        Ok(Some(retained.into_inner()))
    }

    fn precharge_update_with(
        &mut self,
        meter: &impl Budget,
        account: &PhaseAccount,
        update: impl FnOnce(CompilerUsage) -> Option<CompilerUsage>,
        admit: impl FnOnce() -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
        meter.poll()?;
        if !self.owns_open_entry(account) {
            return invalid(meter);
        }
        let entry = &mut self.entries[account.index];
        let Some(next) = update(entry.charged) else {
            return Err(meter.overflow_error());
        };
        admit()?;
        entry.charged = next;
        Ok(())
    }

    fn owns_open_entry(&self, account: &PhaseAccount) -> bool {
        Arc::ptr_eq(&self.brand, &account.brand)
            && self
                .entries
                .get(account.index)
                .is_some_and(|entry| entry.begun && entry.completed.is_none())
    }

    fn role_entry(
        &self,
        budget: &dyn Budget,
        role: RoleHandle,
    ) -> Result<Option<&RoleEntry>, CompilerError> {
        budget.lookup(MAP_KEY_BYTES)?;
        Ok(self.roles.get(&role))
    }

    fn prepare_indexes(
        &mut self,
        budget: &dyn Budget,
        role: RoleHandle,
        records: &[Option<NewRecord>; MAX_PHASE_NODES],
        record_len: usize,
    ) -> Result<Option<PreparedIndexes>, CompilerError> {
        if record_len == 0 {
            return Ok(None);
        }
        let mut prepaid: [Option<Prepaid<NewRecord>>; MAX_PHASE_NODES] =
            std::array::from_fn(|_| None);
        for (prepaid, record) in prepaid.iter_mut().zip(records).take(record_len) {
            let record = record.expect("a prepared record below the record count");
            *prepaid = Some(RetirementPermit::new(budget, 1)?.create(|| record));
        }
        budget.lookup(MAP_KEY_BYTES)?;
        if let Some(entry) = self.roles.get_mut(&role) {
            let required = entry
                .phases
                .len()
                .checked_add(record_len)
                .ok_or_else(|| budget.overflow_error())?;
            let mut capacity = entry.capacity;
            reserve_map(budget, &mut entry.phases, &mut capacity, required)?;
            return Ok(Some(PreparedIndexes::ExistingRole {
                role,
                capacity,
                records: prepaid,
                len: record_len,
            }));
        }
        let mut entry = RetirementPermit::new(budget, 1)?.create(|| RoleEntry {
            phases: HashMap::new(),
            capacity: 0,
        });
        let mut capacity = 0;
        reserve_map(
            budget,
            &mut entry.as_mut().phases,
            &mut capacity,
            record_len,
        )?;
        entry.as_mut().capacity = capacity;
        for record in prepaid.iter_mut().take(record_len) {
            budget.lookup(MAP_KEY_BYTES)?;
            let record = record
                .take()
                .expect("a prepaid record below the record count")
                .into_inner();
            entry.as_mut().phases.insert(record.key, record.index);
        }
        let required = next_len(budget, self.roles.len())?;
        let mut roles_capacity = self.roles_capacity;
        reserve_map(budget, &mut self.roles, &mut roles_capacity, required)?;
        Ok(Some(PreparedIndexes::NewRole {
            role,
            roles_capacity,
            entry,
        }))
    }

    fn prepay_commit_maps(
        budget: &dyn Budget,
        indexes: Option<&PreparedIndexes>,
    ) -> Result<(), CompilerError> {
        if let Some(indexes) = indexes {
            for _ in 0..indexes.commit_map_operations() {
                budget.lookup(MAP_KEY_BYTES)?;
            }
        }
        Ok(())
    }

    fn commit_indexes(&mut self, indexes: PreparedIndexes) {
        match indexes {
            PreparedIndexes::ExistingRole {
                role,
                capacity,
                mut records,
                len,
            } => {
                let entry = self
                    .roles
                    .get_mut(&role)
                    .expect("prepared role entry remains present");
                entry.capacity = capacity;
                for record in records.iter_mut().take(len) {
                    let record = record
                        .take()
                        .expect("a prepaid record below the record count")
                        .into_inner();
                    entry.phases.insert(record.key, record.index);
                }
            }
            PreparedIndexes::NewRole {
                role,
                roles_capacity,
                entry,
            } => {
                self.roles_capacity = roles_capacity;
                self.roles.insert(role, entry.into_inner());
            }
        }
    }

    fn prepare_admission(
        &mut self,
        budget: &dyn Budget,
        role: RoleHandle,
        root: &Arc<CompletedPhase>,
    ) -> Result<PreparedAdmission, CompilerError> {
        budget.poll()?;
        let plan = self.prepare_graph(budget, self.role_entry(budget, role)?, root)?;
        let new_count = plan
            .committed()
            .filter(|planned| matches!(planned.target, PlanTarget::New))
            .count();
        let required = self
            .entries
            .len()
            .checked_add(new_count)
            .ok_or_else(|| budget.overflow_error())?;
        let mut entries_capacity = self.entries_capacity;
        reserve_vec(budget, &mut self.entries, &mut entries_capacity, required)?;
        let PreparedEntries {
            entries,
            records,
            record_len,
        } = prepare_entries(budget, &plan, self.entries.len())?;
        let indexes = self.prepare_indexes(budget, role, &records, record_len)?;
        let result = self.prepare_result(budget, &plan)?;
        Self::prepay_commit_maps(budget, indexes.as_ref())?;
        budget.charge(plan.remaining)?;
        budget.poll()?;
        Ok(PreparedAdmission {
            entries,
            entry_len: plan.commit_len,
            entries_capacity,
            indexes,
            result,
        })
    }

    fn commit_admission(&mut self, mut prepared: PreparedAdmission) -> Option<Arc<CompletedPhase>> {
        for entry in prepared.entries.iter_mut().take(prepared.entry_len) {
            match entry
                .take()
                .expect("a prepared entry below the entry count")
            {
                PreparedEntry::Existing {
                    index,
                    exclusive,
                    completed,
                } => {
                    let entry = &mut self.entries[index];
                    entry.charged = exclusive;
                    entry.completed = Some(completed.into_inner());
                    entry.begun = false;
                }
                PreparedEntry::New(entry) => self.entries.push(entry.into_inner()),
            }
        }
        self.entries_capacity = prepared.entries_capacity;
        if let Some(indexes) = prepared.indexes {
            self.commit_indexes(indexes);
        }
        match prepared.result {
            PreparedResult::Incoming => None,
            PreparedResult::Retained(retained) => Some(retained.into_inner()),
        }
    }

    fn prepare_result(
        &self,
        budget: &dyn Budget,
        plan: &GraphPlan<'_>,
    ) -> Result<PreparedResult, CompilerError> {
        match plan.node(0).target {
            PlanTarget::Complete { index } => {
                budget.work(1)?;
                let completed = self.entries[index]
                    .completed
                    .as_ref()
                    .expect("complete planned entry remains complete");
                Ok(PreparedResult::Retained(
                    RetirementPermit::new(budget, 1)?.create(|| Arc::clone(completed)),
                ))
            }
            PlanTarget::New | PlanTarget::Incomplete { .. } => Ok(PreparedResult::Incoming),
        }
    }
}

fn prepare_entries(
    budget: &dyn Budget,
    plan: &GraphPlan<'_>,
    mut next_index: usize,
) -> Result<PreparedEntries, CompilerError> {
    let mut entries: [Option<PreparedEntry>; MAX_PHASE_NODES] = std::array::from_fn(|_| None);
    let mut records: [Option<NewRecord>; MAX_PHASE_NODES] = [None; MAX_PHASE_NODES];
    let mut record_len = 0;
    for (prepared_index, planned) in plan.committed().enumerate() {
        let completed = RetirementPermit::new(budget, 1)?.create(|| Arc::clone(planned.node));
        entries[prepared_index] = Some(match planned.target {
            PlanTarget::Incomplete { index } => PreparedEntry::Existing {
                index,
                exclusive: planned.node.exclusive,
                completed,
            },
            PlanTarget::New => {
                let index = next_index;
                next_index = next_index
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                records[record_len] = Some(NewRecord {
                    key: planned.node.key(),
                    index,
                });
                record_len += 1;
                PreparedEntry::New(RetirementPermit::new(budget, 1)?.create(|| Entry {
                    charged: planned.node.exclusive,
                    completed: Some(completed.into_inner()),
                    begun: false,
                }))
            }
            PlanTarget::Complete { .. } => unreachable!("complete entries do not commit"),
        });
    }
    Ok(PreparedEntries {
        entries,
        records,
        record_len,
    })
}

pub(in crate::db) struct Ledger {
    pub(super) control: CompilerControl,
    pub(super) roles: HashMap<RoleHandle, RoleEntry>,
    pub(super) roles_capacity: u64,
    pub(super) entries: Vec<Entry>,
    pub(super) entries_capacity: u64,
    pub(super) brand: Arc<()>,
}

pub(in crate::db) struct PhaseAccount {
    pub(super) brand: Arc<()>,
    pub(super) index: usize,
}

pub(super) struct RoleEntry {
    pub(super) phases: HashMap<PhaseKey, usize>,
    pub(super) capacity: u64,
}

#[derive(Default)]
pub(super) struct Entry {
    pub(super) charged: CompilerUsage,
    pub(super) completed: Option<Arc<CompletedPhase>>,
    pub(super) begun: bool,
}
