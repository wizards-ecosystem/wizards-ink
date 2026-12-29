mod evidence;
mod facets;
mod ordered;

pub use evidence::EvidenceSet;
pub(in crate::check) use ordered::OrderedSet;

use crate::check::definitions::rebind::Rebinding;
use crate::check::effects::{EffectId, EffectSet};
use crate::check::linear::Refusal;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use wizir::ids::{BuiltinId, Close, ExprId, FnId};
use wizir::span::Span;

use facets::FacetSet;
use ordered::{origin_compare, scalar_compare};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum BehaviorFacet {
    State,
    Suspend,
    Nondeterministic,
    Terminate,
    Nonportable,
    /// Constructs a heap value or calls something that may; the complement is `fip`.
    Allocate,
}

impl BehaviorFacet {
    pub fn name(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Suspend => "suspend",
            Self::Nondeterministic => "nondeterministic",
            Self::Terminate => "terminate",
            Self::Nonportable => "nonportable",
            Self::Allocate => "allocate",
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

/// What a source names: a declared function, a builtin, or the callee as written, by its byte span.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum SourceName {
    Fn(FnId),
    Builtin(BuiltinId),
    Written(u32, u32),
}

/// Why a function may run a resource's `close`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum CloseReason {
    /// It owns the value when a scope ends or it panics.
    Owned,
    /// It borrows the value `inout`; a panic never writes it back, so the frame closes it.
    Borrowed,
    /// It hands the value to a call that may close it.
    Handoff(SourceName),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum SourceKind {
    Call(SourceName),
    /// A function value passed to a parameter the callee calls.
    Argument(SourceName),
    Close(Close, CloseReason),
    /// A foreign declaration's contract, at the member it writes.
    Contract,
    /// Held by a function value the function returns, stores or passes on.
    Retained,
    /// The end of a scope that started a task, which waits for its tasks.
    Scope,
    /// A supervised body, which runs as a task the function waits for.
    Supervise,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Entering {
    Effect(EffectId),
    Suspend,
}

/// Where an effect or a suspension enters a function, at a byte offset of the function's own module.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct EffectSource {
    pub entering: Entering,
    pub kind: SourceKind,
    pub at: u32,
}

impl EffectSource {
    pub(in crate::check) fn rebound(self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let offset =
            |at: u32| -> Result<u32, CompilerError> { Ok(rebind.span(Span::new(at, at))?.start) };
        let name = |name: SourceName| -> Result<SourceName, CompilerError> {
            Ok(match name {
                SourceName::Fn(id) => SourceName::Fn(rebind.function_id(id)?),
                SourceName::Builtin(id) => SourceName::Builtin(id),
                SourceName::Written(start, end) => {
                    let span = rebind.span(Span::new(start, end))?;
                    SourceName::Written(span.start, span.end)
                }
            })
        };
        let kind = match self.kind {
            SourceKind::Call(callee) => SourceKind::Call(name(callee)?),
            SourceKind::Argument(callee) => SourceKind::Argument(name(callee)?),
            SourceKind::Close(close, reason) => SourceKind::Close(
                match close {
                    Close::Fn(id) => Close::Fn(rebind.function_id(id)?),
                    Close::Builtin(id) => Close::Builtin(id),
                },
                match reason {
                    CloseReason::Handoff(callee) => CloseReason::Handoff(name(callee)?),
                    reason => reason,
                },
            ),
            SourceKind::Contract => SourceKind::Contract,
            kind @ (SourceKind::Retained | SourceKind::Scope | SourceKind::Supervise) => kind,
        };
        Ok(Self {
            entering: match self.entering {
                Entering::Effect(effect) => Entering::Effect(rebind.effect(effect)?),
                Entering::Suspend => Entering::Suspend,
            },
            kind,
            at: offset(self.at)?,
        })
    }
}

#[derive(Debug)]
pub struct FnEffects {
    /// The authority projection retained for source clauses.
    pub ground: EffectSet,
    /// The subset of `ground` reached through an ambient primitive, however its closure was held or passed.
    pub ambient: EffectSet,
    pub origins: OrderedSet<CaptureOrigin>,
    /// Where each effect enters a body or a function value; a function's own are kept apart from its summary.
    pub sources: OrderedSet<EffectSource>,
    /// For a function value, the effects of a value it may be that no source places, so its call or argument does.
    pub unplaced: EffectSet,
    pub params: OrderedSet<u32>,
    pub cleanup_params: OrderedSet<u32>,
    /// Bit `n` is set when parameter `n`'s default builds a heap value at every call that omits it; every parameter past 63 shares bit 63.
    pub default_builds: u64,
    pub facets: FacetSet,
    /// The foreign reaches of the callable, joined by union through every call; empty is `checked`.
    pub evidence: EvidenceSet,
    pub unknown: bool,
    /// For a function value, the first captured name a crossing clause refuses, so no function type with no `uses` can take it.
    pub(in crate::check) holds: Option<(ExprId, Refusal)>,
}

impl FnEffects {
    pub(super) fn suspends(&self) -> bool {
        self.facets.contains(BehaviorFacet::Suspend)
    }

