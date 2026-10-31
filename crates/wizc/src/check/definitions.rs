mod body;
pub(super) mod components;
mod dependencies;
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
            || self.checked.world.prelude_module.map(|v| v.0 as usize)
                != Some(prelude + super::world::STD_MODULES)
            || self.checked.world.json_module.map(|v| v.0 as usize)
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
            if original.has_syntax_errors
                || original.is_prelude != module.is_prelude()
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
        for (a, b) in old
            .exprs
            .iter()
            .map(|v| v.span)
            .zip(new.exprs.iter().map(|v| v.span))
            .chain(
                old.pats
                    .iter()
                    .map(|v| v.span)
                    .zip(new.pats.iter().map(|v| v.span)),
            )
            .chain(
                old.types
                    .iter()
                    .map(|v| v.span)
                    .zip(new.types.iter().map(|v| v.span)),
            )
        {
            budget.work(1)?;
            if a != b {
                return Ok(false);
            }
        }
        let mut cursor = 0;
        for (a, b) in old.written_items().iter().zip(new.written_items()) {
            budget.work(1)?;
            let (Item::Fn(a), Item::Fn(b)) = (a, b) else {
                continue;
            };
            if a.body != b.body || a.site != b.site || a.span != b.span {
                return Ok(false);
            }
            let body = old.expr(a.body).span;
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
                .fn_info(self.checked.world.fn_id(module, a.site));
            let nonescaping = super::escape::nonescaping_params_in(budget, new, b)?;
            let agrees = (|| {
                budget.work(1)?;
                if nonescaping.as_ref().len() != info.params.len() {
                    return Ok(false);
                }
                for (value, param) in nonescaping.as_ref().iter().zip(&info.params) {
                    budget.work(1)?;
                    if *value != param.nonescaping {
                        return Ok(false);
                    }
                }
                budget.poll()?;
                Ok(true)
            })();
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
            let linearity_identity = match &entry.linearity {
                Some(result) => {
                    budget.nodes(1)?;
                    let owner = RetirementPermit::new(budget, 1)?;
                    let result = globals::StoredLinear::share(budget, result)?;
                    Some(
                        owner
                            .create(|| LinearityResultIdentity { result })
                            .into_inner(),
                    )
                }
                None => None,
            };
            let effect_identity = match &entry.effects {
                Some(result) => {
                    budget.nodes(1)?;
                    let owner = RetirementPermit::new(budget, 1)?;
                    let result = globals::StoredEffects::share(budget, result)?;
                    Some(
                        owner
                            .create(|| EffectResultIdentity { result })
                            .into_inner(),
                    )
                }
                None => None,
            };
            let reach_identity = match &entry.reach {
                Some(result) => {
                    budget.nodes(1)?;
                    let owner = RetirementPermit::new(budget, 1)?;
                    let result = globals::StoredReach::share(budget, result)?;
                    Some(owner.create(|| ReachResultIdentity { result }).into_inner())
                }
                None => None,
            };
            let determinism_identity = match &entry.determinism {
                Some(result) => {
                    budget.nodes(1)?;
                    let owner = RetirementPermit::new(budget, 1)?;
                    let result = globals::StoredDiagnostics::share(budget, result)?;
                    Some(
                        owner
                            .create(|| DeterminismResultIdentity { result })
                            .into_inner(),
                    )
                }
                None => None,
            };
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

pub struct ShapeResultIdentity {
    result: Arc<globals::StoredShape>,
}

impl Clone for ShapeResultIdentity {
    fn clone(&self) -> Self {
        Self {
            result: Arc::clone(&self.result),
        }
    }
}

impl PartialEq for ShapeResultIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}

impl Eq for ShapeResultIdentity {}

impl fmt::Debug for ShapeResultIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ShapeResultIdentity")
            .finish_non_exhaustive()
    }
}

impl Retirement for ShapeResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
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

impl fmt::Debug for InferenceResultIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InferenceResultIdentity")
            .finish_non_exhaustive()
    }
}

impl Retirement for InferenceResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
    }
}

pub struct LinearityResultIdentity {
    result: Arc<globals::StoredLinear>,
}

impl Clone for LinearityResultIdentity {
    fn clone(&self) -> Self {
        Self {
            result: Arc::clone(&self.result),
        }
    }
}

impl PartialEq for LinearityResultIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}

impl Eq for LinearityResultIdentity {}

impl fmt::Debug for LinearityResultIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LinearityResultIdentity")
            .finish_non_exhaustive()
    }
}

