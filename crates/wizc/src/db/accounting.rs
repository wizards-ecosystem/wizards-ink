use std::collections::HashMap;
use std::sync::Arc;

use crate::compiler_control::{ACCOUNTING_VERSION, CompilerControl, CompilerError, CompilerUsage};
use crate::lower::Lowered;
use crate::project::ModuleData;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct SourceKey {
    pub(super) file: Arc<str>,
    pub(super) text: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ModuleKey {
    pub(super) name: Arc<str>,
    pub(super) original_path: Arc<str>,
    pub(super) source: SourceKey,
    pub(super) is_prelude: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ProgramKey {
    pub(super) modules: Arc<[ModuleKey]>,
    pub(super) entry: usize,
    pub(super) implicit_prelude: Option<ModuleKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum PhaseKey {
    Lex(SourceKey),
    Parse(SourceKey),
    Lower(SourceKey),
    Analyze(ModuleKey),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AnalysisPurpose {
    Check,
    ImportDiscovery,
    Speculation { selection: Arc<str> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AnalysisRole {
    pub(crate) root: Arc<str>,
    pub(crate) purpose: AnalysisPurpose,
}

#[derive(Clone)]
pub(super) enum PhaseValue {
    Lex(Arc<Lexed>),
    Parse(Arc<Parsed>),
    Lower(Arc<Lowered>),
    Analyze(Arc<ModuleData>),
}

impl PhaseValue {
    fn matches(&self, key: &PhaseKey) -> bool {
        matches!(
            (self, key),
            (Self::Lex(_), PhaseKey::Lex(_))
                | (Self::Parse(_), PhaseKey::Parse(_))
                | (Self::Lower(_), PhaseKey::Lower(_))
                | (Self::Analyze(_), PhaseKey::Analyze(_))
        )
    }
}

pub(super) struct CompletedPhase {
    pub(super) key: PhaseKey,
    pub(super) value: PhaseValue,
    pub(super) exclusive: CompilerUsage,
    pub(super) dependencies: Vec<Arc<CompletedPhase>>,
}

pub(super) struct Ledger {
    control: CompilerControl,
    indexes: HashMap<(AnalysisRole, PhaseKey), usize>,
    entries: Vec<Entry>,
    brand: Arc<()>,
}

pub(super) struct PhaseAccount {
    brand: Arc<()>,
    index: usize,
}

#[derive(Default)]
struct Entry {
    charged: CompilerUsage,
    completed: Option<Arc<CompletedPhase>>,
    visiting: bool,
    begun: bool,
}

enum Visit {
    Enter(Arc<CompletedPhase>),
    Finish(usize, Arc<CompletedPhase>),
}

fn stop(control: &CompilerControl, error: CompilerError) -> CompilerError {
    control.stop(error.clone());
    control.stop_reason().unwrap_or(error)
}

fn overflow(control: &CompilerControl) -> CompilerError {
    stop(
        control,
        CompilerError::BudgetExceeded {
            accounting_version: ACCOUNTING_VERSION,
            limits: control.limits(),
        },
    )
}

fn reserve<T>(
    control: &CompilerControl,
    values: &mut Vec<T>,
    additional: usize,
) -> Result<(), CompilerError> {
    control.poll()?;
    values
        .len()
        .checked_add(additional)
        .ok_or_else(|| overflow(control))?;
    values
        .try_reserve(additional)
        .map_err(|_| stop(control, CompilerError::AllocationFailed))?;
    control.poll()
}

impl Ledger {
    pub(super) fn new(control: CompilerControl) -> Self {
        Self {
            control,
            indexes: HashMap::new(),
            entries: Vec::new(),
            brand: Arc::new(()),
        }
    }

    pub(super) fn lookup(
        &self,
        role: &AnalysisRole,
        key: &PhaseKey,
    ) -> Result<Option<Arc<CompletedPhase>>, CompilerError> {
        let control = &self.control;
        control.poll()?;
        let found = self
            .indexes
            .get(&(role.clone(), key.clone()))
            .and_then(|index| self.entries[*index].completed.clone());
        control.poll()?;
        Ok(found)
    }

    fn index(&mut self, role: &AnalysisRole, key: &PhaseKey) -> Result<usize, CompilerError> {
        let control = &self.control;
        control.poll()?;
        let key = (role.clone(), key.clone());
        if let Some(index) = self.indexes.get(&key).copied() {
            control.poll()?;
            return Ok(index);
        }
        reserve(control, &mut self.entries, 1)?;
        self.indexes
            .try_reserve(1)
            .map_err(|_| stop(control, CompilerError::AllocationFailed))?;
        control.poll()?;
        let index = self.entries.len();
        self.entries.push(Entry::default());
        self.indexes.insert(key, index);
        Ok(index)
    }

    pub(super) fn begin(
        &mut self,
        role: &AnalysisRole,
        key: &PhaseKey,
    ) -> Result<PhaseAccount, CompilerError> {
        let index = self.index(role, key)?;
        let control = &self.control;
        let entry = &mut self.entries[index];
        if entry.begun || entry.visiting || entry.completed.is_some() {
            return Err(stop(control, CompilerError::Invalidated));
        }
        entry.begun = true;
        Ok(PhaseAccount {
            brand: self.brand.clone(),
            index,
        })
    }

    pub(super) fn precharge(
        &mut self,
        account: &PhaseAccount,
        usage: CompilerUsage,
    ) -> Result<CompilerUsage, CompilerError> {
        let control = &self.control;
        control.poll()?;
        if !Arc::ptr_eq(&self.brand, &account.brand) {
            return Err(stop(control, CompilerError::Invalidated));
        }
        let entry = self
            .entries
            .get_mut(account.index)
            .ok_or_else(|| stop(control, CompilerError::Invalidated))?;
        if !entry.begun || entry.completed.is_some() || entry.visiting {
            return Err(stop(control, CompilerError::Invalidated));
        }
        let next = entry
            .charged
            .checked_add(usage)
            .ok_or_else(|| overflow(control))?;
        control.charge(usage)?;
        entry.charged = next;
        Ok(next)
    }

    pub(super) fn admit(
        &mut self,
        role: &AnalysisRole,
        root: Arc<CompletedPhase>,
    ) -> Result<Arc<CompletedPhase>, CompilerError> {
        let control = &self.control.clone();
        let mut pending = Vec::new();
        reserve(control, &mut pending, 1)?;
        pending.push(Visit::Enter(root.clone()));
        while let Some(visit) = pending.pop() {
            control.poll()?;
            match visit {
                Visit::Enter(node) => {
                    if !node.value.matches(&node.key) {
                        return Err(stop(control, CompilerError::Invalidated));
                    }
                    let index = self.index(role, &node.key)?;
                    let entry = &mut self.entries[index];
                    if let Some(completed) = &entry.completed {
                        if completed.exclusive != node.exclusive
                            || completed.dependencies.len() != node.dependencies.len()
                        {
                            return Err(stop(control, CompilerError::Invalidated));
                        }
                        for (previous, next) in
                            completed.dependencies.iter().zip(&node.dependencies)
                        {
                            control.poll()?;
                            if previous.key != next.key {
                                return Err(stop(control, CompilerError::Invalidated));
                            }
                        }
                        if !Arc::ptr_eq(completed, &node) {
                            reserve(control, &mut pending, node.dependencies.len())?;
                            for dependency in node.dependencies.iter().rev() {
                                control.poll()?;
                                pending.push(Visit::Enter(dependency.clone()));
                            }
                        }
                        continue;
                    }
                    if entry.visiting || node.exclusive.checked_sub(entry.charged).is_none() {
                        return Err(stop(control, CompilerError::Invalidated));
                    }
                    entry.visiting = true;
                    let additional = node
                        .dependencies
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| overflow(control))?;
                    reserve(control, &mut pending, additional)?;
                    pending.push(Visit::Finish(index, node.clone()));
                    for dependency in node.dependencies.iter().rev() {
                        control.poll()?;
                        pending.push(Visit::Enter(dependency.clone()));
                    }
                }
                Visit::Finish(index, node) => {
                    let entry = &mut self.entries[index];
                    let remaining = node
                        .exclusive
                        .checked_sub(entry.charged)
                        .ok_or_else(|| stop(control, CompilerError::Invalidated))?;
                    control.charge(remaining)?;
                    entry.charged = node.exclusive;
                    entry.visiting = false;
                    entry.begun = false;
                    entry.completed = Some(node);
                }
            }
        }
        self.lookup(role, &root.key)?
            .ok_or_else(|| stop(control, CompilerError::Invalidated))
    }
}

#[cfg(test)]
mod tests;
