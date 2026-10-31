use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::check::determinism::{BodyDiagnostics, ReachResult};
use crate::check::effects::{BodyEffects, EffectAnalysis, FnEffects};
use crate::check::linear::{self, Definition};
use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::{FnId, materialize::Controlled};
use crate::check::world::World;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

use super::components::{self, BindingContext, BodySite, Projection};
use super::{
    InferenceArchive, InferenceCounters, RetainedSemanticOwners, body, count_owner, identity,
    outline, rebind,
};

pub(super) type StoredLinear = StoredAnalysis<linear::AnalysisResult>;
pub(super) type StoredReach = StoredAnalysis<ReachResult>;

pub(in crate::check) struct ShapeFormula {
    pub(in crate::check) always: bool,
    pub(in crate::check) params: Vec<u32>,
}

impl ShapeFormula {
    pub(in crate::check) fn share(
        budget: &dyn Budget,
        value: &Arc<Self>,
    ) -> Result<Arc<Self>, CompilerError> {
        share_handle(budget, value)
    }
}

impl Retirement for ShapeFormula {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.always as &dyn Retirement, &self.params])
    }
}

pub(in crate::check) struct StoredShape {
    pub(super) version: Arc<outline::Version>,
    pub(in crate::check) formula: Arc<ShapeFormula>,
    dependencies: Vec<(Arc<identity::Identity>, Arc<ShapeFormula>)>,
}

impl Retirement for StoredShape {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.version as &dyn Retirement,
                &self.formula,
                &self.dependencies,
            ],
        )
    }
}

pub(super) struct StoredAnalysis<R> {
    result: Arc<R>,
    projection: Projection,
    module: usize,
    retirement_work: u64,
}

impl<R> StoredAnalysis<R>
where
    Arc<R>: Retirement,
{
    #[cfg(test)]
    pub(super) fn fields(&self) -> [&dyn Retirement; 2] {
        [&self.result as &dyn Retirement, &self.projection]
    }

    pub(super) fn prepare(
        budget: &dyn Budget,
        site: BodySite<'_>,
        result: R,
        rebound: impl FnOnce(&R, &rebind::Rebinding<'_>) -> Result<R, CompilerError>,
    ) -> Result<(R, Arc<Self>), CompilerError> {
        let (assembly, projection) =
            site.observed(budget, |rebinding| rebound(&result, rebinding))?;
        let result = result_handle(budget, result)?;
        let retirement_work =
            retire::prepare_frozen_work(budget, [&result as &dyn Retirement, &projection])?;
        let stored = sealed(budget, || Self {
            result,
            projection,
            module: site.module,
            retirement_work,
        })?;
        Ok((assembly, stored))
    }

    fn reused_or_checked(
        budget: &dyn Budget,
        site: BodySite<'_>,
        previous: Option<&Arc<Self>>,
        rebound: impl Fn(&R, &rebind::Rebinding<'_>) -> Result<R, CompilerError>,
        counters: AnalysisCounters<'_>,
        check: impl FnOnce() -> Result<R, CompilerError>,
    ) -> Result<(R, Arc<Self>), CompilerError> {
        if let Some(stored) = previous
            && let Some(assembly) =
                site.context
                    .rebound(budget, &stored.projection, stored.module, |rebinding| {
                        rebound(&stored.result, rebinding)
                    })?
        {
            let shared = share_handle(budget, stored)?;
            counters.reuses.fetch_add(1, Ordering::Relaxed);
            return Ok((assembly, shared));
        }
        counters.executions.fetch_add(1, Ordering::Relaxed);
        let result = check()?;
        Self::prepare(budget, site, result, rebound)
    }
}

impl<R> StoredAnalysis<R> {
    #[cfg(test)]
    pub(super) fn captured_work(&self) -> u64 {
        self.retirement_work
    }

    #[cfg(test)]
    pub(super) fn result(&self) -> &Arc<R> {
        &self.result
    }
}

impl<R> Retirement for StoredAnalysis<R> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::frozen_work(budget, &self.retirement_work)
    }
}

struct AnalysisCounters<'counters> {
    reuses: &'counters AtomicU64,
    executions: &'counters AtomicU64,
}

pub(super) struct StoredEffects {
    result: Arc<BodyEffects>,
    dependencies: Vec<(FnId, FnEffects)>,
    projection: Projection,
    module: usize,
    retirement_work: u64,
}

