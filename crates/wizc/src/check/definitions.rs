mod body;
pub(super) mod components;
mod dependencies;
mod identity;
pub(super) mod outline;
pub(super) mod rebind;

pub(super) use body::BodyResult;
pub(super) use dependencies::LookupRecorder;
pub(crate) use identity::SourceModule;

use crate::check::transaction::retire::{self, Retirement};
use crate::compiler_control::{
    CompilerError,
    materialize::{Budget, RetirementPermit, reserve_map, reserve_vec},
};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
pub(crate) struct InferenceCounters {
    pub(crate) executions: AtomicU64,
    pub(crate) reuses: AtomicU64,
}

pub(crate) struct InferenceRequest<'a> {
    pub(crate) sources: &'a [SourceModule<'a>],
    pub(crate) previous: Option<&'a InferenceArchive>,
    pub(crate) counters: &'a InferenceCounters,
    pub(crate) output: Option<InferenceArchive>,
}

pub(crate) struct InferenceArchive {
    bodies: Vec<BodyEntry>,
    buckets: HashMap<u64, (Vec<usize>, u64)>,
}

struct BodyEntry {
    result: Arc<body::StoredBody>,
    span: crate::span::Span,
}

impl Retirement for BodyEntry {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result, &self.span])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InferenceKind {
    Function,
    Constant,
    Test,
}

pub struct InferenceResultIdentity {
    result: Arc<body::StoredBody>,
}

impl Clone for InferenceResultIdentity {
    fn clone(&self) -> Self {
        Self {
            result: Arc::clone(&self.result),
        }
    }
}
impl PartialEq for InferenceResultIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}
impl Eq for InferenceResultIdentity {}
impl std::fmt::Debug for InferenceResultIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InferenceResultIdentity")
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct InferenceResult {
    pub module: String,
    pub name: String,
    pub kind: InferenceKind,
    pub declaration: crate::span::Span,
    pub identity: InferenceResultIdentity,
}

impl Retirement for InferenceResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
    }
}

impl Retirement for InferenceKind {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Retirement for InferenceResult {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.module,
                &self.name,
                &self.kind,
                &self.declaration,
                &self.identity,
            ],
        )
    }
}

impl InferenceArchive {
    pub(crate) fn results(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<InferenceResult>, CompilerError> {
        let mut results = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut results, &mut 0, self.bodies.len())?;
        for entry in &self.bodies {
            budget.work(1)?;
            budget.nodes(2)?;
            let record = RetirementPermit::new(budget, 3)?;
            let identity_owner = RetirementPermit::new(budget, 1)?;
            let key = &entry.result.key;
            let kind = match key.kind {
                identity::Kind::Function => InferenceKind::Function,
                identity::Kind::Constant => InferenceKind::Constant,
                identity::Kind::Test => InferenceKind::Test,
                _ => return Err(budget.stop_error(CompilerError::Invalidated)),
            };
            let module = identity::owned_text(budget, &key.module)?;
            let name = identity::owned_text(budget, &key.name)?;
            let result = body::StoredBody::share(budget, &entry.result)?;
            let identity = identity_owner
                .create(|| InferenceResultIdentity { result })
                .into_inner();
            budget.poll()?;
            results.push(
                record
                    .create(|| InferenceResult {
                        module,
                        name,
                        kind,
                        declaration: entry.span,
                        identity,
                    })
                    .into_inner(),
            );
        }
        budget.poll()?;
        Ok(results)
    }
    pub(crate) fn prepare_retirement(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let work = self.retirement_work_in(budget)?;
        budget.work(work)?;
        budget.poll()
    }
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(3)?;
        let record = RetirementPermit::new(budget, 1)?;
        let bodies = retire::admit(budget, 1, Vec::new)?;
        let buckets = retire::admit(budget, 1, HashMap::new)?;
        Ok(record.create(|| Self { bodies, buckets }).into_inner())
    }

    fn find(
        &self,
        budget: &dyn Budget,
        key: &Arc<identity::Identity>,
    ) -> Result<Option<&Arc<body::StoredBody>>, CompilerError> {
        budget.lookup(8)?;
        let Some((indices, _)) = self.buckets.get(&key.fingerprint) else {
            return Ok(None);
        };
        let mut found = None;
        for index in indices {
            budget.work(1)?;
            let body = &self.bodies[*index].result;
            if body.key.same(budget, key)? {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(body);
            }
        }
        budget.poll()?;
        Ok(found)
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        body: Arc<body::StoredBody>,
        span: crate::span::Span,
        capacities: &mut [u64; 2],
    ) -> Result<(), CompilerError> {
        let fingerprint = body.key.fingerprint;
        let needed = self
            .bodies
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.bodies, &mut capacities[0], needed)?;
        let slot = self.bodies.len();
        budget.nodes(1)?;
        let record = RetirementPermit::new(budget, 2)?;
        self.bodies.push(
            record
                .create(|| BodyEntry { result: body, span })
                .into_inner(),
        );
        budget.lookup(8)?;
        if !self.buckets.contains_key(&fingerprint) {
            let needed = self
                .buckets
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_map(budget, &mut self.buckets, &mut capacities[1], needed)?;
            budget.nodes(3)?;
            let pair = RetirementPermit::new(budget, 2)?;
            let bucket = RetirementPermit::new(budget, 2)?;
            let values = retire::admit(budget, 1, Vec::new)?;
            let bucket = bucket.create(|| (values, 0)).into_inner();
            let (key, value) = pair.create(|| (fingerprint, bucket)).into_inner();
            self.buckets.insert(key, value);
        }
        budget.lookup(8)?;
        let (values, capacity) = self
            .buckets
            .get_mut(&fingerprint)
            .expect("admitted body bucket");
        let needed = values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, values, capacity, needed)?;
        budget.nodes(1)?;
        values.push(retire::admit(budget, 1, || slot)?);
        budget.poll()
    }
}

