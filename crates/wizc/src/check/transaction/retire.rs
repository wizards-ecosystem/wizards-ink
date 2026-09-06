use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::ast::{ExprId, PatId};
use crate::check::traits::{Trait, TraitSet};
use crate::check::types::{ModuleId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Diagnostic, FixIt, Label, TextEdit};
use crate::span::Span;

pub(in crate::check) trait Retirement {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError>;
}

pub(in crate::check) fn add(
    budget: &dyn Budget,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| budget.overflow_error())
}

macro_rules! scalars {
    ($($ty:ty),* $(,)?) => {$(
        impl Retirement for $ty {
            fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
                budget.work(1)?;
                Ok(1)
            }
        }
    )*};
}

scalars!(
    bool, u8, u32, usize, i32, Span, ModuleId, ExprId, PatId, Trait, String
);

impl Retirement for Ty {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Ty::retirement_work_in(self, budget)
    }
}

impl<T: Retirement> Retirement for Vec<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for value in self {
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl<T: Retirement> Retirement for Option<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        match self {
            Some(value) => add(budget, 1, value.retirement_work_in(budget)?),
            None => Ok(1),
        }
    }
}

impl<A: Retirement, B: Retirement> Retirement for (A, B) {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.0.retirement_work_in(budget)?)?;
        add(budget, work, self.1.retirement_work_in(budget)?)
    }
}

impl<K: Retirement + Eq + Hash> Retirement for HashSet<K> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for value in self {
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl Retirement for TraitSet {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        TraitSet::retirement_work_in(self, budget)
    }
}

impl Retirement for Diagnostic {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.message.retirement_work_in(budget)?)?;
        let work = add(budget, work, self.labels.retirement_work_in(budget)?)?;
        add(budget, work, self.fixits.retirement_work_in(budget)?)
    }
}

impl Retirement for FixIt {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.message.retirement_work_in(budget)?)?;
        add(budget, work, self.edits.retirement_work_in(budget)?)
    }
}

impl Retirement for TextEdit {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        add(budget, 1, self.replacement.retirement_work_in(budget)?)
    }
}

impl<K: Retirement + Eq + Hash, V: Retirement> Retirement for HashMap<K, V> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for (key, value) in self {
            budget.work(1)?;
            work = add(budget, work, 1)?;
            work = add(budget, work, key.retirement_work_in(budget)?)?;
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl Retirement for Label {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        add(budget, 1, self.message.retirement_work_in(budget)?)
    }
}
