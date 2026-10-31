mod body;
pub(super) mod components;
mod dependencies;
pub(super) mod globals;
mod identity;
pub(super) mod outline;
pub(super) mod rebind;

pub(super) use body::BodyResult;
pub(super) use dependencies::LookupRecorder;
pub(crate) use identity::SourceModule;

use std::collections::HashMap;
use std::fmt;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use crate::check::transaction::retire::{self, Retirement};
use crate::compiler_control::{
    CompilerError,
    materialize::{Budget, RetirementPermit, reserve_map, reserve_vec},
};

use components::{BindingContext, BodySite};

macro_rules! result_identities {
    ($($name:ident($stored:ty)),* $(,)?) => {$(
        pub struct $name {
            result: Arc<$stored>,
        }

        impl Clone for $name {
            fn clone(&self) -> Self {
                Self {
                    result: Arc::clone(&self.result),
                }
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                Arc::ptr_eq(&self.result, &other.result)
            }
        }

        impl Eq for $name {}

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter
                    .debug_struct(stringify!($name))
                    .finish_non_exhaustive()
            }
        }

        impl Retirement for $name {
            fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
                retire::record(budget, [&self.result])
            }
        }
    )*};
}

pub(crate) struct AuthorityHeaders {
    records: Vec<AuthorityHeader>,
    imports: Vec<String>,
    protected: Vec<String>,
}

impl AuthorityHeaders {
    pub(crate) fn difference(
        &self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<Option<&'static str>, CompilerError> {
        use crate::compiler_control::materialize::text_eq;
        budget.work(1)?;
        if self.imports.len() != other.imports.len() {
            return Ok(Some("changed import bindings or graph"));
        }
        for (before, after) in self.imports.iter().zip(&other.imports) {
            if !text_eq(budget, before, after)? {
                return Ok(Some("changed import bindings or graph"));
            }
        }
        if self.records.len() != other.records.len()
            || self.protected.len() != other.protected.len()
        {
            return Ok(Some("changed non-authority declaration membership"));
        }
        for (before, after) in self.records.iter().zip(&other.records) {
            budget.work(1)?;
            if !before.key.same(budget, &after.key)?
                || !before.outline.same(budget, &after.outline)?
            {
                return Ok(Some(
                    "changed non-authority declaration header or visibility",
                ));
            }
        }
        for (before, after) in self.protected.iter().zip(&other.protected) {
            if !text_eq(budget, before, after)? {
                return Ok(Some("changed constant, test or conformance declaration"));
            }
        }
        Ok(None)
    }

    pub(crate) fn retire(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        retire::finish(budget, self, Ok(()))
    }
}

impl Retirement for AuthorityHeaders {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.records, &self.imports, &self.protected])
    }
}

struct AuthorityHeader {
    key: Arc<identity::Identity>,
    outline: outline::Outline,
}

impl Retirement for AuthorityHeader {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.key, &self.outline])
    }
}

#[derive(Default)]
pub(crate) struct InferenceCounters {
    pub(crate) executions: AtomicU64,
    pub(crate) reuses: AtomicU64,
    pub(crate) linearity_executions: AtomicU64,
    pub(crate) linearity_reuses: AtomicU64,
    pub(crate) effect_executions: AtomicU64,
    pub(crate) effect_reuses: AtomicU64,
    pub(crate) effect_iterations: AtomicU64,
    pub(crate) effect_component_solves: AtomicU64,
    pub(crate) reach_executions: AtomicU64,
    pub(crate) reach_reuses: AtomicU64,
    pub(crate) determinism_executions: AtomicU64,
    pub(crate) determinism_reuses: AtomicU64,
    pub(crate) shape_executions: AtomicU64,
    pub(crate) shape_reuses: AtomicU64,
    pub(crate) shape_iterations: AtomicU64,
    pub(crate) shape_component_solves: AtomicU64,
}

