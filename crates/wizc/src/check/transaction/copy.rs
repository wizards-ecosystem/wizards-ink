use std::collections::HashSet;
use std::hash::Hash;

use crate::check::traits::{Trait, TraitSet};
use crate::check::transaction::retire::Retirement;
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{self, RetirementPermit};
use crate::diagnostics::Diagnostic;
use wizir::ids::ModuleId;
use wizir::ids::{ExprId, PatId};
use wizir::span::Span;

macro_rules! scalars {
    ($($ty:ty),* $(,)?) => {$(
        impl BeforeImage for $ty {
            fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
                charge_before_image(budget)?;
                Ok(*self)
            }
        }
    )*};
}

macro_rules! keys {
    ($($ty:ty => $bytes:expr),* $(,)?) => {$(
        impl Key for $ty {
            fn bytes(&self) -> u64 { $bytes }
        }
    )*};
}

pub(in crate::check) trait BeforeImage: Clone {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError>;
}

impl BeforeImage for String {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        materialize::copy_text(budget, self)
    }
}

impl BeforeImage for Ty {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::copy_in(self, budget)
    }
}

impl BeforeImage for Diagnostic {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        crate::compiler_control::diagnostics::copy(budget, self)
    }
}

impl<T: BeforeImage> BeforeImage for Vec<T> {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        let mut result = Self::new();
        materialize::reserve_vec(budget, &mut result, &mut 0, self.len())?;
        for value in self {
            budget.work(1)?;
            result.push(value.copy_in(budget)?);
        }
        Ok(result)
    }
}

impl<T: BeforeImage> BeforeImage for Option<T> {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        self.as_ref().map(|value| value.copy_in(budget)).transpose()
    }
}

impl<A: BeforeImage, B: BeforeImage> BeforeImage for (A, B) {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok((self.0.copy_in(budget)?, self.1.copy_in(budget)?))
    }
}

impl BeforeImage for TraitSet {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::copy_in(self, budget)
    }
}

impl<K: Key> BeforeImage for HashSet<K> {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        let mut result = Self::new();
        materialize::reserve_set(budget, &mut result, &mut 0, self.len())?;
        for value in self {
            budget.lookup(value.bytes())?;
            budget.nodes(1)?;
            result.insert(value.copy_in(budget)?);
        }
        Ok(result)
    }
}

impl BeforeImage for crate::check::InoutSource {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(Self {
            param: self.param,
            mode: self.mode,
            ty: self.ty.copy_in(budget)?,
        })
    }
}

impl BeforeImage for crate::check::CallRes {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        let work = self.retirement_work_in(budget)?;
        let copied = RetirementPermit::new(budget, work)?.try_create(
            || -> Result<Self, CompilerError> {
                charge_before_image(budget)?;
                Ok(Self {
                    target: self.target,
                    args: self.args.copy_in(budget)?,
                    inout_sources: self.inout_sources.copy_in(budget)?,
                })
            },
        )?;
        budget.poll()?;
        Ok(copied.into_inner())
    }
}

pub(in crate::check) trait Key: Eq + Hash + BeforeImage {
    fn bytes(&self) -> u64;
}

impl Key for String {
    fn bytes(&self) -> u64 {
        self.len() as u64
    }
}

scalars!(
    crate::check::ArgSource,
    bool,
    u32,
    usize,
    i32,
    Span,
    ModuleId,
    ExprId,
    PatId,
    crate::check::infer::Declared,
    Trait
);

keys!(u32 => 4, usize => 8, i32 => 4, ExprId => 4, PatId => 4, Span => 8, crate::check::infer::Declared => 17);

pub(in crate::check) fn charge_before_image(budget: &dyn Budget) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.nodes(1)
}
