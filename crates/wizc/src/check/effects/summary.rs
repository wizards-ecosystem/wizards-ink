mod facets;
mod ordered;

pub(super) use facets::FacetSet;
pub(in crate::check) use ordered::OrderedSet;

use crate::check::definitions::rebind::Rebinding;
use crate::check::effects::{EffectId, EffectSet};
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use ordered::{origin_compare, scalar_compare};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum BehaviorFacet {
    State,
    Suspend,
    Nondeterministic,
    Terminate,
    Nonportable,
}

impl BehaviorFacet {
    pub fn name(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Suspend => "suspend",
            Self::Nondeterministic => "nondeterministic",
            Self::Terminate => "terminate",
            Self::Nonportable => "nonportable",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum CaptureProvenance {
    Ambient,
    Captured,
    Supplied,
    /// Held by a function value the function stores, returns or passes into a typed position, and not exercised by calling it.
    Retained,
}

impl CaptureProvenance {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ambient => "ambient",
            Self::Captured => "captured",
            Self::Supplied => "supplied",
            Self::Retained => "retained",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct CaptureOrigin {
    pub effect: EffectId,
    pub provenance: CaptureProvenance,
}

/// `ground` is the authority projection retained for source clauses.
#[derive(Debug)]
pub struct FnEffects {
    pub ground: EffectSet,
    pub origins: OrderedSet<CaptureOrigin>,
    pub params: OrderedSet<u32>,
    pub cleanup_params: OrderedSet<u32>,
    pub facets: FacetSet,
    pub unknown: bool,
}

impl FnEffects {
    pub(super) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_for(&Controlled(budget))
    }

    pub(in crate::check) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let budget = rebind.budget;
        let mut rebound = Self::new_in(budget)?;
        for effect in self.ground.iter() {
            budget.work(1)?;
            rebound.ground.insert_in(budget, rebind.effect(effect)?)?;
        }
        for origin in &self.origins {
            budget.work(1)?;
            rebound.origins.insert_in(
                budget,
                CaptureOrigin {
                    effect: rebind.effect(origin.effect)?,
                    provenance: origin.provenance,
                },
            )?;
        }
        for param in &self.params {
            budget.work(1)?;
            rebound.params.insert_in(budget, *param)?;
        }
        for param in &self.cleanup_params {
            budget.work(1)?;
            rebound.cleanup_params.insert_in(budget, *param)?;
        }
        for facet in &self.facets {
            budget.work(1)?;
            rebound.facets.insert_in(budget, *facet)?;
        }
        budget.work(1)?;
        rebound.unknown = self.unknown;
        budget.poll()?;
        Ok(rebound)
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_for(&Controlled(budget))
    }

    pub(super) fn absorb_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.absorb_for(&Controlled(budget), other, false)
    }