pub(crate) struct InferenceRequest<'sources> {
    pub(crate) sources: &'sources [SourceModule<'sources>],
    pub(crate) previous_world: Option<WorldReuse<'sources>>,
    pub(crate) previous: Option<&'sources InferenceArchive>,
    pub(crate) counters: &'sources InferenceCounters,
    pub(crate) output: Option<InferenceArchive>,
}

pub(crate) struct WorldReuse<'checked> {
    pub(crate) checked: &'checked super::Checked,
    pub(crate) previous_modules: &'checked [crate::project::ModuleData],
    pub(crate) modules: &'checked [crate::project::ModuleData],
    pub(crate) fallback: Option<&'checked crate::project::ModuleData>,
}

impl WorldReuse<'_> {
    pub(super) fn prepare(
        &self,
        budget: &dyn Budget,
        entry: usize,
        standard: super::StandardModules,
    ) -> Result<Option<Arc<super::world::World>>, CompilerError> {
        let prelude = standard.prelude;
        use crate::compiler_control::materialize::text_eq;
        budget.work(1)?;
        let Some(bound) = self.checked.execution_modules() else {
            return Ok(None);
        };
        if self.previous_modules.len() != self.modules.len()
            || bound.len() != self.modules.len() + usize::from(self.fallback.is_some())
            || self.checked.entry.0 as usize != entry + super::world::STD_MODULES
            || self
                .checked
                .world
                .prelude_module
                .map(|module| module.0 as usize)
                != Some(prelude + super::world::STD_MODULES)
            || self
                .checked
                .world
                .json_module
                .map(|module| module.0 as usize)
                != standard.json.map(|json| json + super::world::STD_MODULES)
        {
            return Ok(None);
        }
        for table in &self.checked.module_tables {
            budget.work(1)?;
            if !table.diagnostics.is_empty() {
                return Ok(None);
            }
        }
        for (index, module) in self.modules.iter().chain(self.fallback).enumerate() {
            budget.work(1)?;
            let original = &bound[index];
            if original.malformed
                || original.prelude != module.is_prelude()
                || !text_eq(budget, &original.name, &module.name)?
                || !text_eq(budget, &original.path, &module.path)?
            {
                return Ok(None);
            }
            if original.assembly.as_ptr() == Arc::as_ptr(module.execution_identity()) {
                budget.poll()?;
                continue;
            }
            let Some(previous) = self.previous_modules.get(index) else {
                return Ok(None);
            };
            if original.assembly.as_ptr() != Arc::as_ptr(previous.execution_identity())
                || !self.module_body_only(budget, index, previous, module)?
            {
                return Ok(None);
            }
        }
        budget.work(1)?;
        budget.nodes(2)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let world = retire::admit(budget, 2, || Arc::clone(&self.checked.world))?;
        budget.poll()?;
        Ok(Some(world))
    }

    fn module_body_only(
        &self,
        budget: &dyn Budget,
        index: usize,
        previous: &crate::project::ModuleData,
        current: &crate::project::ModuleData,
    ) -> Result<bool, CompilerError> {
        use crate::ast::Item;
        use crate::compiler_control::materialize::text_eq;
        let old = previous.ast();
        let new = current.ast();
        budget.work(1)?;
        if previous.source.len() != current.source.len()
            || old.items.len() != new.items.len()
            || old.exprs.len() != new.exprs.len()
            || old.pats.len() != new.pats.len()
            || old.types.len() != new.types.len()
        {
            return Ok(false);
        }
        for (before, after) in old
            .exprs
            .iter()
            .map(|node| node.span)
            .zip(new.exprs.iter().map(|node| node.span))
            .chain(
                old.pats
                    .iter()
                    .map(|node| node.span)
                    .zip(new.pats.iter().map(|node| node.span)),
            )
            .chain(
                old.types
                    .iter()
                    .map(|node| node.span)
                    .zip(new.types.iter().map(|node| node.span)),
            )
        {
            budget.work(1)?;
            if before != after {
                return Ok(false);
            }
        }
        let mut cursor = 0;
        for (before, after) in old.written_items().iter().zip(new.written_items()) {
            budget.work(1)?;
            let (Item::Fn(before_fn), Item::Fn(after_fn)) = (before, after) else {
                continue;
            };
            if before_fn.body != after_fn.body
                || before_fn.site != after_fn.site
                || before_fn.span != after_fn.span
            {
                return Ok(false);
            }
            let body = old.expr(before_fn.body).span;
            let start = body.start as usize;
            let end = body.end as usize;
            let (Some(before), Some(after)) = (
                previous.source.get(cursor..start),
                current.source.get(cursor..start),
            ) else {
                return Ok(false);
            };
            if end < start || end > current.source.len() || !text_eq(budget, before, after)? {
                return Ok(false);
            }
            let module = super::types::ModuleId((index + super::world::STD_MODULES) as u32);
            budget.lookup(1)?;
            let info = self
                .checked
                .world
                .fn_info(self.checked.world.fn_id(module, before_fn.site));
            let nonescaping = super::escape::nonescaping_params_in(budget, new, after_fn)?;
            let agrees = nonescaping_agrees(budget, nonescaping.as_ref(), info);
            if !retire::finish(budget, nonescaping.into_inner(), agrees)? {
                return Ok(false);
            }
            cursor = end;
        }
        let agrees = text_eq(
            budget,
            &previous.source[cursor..],
            &current.source[cursor..],
        )?;
        let naming = super::naming::check_module(budget, new)?.finish();
        let clean = naming.as_ref().is_empty();
        naming.retire_in(budget)?;
        budget.poll()?;
        Ok(agrees && clean)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[doc(hidden)]
pub struct RetainedSemanticOwners {
    pub archives: u64,
    pub inference_bodies: u64,
    pub inference_retirement_bills: u64,
    pub frozen_bodies: u64,
    pub linearity_results: u64,
    pub linearity_retirement_bills: u64,
    pub effect_results: u64,
    pub effect_retirement_bills: u64,
    pub reach_results: u64,
    pub reach_retirement_bills: u64,
    pub determinism_results: u64,
    pub determinism_retirement_bills: u64,
    pub shape_results: u64,
    pub assembly_inputs: u64,
    pub coordinate_data: u64,
    pub identity_bindings: u64,
    pub projections: u64,
    pub assembly_world_anchors: u64,
    pub namespace_anchors: u64,
    pub projection_world_anchors: u64,
    pub projection_coordinate_anchors: u64,
    pub initial_catalogs: u64,
    pub catalog_facts: u64,
    pub initial_catalog_versions: u64,
    pub catalog_world_anchors: u64,
    pub catalog_coordinate_anchors: u64,
}

pub(crate) struct InferenceArchive {
    bodies: Vec<BodyEntry>,
    shapes: Vec<Arc<globals::StoredShape>>,
    buckets: HashMap<u64, (Vec<usize>, u64)>,
    pub(super) assembly: Option<Arc<super::assembly::AssemblyInputs>>,
}

impl InferenceArchive {
    pub(crate) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        count_owner(budget, &mut counts.archives)?;
        for entry in &self.bodies {
            entry.result.retained_owners(budget, counts)?;
            budget.work(4)?;
            budget.poll()?;
            if let Some(stored) = &entry.linearity {
                stored.retained_owners(budget, counts)?;
            }
            if let Some(stored) = &entry.effects {
                stored.retained_owners(budget, counts)?;
            }
            if let Some(stored) = &entry.reach {
                stored.retained_owners(budget, counts)?;
            }
            if let Some(determinism) = &entry.determinism {
                determinism.retained_owners(budget, counts)?;
            }
        }
        for _ in &self.shapes {
            count_owner(budget, &mut counts.shape_results)?;
        }
        budget.work(1)?;
        budget.poll()?;
        if let Some(assembly) = &self.assembly {
            count_owner(budget, &mut counts.assembly_inputs)?;
            count_owner(budget, &mut counts.coordinate_data)?;
            count_owner(budget, &mut counts.identity_bindings)?;
            count_owner(budget, &mut counts.assembly_world_anchors)?;
            assembly.retained_catalog_owners(budget, counts)?;
        }
        Ok(())
    }
}