impl Retirement for LinearityResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
    }
}

pub struct EffectResultIdentity {
    result: Arc<globals::StoredEffects>,
}

impl Clone for EffectResultIdentity {
    fn clone(&self) -> Self {
        Self {
            result: Arc::clone(&self.result),
        }
    }
}

impl PartialEq for EffectResultIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}

impl Eq for EffectResultIdentity {}

impl fmt::Debug for EffectResultIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EffectResultIdentity")
            .finish_non_exhaustive()
    }
}

impl Retirement for EffectResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
    }
}

pub struct ReachResultIdentity {
    result: Arc<globals::StoredReach>,
}

impl Clone for ReachResultIdentity {
    fn clone(&self) -> Self {
        Self {
            result: Arc::clone(&self.result),
        }
    }
}

impl PartialEq for ReachResultIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}

impl Eq for ReachResultIdentity {}

impl fmt::Debug for ReachResultIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReachResultIdentity")
            .finish_non_exhaustive()
    }
}

impl Retirement for ReachResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
    }
}

pub struct DeterminismResultIdentity {
    result: Arc<globals::StoredDiagnostics>,
}

impl Clone for DeterminismResultIdentity {
    fn clone(&self) -> Self {
        Self {
            result: Arc::clone(&self.result),
        }
    }
}

impl PartialEq for DeterminismResultIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}

impl Eq for DeterminismResultIdentity {}

impl fmt::Debug for DeterminismResultIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeterminismResultIdentity")
            .finish_non_exhaustive()
    }
}

impl Retirement for DeterminismResultIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.result])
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
        if let Some(previous) = self.request.previous
            && let Some(stored) = previous.find(budget, key)?
            && let Some(assembly) = stored.reuse(
                budget,
                self.world,
                catalog,
                self.coordinates,
                self.identity,
                source,
                span,
                target,
                storage,
            )?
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

pub(super) mod globals {
    use super::*;
    use crate::check::{linear, world::World};
    use crate::compiler_control::LOGICAL_SLOT_BYTES;