    pub(super) fn absorb_direct_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.absorb_for(&Controlled(budget), other, true)
    }

    pub(super) fn captured_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_with_origins(&Controlled(budget), true)
    }

    pub(super) fn is_empty_in(&self, budget: &dyn Budget) -> Result<bool, CompilerError> {
        self.empty_for(&Controlled(budget), false)
    }

    pub(in crate::check) fn is_authority_free_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        self.empty_for(&Controlled(budget), true)
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let work = self.retirement_work_for(&Controlled(budget))?;
        u64::try_from(work).map_err(|_| budget.overflow_error())
    }

    pub(super) fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        let ground = EffectSet::new_for(meter)?;
        let origins = OrderedSet::new_for(meter)?;
        let params = OrderedSet::new_for(meter)?;
        let cleanup_params = OrderedSet::new_for(meter)?;
        let facets = FacetSet::new_for(meter)?;
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self {
            ground,
            origins,
            params,
            cleanup_params,
            facets,
            unknown: false,
        })
    }

    pub(super) fn copy_for<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        self.copy_with_origins(meter, false)
    }

    // A stopped Check discards this unpublished monotone state.
    pub(super) fn absorb_for<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
        direct: bool,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let mut changed = self.ground.extend_for(meter, &other.ground)?;
        changed |= self
            .origins
            .extend_for(meter, &other.origins, origin_compare)?;
        if !direct {
            changed |= self
                .params
                .extend_for(meter, &other.params, scalar_compare)?;
            changed |=
                self.cleanup_params
                    .extend_for(meter, &other.cleanup_params, scalar_compare)?;
        }
        changed |= self.facets.extend_for(meter, &other.facets)?;
        meter.work(1)?;
        if !self.unknown && other.unknown {
            meter.work(2)?;
            self.unknown = true;
            changed = true;
        }
        meter.poll()?;
        Ok(changed)
    }

    pub(in crate::check) fn equal_for<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let equal = self.ground.equal_for(meter, &other.ground)?
            && self
                .origins
                .equal_for(meter, &other.origins, origin_compare)?
            && self
                .params
                .equal_for(meter, &other.params, scalar_compare)?
            && self
                .cleanup_params
                .equal_for(meter, &other.cleanup_params, scalar_compare)?
            && self.facets.equal_for(meter, &other.facets)?;
        if !equal {
            meter.poll()?;
            return Ok(false);
        }
        meter.work(1)?;
        let equal = self.unknown == other.unknown;
        meter.poll()?;
        Ok(equal)
    }

    pub(super) fn retirement_work_for<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        meter.work(1)?;
        let mut work = meter.add(1, self.ground.retirement_work_for(meter)?)?;
        work = meter.add(work, self.origins.retirement_work_for(meter)?)?;
        work = meter.add(work, self.params.retirement_work_for(meter)?)?;
        work = meter.add(work, self.cleanup_params.retirement_work_for(meter)?)?;
        work = meter.add(work, self.facets.retirement_work_for(meter)?)?;
        meter.poll()?;
        Ok(work)
    }

    fn copy_with_origins<M: Producer>(&self, meter: &M, captured: bool) -> Result<Self, M::Error> {
        let ground = self.ground.copy_for(meter)?;
        let origins = if captured {
            let mut origins = OrderedSet::new_for(meter)?;
            for index in 0..self.origins.len() {
                meter.work(1)?;
                origins.insert_for(
                    meter,
                    CaptureOrigin {
                        effect: self.origins.as_slice()[index].effect,
                        provenance: CaptureProvenance::Captured,
                    },
                    origin_compare,
                )?;
            }
            origins
        } else {
            self.origins.copy_for(meter)?
        };
        let params = self.params.copy_for(meter)?;
        let cleanup_params = self.cleanup_params.copy_for(meter)?;
        let facets = self.facets.copy_for(meter)?;
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self {
            ground,
            origins,
            params,
            cleanup_params,
            facets,
            unknown: self.unknown,
        })
    }

    fn empty_for<M: Materializer>(
        &self,
        meter: &M,
        authority_only: bool,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        for empty in [
            self.ground.is_empty(),
            self.params.is_empty(),
            self.cleanup_params.is_empty(),
        ] {
            meter.work(1)?;
            if !empty {
                meter.poll()?;
                return Ok(false);
            }
        }
        if !authority_only {
            meter.work(1)?;
            if !self.facets.is_empty() {
                meter.poll()?;
                return Ok(false);
            }
            meter.work(1)?;
            if self.unknown {
                meter.poll()?;
                return Ok(false);
            }
        }
        meter.poll()?;
        Ok(true)
    }
}

impl Default for FnEffects {
    fn default() -> Self {
        ordinary(Self::new_for(&Ordinary))
    }
}

impl Clone for FnEffects {
    fn clone(&self) -> Self {
        ordinary(self.copy_for(&Ordinary))
    }
}

impl PartialEq for FnEffects {
    fn eq(&self, other: &Self) -> bool {
        ordinary(self.equal_for(&Ordinary, other))
    }
}

impl Eq for FnEffects {}

#[cfg(test)]
mod tests;