impl InferenceArchive {
    pub(crate) fn shape_results(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<ShapeResult>, CompilerError> {
        let mut results = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut results, &mut 0, self.shapes.len())?;
        for stored in &self.shapes {
            budget.work(1)?;
            budget.nodes(3)?;
            let record = RetirementPermit::new(budget, 1)?;
            let wrapper = RetirementPermit::new(budget, 1)?;
            let key = &stored.version.key;
            let kind = match key.kind {
                identity::Kind::Struct => ShapeKind::Struct,
                identity::Kind::Enum => ShapeKind::Enum,
                _ => return Err(budget.stop_error(CompilerError::Invalidated)),
            };
            let kind = retire::admit(budget, 1, || kind)?;
            let module = identity::owned_text(budget, &key.module)?;
            let name = identity::owned_text(budget, &key.name)?;
            budget.nodes(1)?;
            budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
            let result = RetirementPermit::new(budget, 2)?
                .create(|| Arc::clone(stored))
                .into_inner();
            let identity = wrapper
                .create(|| ShapeResultIdentity { result })
                .into_inner();
            results.push(
                record
                    .create(|| ShapeResult {
                        module,
                        name,
                        kind,
                        identity,
                    })
                    .into_inner(),
            );
        }
        budget.poll()?;
        Ok(results)
    }