impl StoredEffects {
    #[cfg(test)]
    pub(super) fn fields(&self) -> [&dyn Retirement; 3] {
        [
            &self.result as &dyn Retirement,
            &self.dependencies,
            &self.projection,
        ]
    }

    #[cfg(test)]
    pub(super) fn captured_work(&self) -> u64 {
        self.retirement_work
    }

    #[cfg(test)]
    pub(super) fn result(&self) -> &Arc<BodyEffects> {
        &self.result
    }

    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        count_owner(budget, &mut counts.effect_results)?;
        count_owner(budget, &mut counts.effect_retirement_bills)?;
        self.projection.retained_owners(budget, counts)
    }

    pub(super) fn prepare(
        budget: &dyn Budget,
        site: BodySite<'_>,
        result: BodyEffects,
        dependencies: Vec<(FnId, FnEffects)>,
    ) -> Result<(BodyEffects, Arc<Self>), CompilerError> {
        let (assembly, projection) = site.observed(budget, |rebinding| {
            let assembly = result.rebound(rebinding)?;
            for (callee, summary) in &dependencies {
                budget.work(1)?;
                rebinding.function_id(*callee)?;
                let copied = summary.rebound(rebinding)?;
                retire::finish(budget, copied, Ok(()))?;
            }
            Ok(assembly)
        })?;
        let result = result_handle(budget, result)?;
        let retirement_work = retire::prepare_frozen_work(
            budget,
            [&result as &dyn Retirement, &dependencies, &projection],
        )?;
        let stored = sealed(budget, || Self {
            result,
            dependencies,
            projection,
            module: site.module,
            retirement_work,
        })?;
        Ok((assembly, stored))
    }

    fn reuse_copy(
        stored: &Arc<Self>,
        budget: &dyn Budget,
        context: BindingContext<'_>,
    ) -> Result<Option<EffectReuse>, CompilerError> {
        context.rebound(budget, &stored.projection, stored.module, |rebinding| {
            let result = stored.result.rebound(rebinding)?;
            let mut dependencies = retire::admit(budget, 1, Vec::new)?;
            reserve_vec(budget, &mut dependencies, &mut 0, stored.dependencies.len())?;
            for (callee, summary) in &stored.dependencies {
                budget.work(1)?;
                budget.nodes(2)?;
                let callee = rebinding.function_id(*callee)?;
                let summary = summary.rebound(rebinding)?;
                let pair = RetirementPermit::new(budget, 2)?
                    .create(|| (callee, summary))
                    .into_inner();
                dependencies.push(pair);
            }
            let stored = share_handle(budget, stored)?;
            budget.nodes(1)?;
            let record = RetirementPermit::new(budget, 1)?;
            budget.poll()?;
            Ok(record
                .create(|| EffectReuse {
                    result,
                    dependencies,
                    stored,
                })
                .into_inner())
        })
    }
}

impl Retirement for StoredEffects {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::frozen_work(budget, &self.retirement_work)
    }
}

pub(in crate::check) struct EffectReuse {
    pub(in crate::check) result: BodyEffects,
    pub(in crate::check) dependencies: Vec<(FnId, FnEffects)>,
    stored: Arc<StoredEffects>,
}

impl Retirement for EffectReuse {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.result as &dyn Retirement,
                &self.dependencies,
                &self.stored,
            ],
        )
    }
}

pub(in crate::check) struct EffectPass<'world> {
    pub(in crate::check) counters: &'world InferenceCounters,
    pub(in crate::check) world: &'world World,
    pub(in crate::check) catalog: &'world outline::Catalog,
    pub(in crate::check) coordinates: &'world components::Coordinates,
    pub(in crate::check) bindings: &'world rebind::Bindings,
    pub(in crate::check) current: &'world mut InferenceArchive,
    pub(in crate::check) previous: Option<&'world InferenceArchive>,
}