    pub(in crate::check) struct ShapeFormula {
        pub(in crate::check) always: bool,
        pub(in crate::check) params: Vec<u32>,
    }
    impl ShapeFormula {
        pub(in crate::check) fn share(
            budget: &dyn Budget,
            value: &Arc<Self>,
        ) -> Result<Arc<Self>, CompilerError> {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            Ok(RetirementPermit::new(budget, 2)?
                .create(|| Arc::clone(value))
                .into_inner())
        }
    }
    impl Retirement for ShapeFormula {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::record(budget, [&self.always as &dyn Retirement, &self.params])
        }
    }
    impl Retirement for Arc<ShapeFormula> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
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
    impl Retirement for Arc<StoredShape> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }

    pub(super) struct StoredLinear {
        result: Arc<linear::AnalysisResult>,
        projection: components::Projection,
        module: usize,
        retirement_work: u64,
    }

    impl StoredLinear {
        #[cfg(test)]
        pub(super) fn fields(&self) -> [&dyn Retirement; 2] {
            [&self.result as &dyn Retirement, &self.projection]
        }

        #[cfg(test)]
        pub(super) fn captured_work(&self) -> u64 {
            self.retirement_work
        }

        #[cfg(test)]
        pub(super) fn result(&self) -> &Arc<linear::AnalysisResult> {
            &self.result
        }

        pub(super) fn retained_owners(
            &self,
            budget: &dyn Budget,
            counts: &mut super::RetainedSemanticOwners,
        ) -> Result<(), CompilerError> {
            super::count_owner(budget, &mut counts.linearity_results)?;
            super::count_owner(budget, &mut counts.linearity_retirement_bills)?;
            self.projection.retained_owners(budget, counts)
        }

        #[expect(clippy::too_many_arguments)]
        pub(super) fn prepare(
            budget: &dyn Budget,
            world: &World,
            catalog: &outline::Catalog,
            coordinates: &components::Coordinates,
            bindings: &rebind::Bindings,
            module: usize,
            key: &Arc<identity::Identity>,
            span: crate::span::Span,
            result: linear::AnalysisResult,
        ) -> Result<(linear::AnalysisResult, Arc<Self>), CompilerError> {
            let collector = components::BindingCollector::new(budget)?;
            let observer = |value| collector.observe(budget, value);
            let rebinding = rebind::Rebinding {
                budget,
                bindings,
                module,
                observer: Some(&observer),
            };
            let assembly = result.rebound(&rebinding)?;
            let projection = collector.finish(budget, world, catalog, coordinates, key, span)?;
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let result = RetirementPermit::new(budget, 2)?
                .create(|| Arc::new(result))
                .into_inner();
            let retirement_work =
                retire::prepare_frozen_work(budget, [&result as &dyn Retirement, &projection])?;
            budget.nodes(2)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let record = RetirementPermit::new(budget, 1)?;
            let handle = RetirementPermit::new(budget, 2)?;
            let stored = record
                .create(|| Self {
                    result,
                    projection,
                    module,
                    retirement_work,
                })
                .into_inner();
            budget.poll()?;
            let stored = handle.create(|| Arc::new(stored)).into_inner();
            Ok((assembly, stored))
        }

        pub(super) fn share(
            budget: &dyn Budget,
            value: &Arc<Self>,
        ) -> Result<Arc<Self>, CompilerError> {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            Ok(RetirementPermit::new(budget, 2)?
                .create(|| Arc::clone(value))
                .into_inner())
        }
    }

    pub(super) struct StoredReach {
        result: Arc<crate::check::determinism::ReachResult>,
        projection: components::Projection,
        module: usize,
        retirement_work: u64,
    }

    impl StoredReach {
        #[cfg(test)]
        pub(super) fn fields(&self) -> [&dyn Retirement; 2] {
            [&self.result as &dyn Retirement, &self.projection]
        }

        #[cfg(test)]
        pub(super) fn captured_work(&self) -> u64 {
            self.retirement_work
        }

        #[cfg(test)]
        pub(super) fn result(&self) -> &Arc<crate::check::determinism::ReachResult> {
            &self.result
        }

        pub(super) fn retained_owners(
            &self,
            budget: &dyn Budget,
            counts: &mut super::RetainedSemanticOwners,
        ) -> Result<(), CompilerError> {
            super::count_owner(budget, &mut counts.reach_results)?;
            super::count_owner(budget, &mut counts.reach_retirement_bills)?;
            self.projection.retained_owners(budget, counts)
        }

        #[expect(clippy::too_many_arguments)]
        pub(super) fn prepare(
            budget: &dyn Budget,
            world: &World,
            catalog: &outline::Catalog,
            coordinates: &components::Coordinates,
            bindings: &rebind::Bindings,
            module: usize,
            key: &Arc<identity::Identity>,
            span: crate::span::Span,
            result: crate::check::determinism::ReachResult,
        ) -> Result<(crate::check::determinism::ReachResult, Arc<Self>), CompilerError> {
            let collector = components::BindingCollector::new(budget)?;
            let observer = |value| collector.observe(budget, value);
            let rebinding = rebind::Rebinding {
                budget,
                bindings,
                module,
                observer: Some(&observer),
            };
            let assembly = result.rebound(&rebinding)?;
            let projection = collector.finish(budget, world, catalog, coordinates, key, span)?;
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let result = RetirementPermit::new(budget, 2)?
                .create(|| Arc::new(result))
                .into_inner();
            let retirement_work =
                retire::prepare_frozen_work(budget, [&result as &dyn Retirement, &projection])?;
            budget.nodes(2)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let record = RetirementPermit::new(budget, 1)?;
            let handle = RetirementPermit::new(budget, 2)?;
            let stored = record
                .create(|| Self {
                    result,
                    projection,
                    module,
                    retirement_work,
                })
                .into_inner();
            budget.poll()?;
            let stored = handle.create(|| Arc::new(stored)).into_inner();
            Ok((assembly, stored))
        }

        pub(super) fn share(
            budget: &dyn Budget,
            value: &Arc<Self>,
        ) -> Result<Arc<Self>, CompilerError> {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            Ok(RetirementPermit::new(budget, 2)?
                .create(|| Arc::clone(value))
                .into_inner())
        }
    }

    pub(super) struct StoredEffects {
        result: Arc<crate::check::effect_check::BodyEffects>,
        dependencies: Vec<(
            crate::check::types::FnId,
            crate::check::effect_check::FnEffects,
        )>,
        projection: components::Projection,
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
        pub(super) fn result(&self) -> &Arc<crate::check::effect_check::BodyEffects> {
            &self.result
        }

        pub(super) fn retained_owners(
            &self,
            budget: &dyn Budget,
            counts: &mut super::RetainedSemanticOwners,
        ) -> Result<(), CompilerError> {
            super::count_owner(budget, &mut counts.effect_results)?;
            super::count_owner(budget, &mut counts.effect_retirement_bills)?;
            self.projection.retained_owners(budget, counts)
        }

        #[expect(clippy::too_many_arguments)]
        pub(super) fn prepare(
            budget: &dyn Budget,
            world: &World,
            catalog: &outline::Catalog,
            coordinates: &components::Coordinates,
            bindings: &rebind::Bindings,
            module: usize,
            key: &Arc<identity::Identity>,
            span: crate::span::Span,
            result: crate::check::effect_check::BodyEffects,
            dependencies: Vec<(
                crate::check::types::FnId,
                crate::check::effect_check::FnEffects,
            )>,
        ) -> Result<(crate::check::effect_check::BodyEffects, Arc<Self>), CompilerError> {
            let collector = components::BindingCollector::new(budget)?;
            let observer = |value| collector.observe(budget, value);
            let rebinding = rebind::Rebinding {
                budget,
                bindings,
                module,
                observer: Some(&observer),
            };
            let assembly = result.rebound(&rebinding)?;
            for (callee, summary) in &dependencies {
                budget.work(1)?;
                rebinding.function_id(*callee)?;
                let copied = summary.rebound(&rebinding)?;
                retire::finish(budget, copied, Ok(()))?;
            }
            let projection = collector.finish(budget, world, catalog, coordinates, key, span)?;
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let result = RetirementPermit::new(budget, 2)?
                .create(|| Arc::new(result))
                .into_inner();
            let retirement_work = retire::prepare_frozen_work(
                budget,
                [&result as &dyn Retirement, &dependencies, &projection],
            )?;
            budget.nodes(2)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let record = RetirementPermit::new(budget, 1)?;
            let handle = RetirementPermit::new(budget, 2)?;
            let stored = record
                .create(|| Self {
                    result,
                    dependencies,
                    projection,
                    module,
                    retirement_work,
                })
                .into_inner();
            budget.poll()?;
            Ok((assembly, handle.create(|| Arc::new(stored)).into_inner()))
        }

        pub(super) fn share(
            budget: &dyn Budget,
            value: &Arc<Self>,
        ) -> Result<Arc<Self>, CompilerError> {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            Ok(RetirementPermit::new(budget, 2)?
                .create(|| Arc::clone(value))
                .into_inner())
        }
    }

    impl Retirement for Arc<crate::check::effect_check::BodyEffects> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }
    impl Retirement for StoredEffects {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::frozen_work(budget, &self.retirement_work)
        }
    }

    impl Retirement for Arc<StoredEffects> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            budget.work(1)?;
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }

    pub(in crate::check) struct EffectReuse {
        pub(in crate::check) result: crate::check::effect_check::BodyEffects,
        pub(in crate::check) dependencies: Vec<(
            crate::check::types::FnId,
            crate::check::effect_check::FnEffects,
        )>,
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

    pub(in crate::check) struct EffectPass<'counters> {
        pub(in crate::check) counters: &'counters InferenceCounters,
        pub(in crate::check) world: &'counters World,
        pub(in crate::check) catalog: &'counters outline::Catalog,
        pub(in crate::check) coordinates: &'counters components::Coordinates,
        pub(in crate::check) bindings: &'counters rebind::Bindings,
        pub(in crate::check) current: &'counters mut InferenceArchive,
        pub(in crate::check) previous: Option<&'counters InferenceArchive>,
    }

    impl EffectPass<'_> {
        fn key(&self, definition: linear::Definition) -> &Arc<identity::Identity> {
            match definition {
                linear::Definition::Function(id) => &self.catalog.keys.functions[id.0 as usize],
                linear::Definition::Test(index) => &self.catalog.keys.tests[index],
            }
        }

        pub(in crate::check) fn load(
            &self,
            budget: &dyn Budget,
            definition: linear::Definition,
        ) -> Result<Option<EffectReuse>, CompilerError> {
            let key = self.key(definition);
            let position = self
                .current
                .find_position(budget, key)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let current = &self.current.bodies[position];
            let Some(previous) = self.previous else {
                return Ok(None);
            };
            let Some(index) = previous.find_position(budget, key)? else {
                return Ok(None);
            };
            let previous = &previous.bodies[index];
            if !Arc::ptr_eq(&current.result, &previous.result)
                || !matches!((&current.linearity, &previous.linearity), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
            {
                return Ok(None);
            }
            let Some(stored) = &previous.effects else {
                return Ok(None);
            };
            let Some(bindings) = stored.projection.resolve_bindings(
                budget,
                self.world,
                self.catalog,
                self.coordinates,
                self.bindings,
            )?
            else {
                return Ok(None);
            };
            let copied = (|| {
                let rebinding = rebind::Rebinding {
                    budget,
                    bindings: &bindings,
                    module: stored.module,
                    observer: None,
                };
                let result = stored.result.rebound(&rebinding)?;
                let mut dependencies = retire::admit(budget, 1, Vec::new)?;
                reserve_vec(budget, &mut dependencies, &mut 0, stored.dependencies.len())?;
                for (callee, summary) in &stored.dependencies {
                    budget.work(1)?;
                    budget.nodes(2)?;
                    let callee = rebinding.function_id(*callee)?;
                    let summary = summary.rebound(&rebinding)?;
                    let pair = RetirementPermit::new(budget, 2)?
                        .create(|| (callee, summary))
                        .into_inner();
                    dependencies.push(pair);
                }
                let stored = StoredEffects::share(budget, stored)?;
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
            })();
            match copied {
                Ok(result) => {
                    retire::finish(budget, bindings, Ok(()))?;
                    Ok(Some(result))
                }
                Err(error) => Err(retire::reject_owner(budget, bindings, error)),
            }
        }

        pub(in crate::check) fn reuse(
            &mut self,
            budget: &dyn Budget,
            definition: linear::Definition,
            reuse: EffectReuse,
        ) -> Result<crate::check::effect_check::BodyEffects, CompilerError> {
            let position = self
                .current
                .find_position(budget, self.key(definition))?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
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
            definition: linear::Definition,
            result: crate::check::effect_check::BodyEffects,
            dependencies: Vec<(
                crate::check::types::FnId,
                crate::check::effect_check::FnEffects,
            )>,
        ) -> Result<crate::check::effect_check::BodyEffects, CompilerError> {
            let key = self.key(definition);
            let position = self
                .current
                .find_position(budget, key)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let module = match definition {
                linear::Definition::Function(id) => self.world.fn_info(id).module,
                linear::Definition::Test(index) => self.world.tests[index].module,
            };
            let (assembly, stored) = StoredEffects::prepare(
                budget,
                self.world,
                self.catalog,
                self.coordinates,
                self.bindings,
                module.0 as usize,
                key,
                self.current.bodies[position].span,
                result,
                dependencies,
            )?;
            self.current.bodies[position].effects = Some(stored);
            Ok(assembly)
        }
    }

    impl Retirement for Arc<linear::AnalysisResult> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }

    impl Retirement for StoredLinear {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::frozen_work(budget, &self.retirement_work)
        }
    }

    impl Retirement for Arc<StoredLinear> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            budget.work(1)?;
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }

    impl Retirement for Arc<crate::check::determinism::ReachResult> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }

    impl Retirement for StoredReach {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::frozen_work(budget, &self.retirement_work)
        }
    }

    impl Retirement for Arc<StoredReach> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            budget.work(1)?;
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }

    pub(super) struct StoredDiagnostics {
        result: Arc<crate::check::determinism::BodyDiagnostics>,
        bodies: Vec<(crate::check::types::FnId, Arc<body::StoredBody>)>,
        effects: Vec<(
            crate::check::types::FnId,
            crate::check::effect_check::FnEffects,
        )>,
        projection: components::Projection,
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
        pub(super) fn result(&self) -> &Arc<crate::check::determinism::BodyDiagnostics> {
            &self.result
        }

        pub(super) fn retained_owners(
            &self,
            budget: &dyn Budget,
            counts: &mut super::RetainedSemanticOwners,
        ) -> Result<(), CompilerError> {
            super::count_owner(budget, &mut counts.determinism_results)?;
            super::count_owner(budget, &mut counts.determinism_retirement_bills)?;
            self.projection.retained_owners(budget, counts)?;
            for (_, body) in &self.bodies {
                body.retained_owners(budget, counts)?;
            }
            Ok(())
        }

        #[expect(clippy::too_many_arguments)]
        pub(super) fn prepare(
            budget: &dyn Budget,
            world: &World,
            catalog: &outline::Catalog,
            coordinates: &components::Coordinates,
            bindings: &rebind::Bindings,
            module: usize,
            key: &Arc<identity::Identity>,
            span: crate::span::Span,
            result: crate::check::determinism::BodyDiagnostics,
            bodies: Vec<(crate::check::types::FnId, Arc<body::StoredBody>)>,
            effects: Vec<(
                crate::check::types::FnId,
                crate::check::effect_check::FnEffects,
            )>,
        ) -> Result<(crate::check::determinism::BodyDiagnostics, Arc<Self>), CompilerError>
        {
            let collector = components::BindingCollector::new(budget)?;
            let observer = |value| collector.observe(budget, value);
            let rebinding = rebind::Rebinding {
                budget,
                bindings,
                module,
                observer: Some(&observer),
            };
            let assembly = result.rebound(&rebinding)?;
            for (_, summary) in &effects {
                let copied = summary.rebound(&rebinding)?;
                retire::finish(budget, copied, Ok(()))?;
            }
            let projection = collector.finish(budget, world, catalog, coordinates, key, span)?;
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let result = RetirementPermit::new(budget, 2)?
                .create(|| Arc::new(result))
                .into_inner();
            let retirement_work = retire::prepare_frozen_work(
                budget,
                [&result as &dyn Retirement, &bodies, &effects, &projection],
            )?;
            budget.nodes(2)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            let record = RetirementPermit::new(budget, 1)?;
            let handle = RetirementPermit::new(budget, 2)?;
            let stored = record
                .create(|| Self {
                    result,
                    bodies,
                    effects,
                    projection,
                    module,
                    retirement_work,
                })
                .into_inner();
            budget.poll()?;
            Ok((assembly, handle.create(|| Arc::new(stored)).into_inner()))
        }
        pub(super) fn share(
            budget: &dyn Budget,
            value: &Arc<Self>,
        ) -> Result<Arc<Self>, CompilerError> {
            budget.nodes(1)?;
            budget.storage(LOGICAL_SLOT_BYTES)?;
            Ok(RetirementPermit::new(budget, 2)?
                .create(|| Arc::clone(value))
                .into_inner())
        }
    }
    impl Retirement for Arc<crate::check::determinism::BodyDiagnostics> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
        }
    }
    impl Retirement for StoredDiagnostics {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            retire::frozen_work(budget, &self.retirement_work)
        }
    }

    impl Retirement for Arc<StoredDiagnostics> {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            budget.work(1)?;
            retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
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
        fn shape_key(&self, shape: usize) -> &Arc<identity::Identity> {
            if shape < self.world.structs.len() {
                &self.catalog.keys.structs[shape]
            } else {
                &self.catalog.keys.enums[shape - self.world.structs.len()]
            }
        }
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
                .map(|stored| {
                    budget.nodes(1)?;
                    budget.storage(LOGICAL_SLOT_BYTES)?;
                    Ok(RetirementPermit::new(budget, 2)?
                        .create(|| Arc::clone(stored))
                        .into_inner())
                })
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
        fn diagnostic_key(&self, definition: linear::Definition) -> &Arc<identity::Identity> {
            match definition {
                linear::Definition::Function(id) => &self.catalog.keys.functions[id.0 as usize],
                linear::Definition::Test(index) => &self.catalog.keys.tests[index],
            }
        }
        pub(in crate::check) fn diagnostics_execute(&self) {
            self.counters
                .determinism_executions
                .fetch_add(1, Ordering::Relaxed);
        }
        pub(in crate::check) fn diagnostics_load(
            &mut self,
            budget: &dyn Budget,
            definition: linear::Definition,
            effects: &crate::check::effect_check::EffectAnalysis,
            reaches: impl Fn(crate::check::types::FnId) -> bool,
        ) -> Result<Option<crate::check::determinism::BodyDiagnostics>, CompilerError> {
            let key = self.diagnostic_key(definition);
            let position = self
                .current
                .find_position(budget, key)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let Some(previous) = self.previous else {
                return Ok(None);
            };
            let Some(index) = previous.find_position(budget, key)? else {
                return Ok(None);
            };
            let old = &previous.bodies[index];
            let current = &self.current.bodies[position];
            if !Arc::ptr_eq(&old.result, &current.result) {
                return Ok(None);
            }
            match (&old.linearity, &current.linearity) {
                (Some(old), Some(current)) if Arc::ptr_eq(old, current) => {}
                _ => return Ok(None),
            }
            let Some(stored) = &old.determinism else {
                return Ok(None);
            };
            let Some(bindings) = stored.projection.resolve_bindings(
                budget,
                self.world,
                self.catalog,
                self.coordinates,
                self.bindings,
            )?
            else {
                return Ok(None);
            };
            let rebind = rebind::Rebinding {
                budget,
                bindings: &bindings,
                module: stored.module,
                observer: None,
            };
            let outcome = (|| {
                for (id, owner) in &stored.bodies {
                    budget.work(1)?;
                    let id = rebind.function_id(*id)?;
                    let key = &self.catalog.keys.functions[id.0 as usize];
                    let Some(index) = self.current.find_position(budget, key)? else {
                        return Ok(None);
                    };
                    if !Arc::ptr_eq(owner, &self.current.bodies[index].result) {
                        return Ok(None);
                    }
                }
                for (id, summary) in &stored.effects {
                    budget.work(1)?;
                    let id = rebind.function_id(*id)?;
                    let summary = summary.rebound(&rebind)?;
                    let same = summary.equal_for(
                        &crate::check::types::materialize::Controlled(budget),
                        &effects.fns[id.0 as usize],
                    );
                    let same = retire::finish(budget, summary, same)?;
                    if !same {
                        return Ok(None);
                    }
                }
                for (ids, expected) in [
                    (&stored.result.reads.reach_true, true),
                    (&stored.result.reads.reach_false, false),
                ] {
                    for id in ids {
                        budget.work(1)?;
                        if reaches(rebind.function_id(*id)?) != expected {
                            return Ok(None);
                        }
                    }
                }
                Ok(Some(stored.result.rebound(&rebind)?))
            })();
            let result = match outcome {
                Ok(result) => {
                    retire::finish(budget, bindings, Ok(()))?;
                    result
                }
                Err(error) => return Err(retire::reject_owner(budget, bindings, error)),
            };
            if result.is_some() {
                self.current.bodies[position].determinism =
                    Some(StoredDiagnostics::share(budget, stored)?);
                self.counters
                    .determinism_reuses
                    .fetch_add(1, Ordering::Relaxed);
            }
            Ok(result)
        }
        pub(in crate::check) fn diagnostics_store(
            &mut self,
            budget: &dyn Budget,
            definition: linear::Definition,
            summaries: &crate::check::effect_check::EffectAnalysis,
            result: crate::check::determinism::BodyDiagnostics,
        ) -> Result<crate::check::determinism::BodyDiagnostics, CompilerError> {
            let key = self.diagnostic_key(definition);
            let position = self
                .current
                .find_position(budget, key)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let module = match definition {
                linear::Definition::Function(id) => self.world.fn_info(id).module,
                linear::Definition::Test(index) => self.world.tests[index].module,
            };
            let mut bodies = retire::admit(budget, 1, Vec::new)?;
            reserve_vec(budget, &mut bodies, &mut 0, result.reads.bodies.len())?;
            for id in &result.reads.bodies {
                budget.work(1)?;
                budget.nodes(1)?;
                let owner = RetirementPermit::new(budget, 2)?;
                let key = &self.catalog.keys.functions[id.0 as usize];
                let index = self
                    .current
                    .find_position(budget, key)?
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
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
            let (assembly, stored) = StoredDiagnostics::prepare(
                budget,
                self.world,
                self.catalog,
                self.coordinates,
                self.bindings,
                module.0 as usize,
                key,
                self.current.bodies[position].span,
                result,
                bodies,
                effects,
            )?;
            self.current.bodies[position].determinism = Some(stored);
            Ok(assembly)
        }

        pub(in crate::check) fn body(
            &mut self,
            budget: &dyn Budget,
            definition: linear::Definition,
            check: impl FnOnce() -> Result<crate::check::determinism::ReachResult, CompilerError>,
        ) -> Result<crate::check::determinism::ReachResult, CompilerError> {
            let (key, module) = match definition {
                linear::Definition::Function(id) => (
                    &self.catalog.keys.functions[id.0 as usize],
                    self.world.fns[id.0 as usize].module,
                ),
                linear::Definition::Test(index) => (
                    &self.catalog.keys.tests[index],
                    self.world.tests[index].module,
                ),
            };
            let position = self
                .current
                .find_position(budget, key)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let entry = &self.current.bodies[position];
            if let Some(previous) = self.previous
                && let Some(index) = previous.find_position(budget, key)?
                && Arc::ptr_eq(&entry.result, &previous.bodies[index].result)
                && let Some(stored) = &previous.bodies[index].reach
                && let Some(bindings) = stored.projection.resolve_bindings(
                    budget,
                    self.world,
                    self.catalog,
                    self.coordinates,
                    self.bindings,
                )?
            {
                let rebinding = rebind::Rebinding {
                    budget,
                    bindings: &bindings,
                    module: stored.module,
                    observer: None,
                };
                let copied = stored.result.rebound(&rebinding);
                let assembly = match copied {
                    Ok(assembly) => {
                        retire::finish(budget, bindings, Ok(()))?;
                        assembly
                    }
                    Err(error) => return Err(retire::reject_owner(budget, bindings, error)),
                };
                let shared = StoredReach::share(budget, stored)?;
                self.current.bodies[position].reach = Some(shared);
                self.counters.reach_reuses.fetch_add(1, Ordering::Relaxed);
                return Ok(assembly);
            }
            self.counters
                .reach_executions
                .fetch_add(1, Ordering::Relaxed);
            let result = check()?;
            let (assembly, stored) = StoredReach::prepare(
                budget,
                self.world,
                self.catalog,
                self.coordinates,
                self.bindings,
                module.0 as usize,
                key,
                entry.span,
                result,
            )?;
            self.current.bodies[position].reach = Some(stored);
            Ok(assembly)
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
            definition: linear::Definition,
            check: impl FnOnce() -> Result<linear::AnalysisResult, CompilerError>,
        ) -> Result<linear::AnalysisResult, CompilerError> {
            let (key, module) = match definition {
                linear::Definition::Function(id) => (
                    &self.catalog.keys.functions[id.0 as usize],
                    self.world.fns[id.0 as usize].module,
                ),
                linear::Definition::Test(index) => (
                    &self.catalog.keys.tests[index],
                    self.world.tests[index].module,
                ),
            };
            let position = self
                .current
                .find_position(budget, key)?
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let entry = &self.current.bodies[position];
            if let Some(previous) = self.previous
                && let Some(index) = previous.find_position(budget, key)?
                && Arc::ptr_eq(&entry.result, &previous.bodies[index].result)
                && let Some(stored) = &previous.bodies[index].linearity
                && let Some(bindings) = stored.projection.resolve_bindings(
                    budget,
                    self.world,
                    self.catalog,
                    self.coordinates,
                    self.bindings,
                )?
            {
                let rebinding = rebind::Rebinding {
                    budget,
                    bindings: &bindings,
                    module: stored.module,
                    observer: None,
                };
                let copied = stored.result.rebound(&rebinding);
                let assembly = match copied {
                    Ok(assembly) => {
                        retire::finish(budget, bindings, Ok(()))?;
                        assembly
                    }
                    Err(error) => return Err(retire::reject_owner(budget, bindings, error)),
                };
                let shared = StoredLinear::share(budget, stored)?;
                self.current.bodies[position].linearity = Some(shared);
                self.counters
                    .linearity_reuses
                    .fetch_add(1, Ordering::Relaxed);
                return Ok(assembly);
            }
            self.counters
                .linearity_executions
                .fetch_add(1, Ordering::Relaxed);
            let result = check()?;
            let (assembly, stored) = StoredLinear::prepare(
                budget,
                self.world,
                self.catalog,
                self.coordinates,
                self.bindings,
                module.0 as usize,
                key,
                entry.span,
                result,
            )?;
            self.current.bodies[position].linearity = Some(stored);
            Ok(assembly)
        }
    }
}