    pub(crate) fn results(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<InferenceResult>, CompilerError> {
        let mut results = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut results, &mut 0, self.bodies.len())?;
        for entry in &self.bodies {
            budget.work(1)?;
            budget.nodes(6)?;
            let record = RetirementPermit::new(budget, 7)?;
            let identity_owner = RetirementPermit::new(budget, 1)?;
            let key = entry.result.key();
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
            let linearity_identity = shared_identity(budget, entry.linearity.as_ref(), |result| {
                LinearityResultIdentity { result }
            })?;
            let effect_identity = shared_identity(budget, entry.effects.as_ref(), |result| {
                EffectResultIdentity { result }
            })?;
            let reach_identity = shared_identity(budget, entry.reach.as_ref(), |result| {
                ReachResultIdentity { result }
            })?;
            let determinism_identity =
                shared_identity(budget, entry.determinism.as_ref(), |result| {
                    DeterminismResultIdentity { result }
                })?;
            budget.poll()?;
            results.push(
                record
                    .create(|| InferenceResult {
                        module,
                        name,
                        kind,
                        declaration: entry.span,
                        identity,
                        linearity_identity,
                        effect_identity,
                        reach_identity,
                        determinism_identity,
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
        budget.nodes(5)?;
        let record = RetirementPermit::new(budget, 1)?;
        let assembly = retire::admit(budget, 1, || None)?;
        let bodies = retire::admit(budget, 1, Vec::new)?;
        let shapes = retire::admit(budget, 1, Vec::new)?;
        let buckets = retire::admit(budget, 1, HashMap::new)?;
        Ok(record
            .create(|| Self {
                bodies,
                shapes,
                buckets,
                assembly,
            })
            .into_inner())
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        body: Arc<body::StoredBody>,
        span: crate::span::Span,
        capacities: &mut [u64; 2],
    ) -> Result<(), CompilerError> {
        let fingerprint = body.key().fingerprint;
        let needed = self
            .bodies
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.bodies, &mut capacities[0], needed)?;
        let slot = self.bodies.len();
        budget.nodes(1)?;
        let record = RetirementPermit::new(budget, 6)?;
        self.bodies.push(
            record
                .create(|| BodyEntry {
                    result: body,
                    span,
                    linearity: None,
                    effects: None,
                    reach: None,
                    determinism: None,
                })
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

    fn find(
        &self,
        budget: &dyn Budget,
        key: &Arc<identity::Identity>,
    ) -> Result<Option<&Arc<body::StoredBody>>, CompilerError> {
        Ok(self
            .find_position(budget, key)?
            .map(|index| &self.bodies[index].result))
    }

    fn required_position(
        &self,
        budget: &dyn Budget,
        key: &Arc<identity::Identity>,
    ) -> Result<usize, CompilerError> {
        self.find_position(budget, key)?
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn unchanged_body(
        &self,
        budget: &dyn Budget,
        key: &Arc<identity::Identity>,
        current: &BodyEntry,
    ) -> Result<Option<&BodyEntry>, CompilerError> {
        let Some(index) = self.find_position(budget, key)? else {
            return Ok(None);
        };
        let entry = &self.bodies[index];
        Ok(Arc::ptr_eq(&entry.result, &current.result).then_some(entry))
    }

    fn unchanged_analysis(
        &self,
        budget: &dyn Budget,
        key: &Arc<identity::Identity>,
        current: &BodyEntry,
    ) -> Result<Option<&BodyEntry>, CompilerError> {
        let body = self.unchanged_body(budget, key, current)?;
        Ok(body.filter(|entry| {
            matches!(
                (&entry.linearity, &current.linearity),
                (Some(previous), Some(current)) if Arc::ptr_eq(previous, current)
            )
        }))
    }

    fn find_position(
        &self,
        budget: &dyn Budget,
        key: &Arc<identity::Identity>,
    ) -> Result<Option<usize>, CompilerError> {
        budget.lookup(8)?;
        let Some((indices, _)) = self.buckets.get(&key.fingerprint) else {
            return Ok(None);
        };
        let mut found = None;
        for index in indices {
            budget.work(1)?;
            let body = &self.bodies[*index].result;
            if body.key().same(budget, key)? {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(*index);
            }
        }
        budget.poll()?;
        Ok(found)
    }
}

impl Retirement for InferenceArchive {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.bodies as &dyn Retirement,
                &self.buckets,
                &self.shapes,
                &self.assembly,
            ],
        )
    }
}

struct BodyEntry {
    result: Arc<body::StoredBody>,
    span: crate::span::Span,
    linearity: Option<Arc<globals::StoredLinear>>,
    effects: Option<Arc<globals::StoredEffects>>,
    reach: Option<Arc<globals::StoredReach>>,
    determinism: Option<Arc<globals::StoredDiagnostics>>,
}

impl Retirement for BodyEntry {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.result as &dyn Retirement,
                &self.span,
                &self.linearity,
                &self.effects,
                &self.reach,
                &self.determinism,
            ],
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InferenceKind {
    Function,
    Constant,
    Test,
}

impl Retirement for InferenceKind {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Struct,
    Enum,
}

impl Retirement for ShapeKind {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

#[derive(Debug)]
pub struct ShapeResult {
    pub module: String,
    pub name: String,
    pub kind: ShapeKind,
    pub identity: ShapeResultIdentity,
}

impl Retirement for ShapeResult {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.module as &dyn Retirement,
                &self.name,
                &self.kind,
                &self.identity,
            ],
        )
    }
}

#[derive(Debug)]
pub struct InferenceResult {
    pub module: String,
    pub name: String,
    pub kind: InferenceKind,
    pub declaration: crate::span::Span,
    pub identity: InferenceResultIdentity,
    pub linearity_identity: Option<LinearityResultIdentity>,
    pub effect_identity: Option<EffectResultIdentity>,
    pub reach_identity: Option<ReachResultIdentity>,
    pub determinism_identity: Option<DeterminismResultIdentity>,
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
                &self.linearity_identity,
                &self.effect_identity,
                &self.reach_identity,
                &self.determinism_identity,
            ],
        )
    }
}