impl EffectPass<'_> {
    pub(in crate::check) fn load(
        &self,
        budget: &dyn Budget,
        definition: Definition,
    ) -> Result<Option<EffectReuse>, CompilerError> {
        let key = definition_key(self.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let current = &self.current.bodies[position];
        let Some(previous) = self.previous else {
            return Ok(None);
        };
        let Some(previous) = previous.unchanged_analysis(budget, key, current)? else {
            return Ok(None);
        };
        let Some(stored) = &previous.effects else {
            return Ok(None);
        };
        StoredEffects::reuse_copy(stored, budget, self.context())
    }

    pub(in crate::check) fn reuse(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        reuse: EffectReuse,
    ) -> Result<BodyEffects, CompilerError> {
        let position = self
            .current
            .required_position(budget, definition_key(self.catalog, definition))?;
        budget.work(1)?;
        budget.poll()?;
        let EffectReuse {
            result,
            dependencies,
            stored,
        } = reuse;
        retire::finish(budget, dependencies, Ok(()))?;
        self.current.bodies[position].effects = Some(stored);
        self.counters.effect_reuses.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    pub(in crate::check) fn store(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        result: BodyEffects,
        dependencies: Vec<(FnId, FnEffects)>,
    ) -> Result<BodyEffects, CompilerError> {
        let key = definition_key(self.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let site = BodySite {
            context: self.context(),
            module: definition_module(self.world, definition),
            key,
            span: self.current.bodies[position].span,
        };
        let (assembly, stored) = StoredEffects::prepare(budget, site, result, dependencies)?;
        self.current.bodies[position].effects = Some(stored);
        Ok(assembly)
    }

    fn context(&self) -> BindingContext<'_> {
        BindingContext {
            world: self.world,
            catalog: self.catalog,
            coordinates: self.coordinates,
            bindings: self.bindings,
        }
    }
}

pub(super) struct StoredDiagnostics {
    result: Arc<BodyDiagnostics>,
    bodies: Vec<(FnId, Arc<body::StoredBody>)>,
    effects: Vec<(FnId, FnEffects)>,
    projection: Projection,
    module: usize,
    retirement_work: u64,
}

impl StoredDiagnostics {
    #[cfg(test)]
    pub(super) fn fields(&self) -> [&dyn Retirement; 4] {
        [
            &self.result as &dyn Retirement,
            &self.bodies,
            &self.effects,
            &self.projection,
        ]
    }

    #[cfg(test)]
    pub(super) fn captured_work(&self) -> u64 {
        self.retirement_work
    }

    #[cfg(test)]
    pub(super) fn result(&self) -> &Arc<BodyDiagnostics> {
        &self.result
    }

    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        count_owner(budget, &mut counts.determinism_results)?;
        count_owner(budget, &mut counts.determinism_retirement_bills)?;
        self.projection.retained_owners(budget, counts)?;
        for (_, body) in &self.bodies {
            body.retained_owners(budget, counts)?;
        }
        Ok(())
    }

    pub(super) fn prepare(
        budget: &dyn Budget,
        site: BodySite<'_>,
        result: BodyDiagnostics,
        bodies: Vec<(FnId, Arc<body::StoredBody>)>,
        effects: Vec<(FnId, FnEffects)>,
    ) -> Result<(BodyDiagnostics, Arc<Self>), CompilerError> {
        let (assembly, projection) = site.observed(budget, |rebinding| {
            let assembly = result.rebound(rebinding)?;
            for (_, summary) in &effects {
                let copied = summary.rebound(rebinding)?;
                retire::finish(budget, copied, Ok(()))?;
            }
            Ok(assembly)
        })?;
        let result = result_handle(budget, result)?;
        let retirement_work = retire::prepare_frozen_work(
            budget,
            [&result as &dyn Retirement, &bodies, &effects, &projection],
        )?;
        let stored = sealed(budget, || Self {
            result,
            bodies,
            effects,
            projection,
            module: site.module,
            retirement_work,
        })?;
        Ok((assembly, stored))
    }

    fn reuse_copy(
        &self,
        rebinding: &rebind::Rebinding<'_>,
        current: &InferenceArchive,
        catalog: &outline::Catalog,
        effects: &EffectAnalysis,
        reaches: impl Fn(FnId) -> bool,
    ) -> Result<Option<BodyDiagnostics>, CompilerError> {
        let budget = rebinding.budget;
        for (id, owner) in &self.bodies {
            budget.work(1)?;
            let id = rebinding.function_id(*id)?;
            let key = &catalog.keys.functions[id.0 as usize];
            let Some(index) = current.find_position(budget, key)? else {
                return Ok(None);
            };
            if !Arc::ptr_eq(owner, &current.bodies[index].result) {
                return Ok(None);
            }
        }
        for (id, summary) in &self.effects {
            budget.work(1)?;
            let id = rebinding.function_id(*id)?;
            let summary = summary.rebound(rebinding)?;
            let same = summary.equal_for(&Controlled(budget), &effects.fns[id.0 as usize]);
            let same = retire::finish(budget, summary, same)?;
            if !same {
                return Ok(None);
            }
        }
        for (ids, expected) in [
            (&self.result.reads.reach_true, true),
            (&self.result.reads.reach_false, false),
        ] {
            for id in ids {
                budget.work(1)?;
                if reaches(rebinding.function_id(*id)?) != expected {
                    return Ok(None);
                }
            }
        }
        Ok(Some(self.result.rebound(rebinding)?))
    }
}