    /// Allocates nothing, directly or through any call, with no unresolved code.
    pub fn is_fip(&self) -> bool {
        !self.unknown && !self.facets.contains(BehaviorFacet::Allocate)
    }

    pub(super) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_with(&Controlled(budget))
    }

    pub(in crate::check) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let budget = rebind.budget;
        let mut rebound = Self::new_in(budget)?;
        for effect in self.ground.iter() {
            budget.work(1)?;
            rebound.ground.insert_in(budget, rebind.effect(effect)?)?;
        }
        for effect in self.ambient.iter() {
            budget.work(1)?;
            rebound.ambient.insert_in(budget, rebind.effect(effect)?)?;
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
        for source in &self.sources {
            budget.work(1)?;
            rebound.sources.insert_in(budget, source.rebound(rebind)?)?;
        }
        for effect in self.unplaced.iter() {
            budget.work(1)?;
            rebound.unplaced.insert_in(budget, rebind.effect(effect)?)?;
        }
        for param in &self.params {
            budget.work(1)?;
            rebound.params.insert_in(budget, *param)?;
        }
        for param in &self.cleanup_params {
            budget.work(1)?;
            rebound.cleanup_params.insert_in(budget, *param)?;
        }
        rebound.default_builds = self.default_builds;
        for facet in &self.facets {
            budget.work(1)?;
            rebound.facets.insert_in(budget, *facet)?;
        }
        for entry in &self.evidence {
            budget.work(1)?;
            rebound.evidence.insert_in(budget, *entry)?;
        }
        budget.work(1)?;
        rebound.unknown = self.unknown;
        rebound.holds = match self.holds {
            Some((name, refusal)) => Some((rebind.expr(name)?, refusal)),
            None => None,
        };
        budget.poll()?;
        Ok(rebound)
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_with(&Controlled(budget))
    }