pub(super) struct InferencePass<'world> {
    pub(super) world: &'world crate::check::world::World,
    pub(super) coordinates: &'world components::Coordinates,
    pub(super) identity: &'world rebind::Bindings,
    pub(super) request: &'world InferenceRequest<'world>,
    archive: InferenceArchive,
    capacities: [u64; 2],
}

impl<'world> InferencePass<'world> {
    pub(super) fn new(
        budget: &dyn Budget,
        world: &'world crate::check::world::World,
        coordinates: &'world components::Coordinates,
        identity: &'world rebind::Bindings,
        request: &'world InferenceRequest<'world>,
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

    #[expect(clippy::too_many_arguments)]
    pub(super) fn body(
        &mut self,
        budget: &dyn Budget,
        catalog: &outline::Catalog,
        key: &Arc<identity::Identity>,
        module: usize,
        span: crate::span::Span,
        target: &mut crate::check::ModuleTables,
        storage: &crate::check::infer::TableStorage,
        check: impl FnOnce(&LookupRecorder) -> Result<BodyResult, CompilerError>,
    ) -> Result<(), CompilerError> {
        self.typed_body(
            budget,
            catalog,
            key,
            module,
            span,
            target,
            storage,
            |recorder| check(recorder).map(|body| (None, body)),
        )
        .map(|_| ())
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn typed_body(
        &mut self,
        budget: &dyn Budget,
        catalog: &outline::Catalog,
        key: &Arc<identity::Identity>,
        module: usize,
        span: crate::span::Span,
        target: &mut crate::check::ModuleTables,
        storage: &crate::check::infer::TableStorage,
        check: impl FnOnce(
            &LookupRecorder,
        ) -> Result<
            (Option<crate::check::types::PrepaidTy>, BodyResult),
            CompilerError,
        >,
    ) -> Result<Option<crate::check::types::PrepaidTy>, CompilerError> {
        let source = self.request.sources[module - crate::check::world::STD_MODULES].text;
        let context = BindingContext {
            world: self.world,
            catalog,
            coordinates: self.coordinates,
            bindings: self.identity,
        };
        if let Some(previous) = self.request.previous
            && let Some(stored) = previous.find(budget, key)?
            && let Some(assembly) = stored.reuse(budget, context, source, span, target, storage)?
        {
            self.request.counters.reuses.fetch_add(1, Ordering::Relaxed);
            let stored = body::StoredBody::share(budget, stored)?;
            self.archive
                .push(budget, stored, span, &mut self.capacities)?;
            return Ok(assembly);
        }
        let recorder = LookupRecorder::new(budget)?;
        let (ty, body) = check(&recorder)?;
        let stored = body::StoredBody::prepare(
            budget,
            BodySite {
                context,
                module,
                key,
                span,
            },
            source,
            body::CheckedBody {
                body,
                events: recorder.finish(budget)?,
                constant_ty: ty.as_ref().map(crate::check::types::PrepaidTy::as_ref),
            },
            target,
            storage,
        )?;
        self.archive
            .push(budget, stored, span, &mut self.capacities)?;
        Ok(ty)
    }

    pub(super) fn finish(self) -> InferenceArchive {
        self.archive
    }
}

impl super::Checked {
    pub(crate) fn authority_headers(
        &self,
        budget: &dyn Budget,
        modules: &[crate::project::ModuleData],
    ) -> Result<AuthorityHeaders, CompilerError> {
        use crate::ast::Item;
        use outline::Outline;
        with_inference_sources(budget, modules, None, |sources| {
            let keys = identity::DefinitionKeys::create(budget, &self.world, sources)?;
            let mut records = retire::admit(budget, 1, Vec::new)?;
            let mut capacity = 0;
            let mut append = |key: &Arc<identity::Identity>, outline| {
                let needed = records
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_vec(budget, &mut records, &mut capacity, needed)?;
                budget.nodes(1)?;
                let row = RetirementPermit::new(budget, 1)?;
                let key = identity::Identity::share(budget, key)?;
                records.push(row.create(|| AuthorityHeader { key, outline }).into_inner());
                Ok::<_, CompilerError>(())
            };
            for (index, key) in keys.functions.iter().enumerate() {
                budget.work(1)?;
                if matches!(self.world.fns[index].site, crate::ast::ItemId::Main) {
                    continue;
                }
                append(
                    key,
                    Outline::authority_header(budget, &self.world, &keys, sources, index)?,
                )?;
            }
            for (index, key) in keys.structs.iter().enumerate() {
                append(key, Outline::structure(budget, &self.world, &keys, index)?)?;
            }
            for (index, key) in keys.enums.iter().enumerate() {
                append(
                    key,
                    Outline::enumeration(budget, &self.world, &keys, index)?,
                )?;
            }
            for (index, key) in keys.interfaces.iter().enumerate() {
                append(key, Outline::interface(budget, &self.world, &keys, index)?)?;
            }
            let mut protected = retire::admit(budget, 1, Vec::new)?;
            let mut protected_capacity = 0;
            let mut imports = retire::admit(budget, 1, Vec::new)?;
            let mut import_capacity = 0;
            for source in sources {
                budget.work(1)?;
                for item in source.ast.written_items() {
                    budget.work(1)?;
                    let span = match item {
                        Item::Import(item) => item.span,
                        Item::Const(item) => item.span,
                        Item::Test(item) => item.span,
                        Item::Conform(item) => item.span,
                        _ => continue,
                    };
                    let text = identity::source_slice(budget, source.text, span)?;
                    let (values, capacity) = if matches!(item, Item::Import(_)) {
                        (&mut imports, &mut import_capacity)
                    } else {
                        (&mut protected, &mut protected_capacity)
                    };
                    let needed = values
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    reserve_vec(budget, values, capacity, needed)?;
                    let row = RetirementPermit::new(budget, 1)?;
                    let text = identity::owned_text(budget, text)?;
                    values.push(row.create(|| text).into_inner());
                }
            }
            retire::finish(budget, keys, Ok(()))?;
            budget.nodes(1)?;
            Ok(RetirementPermit::new(budget, 1)?
                .create(|| AuthorityHeaders {
                    records,
                    imports,
                    protected,
                })
                .into_inner())
        })
    }
}

result_identities!(
    ShapeResultIdentity(globals::StoredShape),
    InferenceResultIdentity(body::StoredBody),
    LinearityResultIdentity(globals::StoredLinear),
    EffectResultIdentity(globals::StoredEffects),
    ReachResultIdentity(globals::StoredReach),
    DeterminismResultIdentity(globals::StoredDiagnostics),
);

pub(super) fn count_owner(budget: &dyn Budget, count: &mut u64) -> Result<(), CompilerError> {
    budget.work(1)?;
    budget.poll()?;
    *count = count
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    Ok(())
}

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

fn nonescaping_agrees(
    budget: &dyn Budget,
    nonescaping: &[bool],
    info: &super::world::FnInfo,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    if nonescaping.len() != info.params.len() {
        return Ok(false);
    }
    for (value, param) in nonescaping.iter().zip(&info.params) {
        budget.work(1)?;
        if *value != param.nonescaping {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn shared_identity<S, I>(
    budget: &dyn Budget,
    stored: Option<&Arc<S>>,
    identity: impl FnOnce(Arc<S>) -> I,
) -> Result<Option<I>, CompilerError> {
    let Some(stored) = stored else {
        return Ok(None);
    };
    budget.nodes(1)?;
    let owner = RetirementPermit::new(budget, 1)?;
    let result = globals::share_handle(budget, stored)?;
    Ok(Some(owner.create(|| identity(result)).into_inner()))
}

#[cfg(test)]
mod tests;