impl Retirement for StoredDiagnostics {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::frozen_work(budget, &self.retirement_work)
    }
}

pub(in crate::check) struct ReachPass<'world> {
    pub(in crate::check) world: &'world World,
    pub(in crate::check) catalog: &'world outline::Catalog,
    pub(in crate::check) coordinates: &'world components::Coordinates,
    pub(in crate::check) bindings: &'world rebind::Bindings,
    pub(in crate::check) current: &'world mut InferenceArchive,
    pub(in crate::check) previous: Option<&'world InferenceArchive>,
    pub(in crate::check) counters: &'world InferenceCounters,
}

impl ReachPass<'_> {
    pub(in crate::check) fn shape_previous(
        &self,
        budget: &dyn Budget,
        shape: usize,
    ) -> Result<Option<Arc<StoredShape>>, CompilerError> {
        let Some(previous) = self.previous else {
            return Ok(None);
        };
        let key = self.shape_key(shape);
        let mut low = 0;
        let mut high = previous.shapes.len();
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            if previous.shapes[middle].version.key.fingerprint < key.fingerprint {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let mut matched = None;
        while let Some(stored) = previous.shapes.get(low) {
            budget.work(1)?;
            if stored.version.key.fingerprint != key.fingerprint {
                break;
            }
            if stored.version.key.same(budget, key)? {
                if matched.is_some() {
                    return Ok(None);
                }
                matched = Some(stored);
            }
            low += 1;
        }
        matched
            .map(|stored| share_handle(budget, stored))
            .transpose()
    }

    pub(in crate::check) fn shape_valid(
        &self,
        budget: &dyn Budget,
        shape: usize,
        stored: &StoredShape,
        equal: impl Fn(usize, &ShapeFormula) -> Result<bool, CompilerError>,
    ) -> Result<bool, CompilerError> {
        let Some(current) = self.catalog.find(budget, self.shape_key(shape))? else {
            return Ok(false);
        };
        if !stored.version.outline.same(budget, &current.outline)? {
            return Ok(false);
        }
        for (key, formula) in &stored.dependencies {
            budget.work(1)?;
            let Some(current) = self.catalog.find(budget, key)? else {
                return Ok(false);
            };
            let target = match key.kind {
                identity::Kind::Struct => current.index as usize,
                identity::Kind::Enum => self
                    .world
                    .structs
                    .len()
                    .checked_add(current.index as usize)
                    .ok_or_else(|| budget.overflow_error())?,
                _ => return Err(budget.stop_error(CompilerError::Invalidated)),
            };
            if !equal(target, formula)? {
                return Ok(false);
            }
        }
        budget.poll()?;
        Ok(true)
    }

    pub(in crate::check) fn shape_formula(
        &self,
        budget: &dyn Budget,
        always: bool,
        params: Vec<u32>,
    ) -> Result<Arc<ShapeFormula>, CompilerError> {
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 2)?;
        let handle = RetirementPermit::new(budget, 2)?;
        Ok(handle
            .create(|| {
                Arc::new(
                    record
                        .create(|| ShapeFormula { always, params })
                        .into_inner(),
                )
            })
            .into_inner())
    }

    pub(in crate::check) fn shape_store(
        &mut self,
        budget: &dyn Budget,
        shape: usize,
        formula: Arc<ShapeFormula>,
        dependencies: &[(usize, Arc<ShapeFormula>)],
    ) -> Result<Arc<StoredShape>, CompilerError> {
        let version = self
            .catalog
            .find(budget, self.shape_key(shape))?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let version = outline::Version::share(budget, version)?;
        let mut copied = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut copied, &mut 0, dependencies.len())?;
        for (id, formula) in dependencies {
            budget.nodes(1)?;
            let pair = RetirementPermit::new(budget, 1)?;
            let key = identity::Identity::share(budget, self.shape_key(*id))?;
            let formula = ShapeFormula::share(budget, formula)?;
            copied.push(pair.create(|| (key, formula)).into_inner());
        }
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        Ok(handle
            .create(|| {
                Arc::new(
                    record
                        .create(|| StoredShape {
                            version,
                            formula,
                            dependencies: copied,
                        })
                        .into_inner(),
                )
            })
            .into_inner())
    }

    pub(in crate::check) fn shapes_publish(
        &mut self,
        budget: &dyn Budget,
        mut shapes: Vec<Arc<StoredShape>>,
    ) -> Result<(), CompilerError> {
        if !self.current.shapes.is_empty() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.sort(shapes.len() as u64, 8)?;
        budget.poll()?;
        shapes.sort_unstable_by_key(|stored| stored.version.key.fingerprint);
        let old = std::mem::replace(&mut self.current.shapes, shapes);
        retire::finish(budget, old, Ok(()))
    }

    pub(in crate::check) fn shape_execute(&self) {
        self.counters
            .shape_executions
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::check) fn shape_reuse(&self) {
        self.counters.shape_reuses.fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::check) fn shape_iteration(&self) {
        self.counters
            .shape_iterations
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::check) fn shape_component(&self) {
        self.counters
            .shape_component_solves
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::check) fn diagnostics_execute(&self) {
        self.counters
            .determinism_executions
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::check) fn diagnostics_load(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        effects: &EffectAnalysis,
        reaches: impl Fn(FnId) -> bool,
    ) -> Result<Option<BodyDiagnostics>, CompilerError> {
        let key = definition_key(self.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let Some(previous) = self.previous else {
            return Ok(None);
        };
        let current = &self.current.bodies[position];
        let Some(previous) = previous.unchanged_analysis(budget, key, current)? else {
            return Ok(None);
        };
        let Some(stored) = &previous.determinism else {
            return Ok(None);
        };
        let copied =
            self.context()
                .rebound(budget, &stored.projection, stored.module, |rebinding| {
                    stored.reuse_copy(rebinding, self.current, self.catalog, effects, reaches)
                })?;
        let Some(result) = copied else {
            return Ok(None);
        };
        if result.is_some() {
            self.current.bodies[position].determinism = Some(share_handle(budget, stored)?);
            self.counters
                .determinism_reuses
                .fetch_add(1, Ordering::Relaxed);
        }
        Ok(result)
    }

    pub(in crate::check) fn diagnostics_store(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        summaries: &EffectAnalysis,
        result: BodyDiagnostics,
    ) -> Result<BodyDiagnostics, CompilerError> {
        let key = definition_key(self.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let mut bodies = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut bodies, &mut 0, result.reads.bodies.len())?;
        for id in &result.reads.bodies {
            budget.work(1)?;
            budget.nodes(1)?;
            let owner = RetirementPermit::new(budget, 2)?;
            let key = &self.catalog.keys.functions[id.0 as usize];
            let index = self.current.required_position(budget, key)?;
            let body = body::StoredBody::share(budget, &self.current.bodies[index].result)?;
            bodies.push(owner.create(|| (*id, body)).into_inner());
        }
        let mut effects = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut effects, &mut 0, result.reads.effects.len())?;
        for id in &result.reads.effects {
            budget.work(1)?;
            budget.nodes(2)?;
            let owner = RetirementPermit::new(budget, 2)?;
            let summary = summaries.fns[id.0 as usize].copy_in(budget)?;
            effects.push(owner.create(|| (*id, summary)).into_inner());
        }
        let site = BodySite {
            context: self.context(),
            module: definition_module(self.world, definition),
            key,
            span: self.current.bodies[position].span,
        };
        let (assembly, stored) = StoredDiagnostics::prepare(budget, site, result, bodies, effects)?;
        self.current.bodies[position].determinism = Some(stored);
        Ok(assembly)
    }

    pub(in crate::check) fn body(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        check: impl FnOnce() -> Result<ReachResult, CompilerError>,
    ) -> Result<ReachResult, CompilerError> {
        let key = definition_key(self.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let entry = &self.current.bodies[position];
        let previous = match self.previous {
            Some(previous) => previous.unchanged_body(budget, key, entry)?,
            None => None,
        };
        let site = BodySite {
            context: self.context(),
            module: definition_module(self.world, definition),
            key,
            span: entry.span,
        };
        let (assembly, stored) = StoredReach::reused_or_checked(
            budget,
            site,
            previous.and_then(|previous| previous.reach.as_ref()),
            ReachResult::rebound,
            AnalysisCounters {
                reuses: &self.counters.reach_reuses,
                executions: &self.counters.reach_executions,
            },
            check,
        )?;
        self.current.bodies[position].reach = Some(stored);
        Ok(assembly)
    }

    fn shape_key(&self, shape: usize) -> &Arc<identity::Identity> {
        if shape < self.world.structs.len() {
            &self.catalog.keys.structs[shape]
        } else {
            &self.catalog.keys.enums[shape - self.world.structs.len()]
        }
    }

    fn context(&self) -> BindingContext<'_> {
        BindingContext {
            world: self.world,
            catalog: self.catalog,
            coordinates: self.coordinates,
            bindings: self.bindings,
        }
    }
}