#[cfg(test)]
mod authority_transition_headers {
    use crate::api::Session;
    use crate::compiler_control::{CompilerProfile, CompilerRequest};
    #[test]
    fn source_header_is_independent_of_channel_body_exercise() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = Session::from_buffer_with_request(
            &request,
            "main.wzi",
            "pub fn answer(ch: Channel<Int>) -> Int? { None }\n",
        )
        .unwrap();
        request.try_publish().unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        let before = session
            .checked
            .authority_headers(request.control(), &session.modules)
            .unwrap();
        let after = Session::from_buffer_with_request(
            &request,
            "main.wzi",
            "pub fn answer(ch: Channel<Int>) -> Int? { ch.receive() }\n",
        )
        .unwrap();
        let headers = after
            .checked
            .authority_headers(request.control(), &after.modules)
            .unwrap();
        for (old, new) in before.records.iter().zip(&headers.records) {
            assert!(
                old.key.same(request.control(), &new.key).unwrap(),
                "key {}:{}",
                old.key.module,
                old.key.name
            );
            assert!(
                old.outline.same(request.control(), &new.outline).unwrap(),
                "{}:{}\nbefore: {}\nafter: {}",
                old.key.module,
                old.key.name,
                old.outline.describe(),
                new.outline.describe()
            );
        }

        headers.retire(request.control()).unwrap();
        before.retire(request.control()).unwrap();
    }
}

#[cfg(test)]
mod tests;
