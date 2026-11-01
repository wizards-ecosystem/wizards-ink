use std::cmp::Ordering;

use crate::check::transaction::retire::{Retirement, add, admit, admit_fixed};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;

use super::MAX_CLAUSES;

type Result<T> = std::result::Result<T, CompilerError>;

#[derive(Debug)]
pub(super) struct Clause {
    pub(super) params: Vec<u32>,
    capacity: u64,
}

impl Clause {
    fn new(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        admit(budget, 2, || Self {
            params: Vec::new(),
            capacity: 0,
        })
    }

    fn push(&mut self, budget: &dyn Budget, make: impl FnOnce() -> u32) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        let required = self
            .params
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.params, &mut self.capacity, required)?;
        self.params.push(admit_fixed(budget, make)?);
        Ok(())
    }

    fn copy(&self, budget: &dyn Budget) -> Result<Self> {
        let mut copied = Self::new(budget)?;
        reserve_vec(
            budget,
            &mut copied.params,
            &mut copied.capacity,
            self.params.len(),
        )?;
        for param in &self.params {
            copied.push(budget, || *param)?;
        }
        Ok(copied)
    }

    fn compare(&self, budget: &dyn Budget, other: &Self) -> Result<Ordering> {
        budget.work(1)?;
        for (left, right) in self.params.iter().zip(&other.params) {
            budget.work(1)?;
            let compared = left.cmp(right);
            if compared != Ordering::Equal {
                return Ok(compared);
            }
        }
        budget.work(1)?;
        Ok(self.params.len().cmp(&other.params.len()))
    }

    fn subset(&self, budget: &dyn Budget, other: &Self) -> Result<bool> {
        budget.work(1)?;
        let mut index = 0;
        for param in &self.params {
            budget.work(1)?;
            loop {
                budget.work(1)?;
                let Some(candidate) = other.params.get(index) else {
                    return Ok(false);
                };
                match candidate.cmp(param) {
                    Ordering::Less => index += 1,
                    Ordering::Equal => {
                        index += 1;
                        break;
                    }
                    Ordering::Greater => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    fn union(&self, budget: &dyn Budget, other: &Self) -> Result<Self> {
        let mut union = Self::new(budget)?;
        let (mut left, mut right) = (0, 0);
        while left < self.params.len() || right < other.params.len() {
            budget.work(1)?;
            match (self.params.get(left), other.params.get(right)) {
                (Some(a), Some(b)) => {
                    budget.work(1)?;
                    match a.cmp(b) {
                        Ordering::Less => {
                            union.push(budget, || *a)?;
                            left += 1;
                        }
                        Ordering::Equal => {
                            union.push(budget, || *a)?;
                            left += 1;
                            right += 1;
                        }
                        Ordering::Greater => {
                            union.push(budget, || *b)?;
                            right += 1;
                        }
                    }
                }
                (Some(a), None) => {
                    union.push(budget, || *a)?;
                    left += 1;
                }
                (None, Some(b)) => {
                    union.push(budget, || *b)?;
                    right += 1;
                }
                (None, None) => unreachable!("a clause left in either formula"),
            }
        }
        Ok(union)
    }

    fn retire(self, budget: &dyn Budget) -> Result<()> {
        budget.work(self.retirement_work_in(budget)?)
    }
}

impl Retirement for Clause {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(2)?;
        let mut work = 2;
        for _ in &self.params {
            budget.work(1)?;
            work = add(budget, work, 1)?;
        }
        Ok(work)
    }
}

#[derive(Debug)]
pub(super) struct Formula {
    pub(super) clauses: Vec<Clause>,
    capacity: u64,
}

impl Formula {
    pub(super) fn never(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        admit(budget, 2, || Self {
            clauses: Vec::new(),
            capacity: 0,
        })
    }

    pub(super) fn always(budget: &dyn Budget) -> Result<Self> {
        let mut formula = Self::never(budget)?;
        let clause = Clause::new(budget)?;
        formula.append(budget, clause)?;
        Ok(formula)
    }

    pub(super) fn param(budget: &dyn Budget, index: u32) -> Result<Self> {
        let mut formula = Self::never(budget)?;
        let mut clause = Clause::new(budget)?;
        clause.push(budget, || index)?;
        formula.append(budget, clause)?;
        Ok(formula)
    }

    pub(super) fn is_never(&self, budget: &dyn Budget) -> Result<bool> {
        budget.work(1)?;
        Ok(self.clauses.is_empty())
    }

    pub(super) fn copy(&self, budget: &dyn Budget) -> Result<Self> {
        let mut copied = Self::never(budget)?;
        reserve_vec(
            budget,
            &mut copied.clauses,
            &mut copied.capacity,
            self.clauses.len(),
        )?;
        for clause in &self.clauses {
            let clause = clause.copy(budget)?;
            copied.append(budget, clause)?;
        }
        Ok(copied)
    }

    pub(super) fn equal(&self, budget: &dyn Budget, other: &Self) -> Result<bool> {
        budget.work(1)?;
        if self.clauses.len() != other.clauses.len() {
            return Ok(false);
        }
        for (left, right) in self.clauses.iter().zip(&other.clauses) {
            budget.work(1)?;
            if left.compare(budget, right)? != Ordering::Equal {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn or(self, budget: &dyn Budget, other: Self) -> Result<Self> {
        let mut union = Self::never(budget)?;
        let (mut left, mut right) = (0, 0);
        while left < self.clauses.len() || right < other.clauses.len() {
            budget.work(1)?;
            let clause = match (self.clauses.get(left), other.clauses.get(right)) {
                (Some(a), Some(b)) => match a.compare(budget, b)? {
                    Ordering::Less => {
                        left += 1;
                        a.copy(budget)?
                    }
                    Ordering::Equal => {
                        left += 1;
                        right += 1;
                        a.copy(budget)?
                    }
                    Ordering::Greater => {
                        right += 1;
                        b.copy(budget)?
                    }
                },
                (Some(a), None) => {
                    left += 1;
                    a.copy(budget)?
                }
                (None, Some(b)) => {
                    right += 1;
                    b.copy(budget)?
                }
                (None, None) => unreachable!("a clause left in either formula"),
            };
            union.append(budget, clause)?;
        }
        let minimal = union.minimal(budget)?;
        self.retire(budget)?;
        other.retire(budget)?;
        Ok(minimal)
    }

    pub(super) fn and(self, budget: &dyn Budget, other: Self) -> Result<Self> {
        budget.work(1)?;
        let conjunction = if self.clauses.len().saturating_mul(other.clauses.len()) > MAX_CLAUSES {
            Self::always(budget)?
        } else {
            let mut clauses = Self::never(budget)?;
            for left in &self.clauses {
                budget.work(1)?;
                for right in &other.clauses {
                    budget.work(1)?;
                    clauses.insert(budget, left.union(budget, right)?)?;
                }
            }
            clauses.minimal(budget)?
        };
        self.retire(budget)?;
        other.retire(budget)?;
        Ok(conjunction)
    }

    pub(super) fn apply(&self, budget: &dyn Budget, args: &[Self]) -> Result<Self> {
        let mut applied = Self::never(budget)?;
        for clause in &self.clauses {
            budget.work(1)?;
            let mut conjunction = Self::always(budget)?;
            for index in &clause.params {
                budget.work(1)?;
                let arg = match args.get(*index as usize) {
                    Some(arg) => arg.copy(budget)?,
                    None => Self::always(budget)?,
                };
                conjunction = conjunction.and(budget, arg)?;
            }
            applied = applied.or(budget, conjunction)?;
        }
        Ok(applied)
    }

    pub(super) fn prepare_drop(&self, budget: &dyn Budget) -> Result<()> {
        budget.work(self.retirement_work_in(budget)?)
    }

    pub(super) fn retire(self, budget: &dyn Budget) -> Result<()> {
        self.prepare_drop(budget)
    }

    fn append(&mut self, budget: &dyn Budget, clause: Clause) -> Result<()> {
        budget.work(1)?;
        let required = self
            .clauses
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.clauses, &mut self.capacity, required)?;
        self.clauses.push(clause);
        Ok(())
    }

    fn minimal(self, budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        let kept = if self.clauses.len() > MAX_CLAUSES {
            Self::always(budget)?
        } else {
            let mut kept = Self::never(budget)?;
            for (index, clause) in self.clauses.iter().enumerate() {
                budget.work(1)?;
                let mut implied = false;
                for (other_index, other) in self.clauses.iter().enumerate() {
                    budget.work(1)?;
                    if index != other_index && other.subset(budget, clause)? {
                        implied = true;
                        break;
                    }
                }
                if !implied {
                    kept.append(budget, clause.copy(budget)?)?;
                }
            }
            kept
        };
        self.retire(budget)?;
        budget.poll()?;
        Ok(kept)
    }

    fn insert(&mut self, budget: &dyn Budget, clause: Clause) -> Result<()> {
        let (mut low, mut high) = (0, self.clauses.len());
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            match self.clauses[middle].compare(budget, &clause)? {
                Ordering::Less => low = middle + 1,
                Ordering::Equal => {
                    clause.retire(budget)?;
                    return Ok(());
                }
                Ordering::Greater => high = middle,
            }
        }
        budget.work(1)?;
        let required = self
            .clauses
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.clauses, &mut self.capacity, required)?;
        budget
            .work(u64::try_from(self.clauses.len() - low).map_err(|_| budget.overflow_error())?)?;
        self.clauses.insert(low, clause);
        Ok(())
    }
}

impl Retirement for Formula {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(2)?;
        let mut work = 2;
        for clause in &self.clauses {
            work = add(budget, work, clause.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}