    pub(super) fn absorb_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.absorb_with(&Controlled(budget), other, false)
    }

    pub(super) fn absorb_direct_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.absorb_with(&Controlled(budget), other, true)
    }

    pub(super) fn absorb_evidence_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.evidence
            .extend_with(&Controlled(budget), &other.evidence)
    }

    pub(super) fn captured_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_with_origins(&Controlled(budget), true)
    }

    pub(super) fn is_empty_in(&self, budget: &dyn Budget) -> Result<bool, CompilerError> {
        self.empty_with(&Controlled(budget), false)
    }

    pub(in crate::check) fn is_authority_free_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        self.empty_with(&Controlled(budget), true)
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let work = self.retirement_work_with(&Controlled(budget))?;
        u64::try_from(work).map_err(|_| budget.overflow_error())
    }

    pub(super) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        let ground = EffectSet::new_with(meter)?;
        let ambient = EffectSet::new_with(meter)?;
        let origins = OrderedSet::new_with(meter)?;
        let sources = OrderedSet::new_with(meter)?;
        let unplaced = EffectSet::new_with(meter)?;
        let params = OrderedSet::new_with(meter)?;
        let cleanup_params = OrderedSet::new_with(meter)?;
        let facets = FacetSet::new_with(meter)?;
        let evidence = EvidenceSet::default();
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self {
            ground,
            ambient,
            origins,
            sources,
            unplaced,
            params,
            cleanup_params,
            default_builds: 0,
            facets,
            evidence,
            unknown: false,
            holds: None,
        })
    }

    pub(super) fn copy_with<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        self.copy_with_origins(meter, false)
    }

    // A stopped Check discards this unpublished monotone state.
    pub(super) fn absorb_with<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
        direct: bool,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let mut changed = self.ground.extend_with(meter, &other.ground)?;
        changed |= self.ambient.extend_with(meter, &other.ambient)?;
        changed |= self
            .origins
            .extend_with(meter, &other.origins, origin_compare)?;
        if !direct {
            changed |= self
                .sources
                .extend_with(meter, &other.sources, scalar_compare)?;
            changed |= self
                .params
                .extend_with(meter, &other.params, scalar_compare)?;
            changed |=
                self.cleanup_params
                    .extend_with(meter, &other.cleanup_params, scalar_compare)?;
            let merged = self.default_builds | other.default_builds;
            changed |= merged != self.default_builds;
            self.default_builds = merged;
        }
        changed |= self.facets.extend_with(meter, &other.facets)?;
        changed |= self.evidence.extend_with(meter, &other.evidence)?;
        meter.work(1)?;
        if !self.unknown && other.unknown {
            meter.work(2)?;
            self.unknown = true;
            changed = true;
        }
        meter.poll()?;
        Ok(changed)
    }

    /// Folds `other` into a value's summary, which also keeps what the value holds and leaves unplaced; a call never passes those on.
    pub(super) fn absorb_value_with<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        let mut changed = self.absorb_with(meter, other, false)?;
        changed |= self.unplaced.extend_with(meter, &other.unplaced)?;
        meter.work(1)?;
        if self.holds.is_none() && other.holds.is_some() {
            self.holds = other.holds;
            changed = true;
        }
        Ok(changed)
    }

    pub(in crate::check) fn equal_with<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let equal = self.ground.equal_with(meter, &other.ground)?
            && self.ambient.equal_with(meter, &other.ambient)?
            && self
                .origins
                .equal_with(meter, &other.origins, origin_compare)?
            && self
                .sources
                .equal_with(meter, &other.sources, scalar_compare)?
            && self.unplaced.equal_with(meter, &other.unplaced)?
            && self
                .params
                .equal_with(meter, &other.params, scalar_compare)?
            && self
                .cleanup_params
                .equal_with(meter, &other.cleanup_params, scalar_compare)?
            && self.facets.equal_with(meter, &other.facets)?
            && self.evidence.equal_with(meter, &other.evidence)?;
        if !equal {
            meter.poll()?;
            return Ok(false);
        }
        meter.work(1)?;
        let equal = self.unknown == other.unknown
            && self.default_builds == other.default_builds
            && self.holds == other.holds;
        meter.poll()?;
        Ok(equal)
    }

    pub(super) fn retirement_work_with<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        meter.work(1)?;
        let mut work = meter.add(1, self.ground.retirement_work_with(meter)?)?;
        work = meter.add(work, self.ambient.retirement_work_with(meter)?)?;
        work = meter.add(work, self.origins.retirement_work_with(meter)?)?;
        work = meter.add(work, self.sources.retirement_work_with(meter)?)?;
        work = meter.add(work, self.unplaced.retirement_work_with(meter)?)?;
        work = meter.add(work, self.params.retirement_work_with(meter)?)?;
        work = meter.add(work, self.cleanup_params.retirement_work_with(meter)?)?;
        work = meter.add(work, self.facets.retirement_work_with(meter)?)?;
        work = meter.add(work, self.evidence.retirement_work_with(meter)?)?;
        meter.poll()?;
        Ok(work)
    }

    fn copy_with_origins<M: Producer>(&self, meter: &M, captured: bool) -> Result<Self, M::Error> {
        let ground = self.ground.copy_with(meter)?;
        let ambient = self.ambient.copy_with(meter)?;
        let origins = if captured {
            let mut origins = OrderedSet::new_with(meter)?;
            for index in 0..self.origins.len() {
                meter.work(1)?;
                origins.insert_with(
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
            self.origins.copy_with(meter)?
        };
        let sources = self.sources.copy_with(meter)?;
        let unplaced = self.unplaced.copy_with(meter)?;
        let params = self.params.copy_with(meter)?;
        let cleanup_params = self.cleanup_params.copy_with(meter)?;
        let facets = self.facets.copy_with(meter)?;
        let evidence = self.evidence.copy_with(meter)?;
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self {
            ground,
            ambient,
            origins,
            sources,
            unplaced,
            params,
            cleanup_params,
            default_builds: self.default_builds,
            facets,
            evidence,
            unknown: self.unknown,
            holds: self.holds,
        })
    }

    fn empty_with<M: Materializer>(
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
            meter.work(2)?;
            if !self.origins.is_empty()
                || !self.evidence.is_empty()
                || self
                    .facets
                    .iter()
                    .any(|facet| *facet != BehaviorFacet::Allocate)
            {
                meter.poll()?;
                return Ok(false);
            }
            meter.work(1)?;
            if self.unknown || self.holds.is_some() {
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
        ordinary(Self::new_with(&Ordinary))
    }
}

impl Clone for FnEffects {
    fn clone(&self) -> Self {
        ordinary(self.copy_with(&Ordinary))
    }
}

impl PartialEq for FnEffects {
    fn eq(&self, other: &Self) -> bool {
        ordinary(self.equal_with(&Ordinary, other))
    }
}

impl Eq for FnEffects {}
