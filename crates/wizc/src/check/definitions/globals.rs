use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::check::effects::{BodyEffects, FnEffects};
use crate::check::linear::{self, Definition};
use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::FnId;
use crate::check::world::World;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

use super::components::{BindingContext, BodySite, Projection};
use super::{
    BodyEntry, InferenceArchive, InferenceCounters, RetainedSemanticOwners, count_owner, identity,
    outline, rebind,
};

pub(super) type StoredLinear = StoredAnalysis<linear::ModuleOutput>;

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
        counters: &AnalysisCounters<'_>,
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
        retire::frozen_work(budget, self.retirement_work)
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
        budget: &dyn Budget,
        stored: &Arc<Self>,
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
        retire::frozen_work(budget, self.retirement_work)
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

pub(in crate::check) struct AnalysisPass<'world> {
    pub(in crate::check) context: BindingContext<'world>,
    pub(in crate::check) current: &'world mut InferenceArchive,
    pub(in crate::check) previous: Option<&'world InferenceArchive>,
    pub(in crate::check) counters: &'world InferenceCounters,
}

impl<'world> AnalysisPass<'world> {
    pub(in crate::check) fn effects_load(
        &self,
        budget: &dyn Budget,
        definition: Definition,
    ) -> Result<Option<EffectReuse>, CompilerError> {
        let key = definition_key(self.context.catalog, definition);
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
        StoredEffects::reuse_copy(budget, stored, self.context)
    }

    pub(in crate::check) fn effects_reuse(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        reuse: EffectReuse,
    ) -> Result<BodyEffects, CompilerError> {
        let position = self
            .current
            .required_position(budget, definition_key(self.context.catalog, definition))?;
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

    pub(in crate::check) fn effects_store(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        result: BodyEffects,
        dependencies: Vec<(FnId, FnEffects)>,
    ) -> Result<BodyEffects, CompilerError> {
        let key = definition_key(self.context.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let site = BodySite {
            context: self.context,
            module: definition_module(self.context.world, definition),
            key,
            span: self.current.bodies[position].span,
        };
        let (assembly, stored) = StoredEffects::prepare(budget, site, result, dependencies)?;
        self.current.bodies[position].effects = Some(stored);
        Ok(assembly)
    }

    pub(in crate::check) fn linearity_body(
        &mut self,
        budget: &dyn Budget,
        definition: Definition,
        check: impl FnOnce() -> Result<linear::ModuleOutput, CompilerError>,
    ) -> Result<linear::ModuleOutput, CompilerError> {
        let AnalysisSite {
            position,
            previous,
            site,
        } = self.analysis_site(budget, definition)?;
        let (assembly, stored) = StoredLinear::reused_or_checked(
            budget,
            site,
            previous.and_then(|previous| previous.linearity.as_ref()),
            linear::ModuleOutput::rebound,
            &AnalysisCounters {
                reuses: &self.counters.linearity_reuses,
                executions: &self.counters.linearity_executions,
            },
            check,
        )?;
        self.current.bodies[position].linearity = Some(stored);
        Ok(assembly)
    }

    fn analysis_site(
        &self,
        budget: &dyn Budget,
        definition: Definition,
    ) -> Result<AnalysisSite<'world>, CompilerError> {
        let key = definition_key(self.context.catalog, definition);
        let position = self.current.required_position(budget, key)?;
        let entry = &self.current.bodies[position];
        let previous = match self.previous {
            Some(previous) => previous.unchanged_body(budget, key, entry)?,
            None => None,
        };
        Ok(AnalysisSite {
            position,
            previous,
            site: BodySite {
                context: self.context,
                module: definition_module(self.context.world, definition),
                key,
                span: entry.span,
            },
        })
    }
}

struct AnalysisSite<'world> {
    position: usize,
    previous: Option<&'world BodyEntry>,
    site: BodySite<'world>,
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

impl<R> Retirement for Arc<StoredAnalysis<R>> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<linear::ModuleOutput> {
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

pub(in crate::check) fn share_handle<T>(
    budget: &dyn Budget,
    value: &Arc<T>,
) -> Result<Arc<T>, CompilerError> {
    budget.nodes(1)?;
    budget.storage(LOGICAL_SLOT_BYTES)?;
    Ok(RetirementPermit::new(budget, 2)?
        .create(|| Arc::clone(value))
        .into_inner())
}

pub(in crate::check) fn definition_key(
    catalog: &outline::Catalog,
    definition: Definition,
) -> &Arc<identity::Identity> {
    match definition {
        Definition::Function(id) => &catalog.keys.functions[id.0 as usize],
        Definition::Test(index) => &catalog.keys.tests[index],
    }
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

fn definition_module(world: &World, definition: Definition) -> usize {
    let module = match definition {
        Definition::Function(id) => world.fn_info(id).module,
        Definition::Test(index) => world.tests[index].module,
    };
    module.0 as usize
}