pub(in crate::check) struct LinearityPass<'world> {
    pub(in crate::check) world: &'world World,
    pub(in crate::check) catalog: &'world outline::Catalog,
    pub(in crate::check) coordinates: &'world components::Coordinates,
    pub(in crate::check) bindings: &'world rebind::Bindings,
    pub(in crate::check) current: &'world mut InferenceArchive,
    pub(in crate::check) previous: Option<&'world InferenceArchive>,
    pub(in crate::check) counters: &'world InferenceCounters,
}

impl LinearityPass<'_> {
    pub(in crate::check) fn body(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        check: impl FnOnce() -> Result<linear::AnalysisResult, CompilerError>,
    ) -> Result<linear::AnalysisResult, CompilerError> {
        let key = definition_key(self.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let entry = &self.current.bodies[position];
        let previous = match self.previous {
            Some(previous) => previous.unchanged_body(budget, key, entry)?,
            None => None,
        };
        let site = BodySite {
            context: self.context(),
            module: definition_module(self.world, definition),
            key,
            span: entry.span,
        };
        let (assembly, stored) = StoredLinear::reused_or_checked(
            budget,
            site,
            previous.and_then(|previous| previous.linearity.as_ref()),
            linear::AnalysisResult::rebound,
            AnalysisCounters {
                reuses: &self.counters.linearity_reuses,
                executions: &self.counters.linearity_executions,
            },
            check,
        )?;
        self.current.bodies[position].linearity = Some(stored);
        Ok(assembly)
    }

    fn context(&self) -> BindingContext<'_> {
        BindingContext {
            world: self.world,
            catalog: self.catalog,
            coordinates: self.coordinates,
            bindings: self.bindings,
        }
    }
}