impl Retirement for InferenceArchive {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.bodies as &dyn Retirement, &self.buckets])
    }
}

pub(super) struct InferencePass<'a> {
    pub(super) world: &'a crate::check::world::World,
    pub(super) coordinates: &'a components::Coordinates,
    pub(super) identity: &'a rebind::Bindings,
    pub(super) request: &'a InferenceRequest<'a>,
    archive: InferenceArchive,
    capacities: [u64; 2],
}

impl<'a> InferencePass<'a> {
    pub(super) fn new(
        budget: &dyn Budget,
        world: &'a crate::check::world::World,
        coordinates: &'a components::Coordinates,
        identity: &'a rebind::Bindings,
        request: &'a InferenceRequest<'a>,
    ) -> Result<Self, CompilerError> {
        Ok(Self {
            world,
            coordinates,
            identity,
            request,
            archive: InferenceArchive::new(budget)?,
            capacities: [0; 2],
        })
    }

    pub(super) fn body(
        &mut self,
        budget: &dyn Budget,
        catalog: &outline::Catalog,
        key: &Arc<identity::Identity>,
        module: usize,
        span: crate::span::Span,
        check: impl FnOnce(&LookupRecorder) -> Result<BodyResult, CompilerError>,
    ) -> Result<BodyResult, CompilerError> {
        self.typed_body(budget, catalog, key, module, span, |recorder| {
            check(recorder).map(|body| (None, body))
        })
        .map(|(_, body)| body)
    }

    pub(super) fn typed_body(
        &mut self,
        budget: &dyn Budget,
        catalog: &outline::Catalog,
        key: &Arc<identity::Identity>,
        module: usize,
        span: crate::span::Span,
        check: impl FnOnce(
            &LookupRecorder,
        ) -> Result<
            (Option<crate::check::types::PrepaidTy>, BodyResult),
            CompilerError,
        >,
    ) -> Result<(Option<crate::check::types::PrepaidTy>, BodyResult), CompilerError> {
        let source = self.request.sources[module - crate::check::world::STD_MODULES].text;
        if let Some(previous) = self.request.previous
            && let Some(stored) = previous.find(budget, key)?
            && let Some(assembly) =
                stored.reuse(budget, self.world, catalog, self.coordinates, source, span)?
        {
            self.request.counters.reuses.fetch_add(1, Ordering::Relaxed);
            let stored = body::StoredBody::share(budget, stored)?;
            self.archive
                .push(budget, stored, span, &mut self.capacities)?;
            return Ok(assembly);
        }
        let recorder = LookupRecorder::new(budget)?;
        let (ty, body) = check(&recorder)?;
        let (assembly, stored) = body::StoredBody::prepare(
            budget,
            self.world,
            catalog,
            self.coordinates,
            self.identity,
            module,
            key,
            span,
            source,
            body,
            recorder.finish(budget)?,
            ty.as_ref().map(crate::check::types::PrepaidTy::as_ref),
        )?;
        self.archive
            .push(budget, stored, span, &mut self.capacities)?;
        Ok((ty, assembly))
    }

    pub(super) fn finish(self) -> InferenceArchive {
        self.archive
    }
}

#[cfg(test)]
mod tests;

pub(crate) fn with_inference_sources<R>(
    budget: &dyn Budget,
    modules: &[crate::project::ModuleData],
    fallback: Option<&crate::project::ModuleData>,
    work: impl FnOnce(&[SourceModule<'_>]) -> Result<R, CompilerError>,
) -> Result<R, CompilerError> {
    let mut sources = retire::admit(budget, 1, Vec::new)?;
    let mut capacity = 0;
    for module in modules.iter().chain(fallback) {
        let needed = sources
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut sources, &mut capacity, needed)?;
        budget.nodes(1)?;
        let record = RetirementPermit::new(budget, 3)?;
        sources.push(
            record
                .create(|| SourceModule {
                    ast: module.ast(),
                    text: &module.source,
                })
                .into_inner(),
        );
    }
    match work(&sources) {
        Ok(value) => {
            retire::finish(budget, sources, Ok(()))?;
            Ok(value)
        }
        Err(error) => Err(retire::reject_owner(budget, sources, error)),
    }
}