impl Retirement for Arc<ShapeFormula> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<StoredShape> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl StoredLinear {
    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        count_owner(budget, &mut counts.linearity_results)?;
        count_owner(budget, &mut counts.linearity_retirement_bills)?;
        self.projection.retained_owners(budget, counts)
    }
}

impl StoredReach {
    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        count_owner(budget, &mut counts.reach_results)?;
        count_owner(budget, &mut counts.reach_retirement_bills)?;
        self.projection.retained_owners(budget, counts)
    }
}

impl<R> Retirement for Arc<StoredAnalysis<R>> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<linear::AnalysisResult> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<ReachResult> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<BodyEffects> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<StoredEffects> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<BodyDiagnostics> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<StoredDiagnostics> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

pub(super) fn share_handle<T>(
    budget: &dyn Budget,
    value: &Arc<T>,
) -> Result<Arc<T>, CompilerError> {
    budget.nodes(1)?;
    budget.storage(LOGICAL_SLOT_BYTES)?;
    Ok(RetirementPermit::new(budget, 2)?
        .create(|| Arc::clone(value))
        .into_inner())
}

fn result_handle<T>(budget: &dyn Budget, result: T) -> Result<Arc<T>, CompilerError> {
    budget.nodes(1)?;
    budget.storage(LOGICAL_SLOT_BYTES)?;
    Ok(RetirementPermit::new(budget, 2)?
        .create(|| Arc::new(result))
        .into_inner())
}

fn sealed<S>(budget: &dyn Budget, build: impl FnOnce() -> S) -> Result<Arc<S>, CompilerError> {
    budget.nodes(2)?;
    budget.storage(LOGICAL_SLOT_BYTES)?;
    let record = RetirementPermit::new(budget, 1)?;
    let handle = RetirementPermit::new(budget, 2)?;
    let stored = record.create(build).into_inner();
    budget.poll()?;
    Ok(handle.create(|| Arc::new(stored)).into_inner())
}

fn definition_key(catalog: &outline::Catalog, definition: Definition) -> &Arc<identity::Identity> {
    match definition {
        Definition::Function(id) => &catalog.keys.functions[id.0 as usize],
        Definition::Test(index) => &catalog.keys.tests[index],
    }
}

fn definition_module(world: &World, definition: Definition) -> usize {
    let module = match definition {
        Definition::Function(id) => world.fn_info(id).module,
        Definition::Test(index) => world.tests[index].module,
    };
    module.0 as usize
}
