use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Arc, Weak};

use crate::ast::{ExprId, PatId};
use crate::check::definitions::identity::{DefinitionKeys, Identity, Kind};
use crate::check::definitions::outline::Catalog;
use crate::check::definitions::rebind::{
    BindingUse, Bindings, FunctionBinding, ModuleBinding, Rebinding, SpanBinding,
};
use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::{ConformanceId, ConstId, EnumId, FnId, InterfaceId, StructId};
use crate::check::world::{STD_MODULES, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, RetirementPermit, reserve_map, reserve_set, reserve_vec,
};
use crate::span::Span;

use super::{CoordinateData, Coordinates, Node};

enum Projected {
    Definition {
        kind: Kind,
        old: u32,
        source_module: usize,
        key: Arc<Identity>,
    },
    Expression {
        module: usize,
        old: ExprId,
        owner: Arc<Identity>,
        span: Span,
        ordinal: u32,
    },
    Pattern {
        module: usize,
        old: PatId,
        owner: Arc<Identity>,
        span: Span,
        ordinal: u32,
    },
    Span {
        module: usize,
        source: Span,
        owner: Arc<Identity>,
    },
}

impl Retirement for Projected {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        match self {
            Self::Definition { key, .. } => retire::record(budget, [key]),
            Self::Expression { owner, .. }
            | Self::Pattern { owner, .. }
            | Self::Span { owner, .. } => retire::record(budget, [owner]),
        }
    }
}

pub(in crate::check) struct Projection {
    uses: Vec<Projected>,
    world: Option<Weak<World>>,
    coordinates: Weak<CoordinateData>,
}

impl Projection {
    pub(in crate::check::definitions) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut crate::check::RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        crate::check::definitions::count_owner(budget, &mut counts.projections)?;
        budget.work(1)?;
        budget.poll()?;
        if self.world.is_some() {
            crate::check::definitions::count_owner(budget, &mut counts.projection_world_anchors)?;
        }
        crate::check::definitions::count_owner(budget, &mut counts.projection_coordinate_anchors)
    }

    pub(in crate::check) fn identity_bindings(
        budget: &dyn Budget,
        world: &World,
        coordinates: &Coordinates,
    ) -> Result<Bindings, CompilerError> {
        let mut bindings = Bindings::new(budget)?;
        let mut capacity = [0_u64; 8];
        for (index, info) in world.fns.iter().enumerate() {
            let id = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            let value = Self::scalar(
                budget,
                FunctionBinding {
                    id: FnId(id),
                    source_module: info.module.0 as usize,
                },
            )?;
            Self::insert(budget, &mut bindings.functions, &mut capacity[1], id, value)?;
        }
        for index in 0..world.consts.len() {
            let id = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            Self::insert(
                budget,
                &mut bindings.constants,
                &mut capacity[2],
                id,
                Self::scalar(budget, ConstId(id))?,
            )?;
        }
        for index in 0..world.structs.len() {
            let id = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            Self::insert(
                budget,
                &mut bindings.structs,
                &mut capacity[3],
                id,
                Self::scalar(budget, StructId(id))?,
            )?;
        }
        for index in 0..world.enums.len() {
            let id = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            Self::insert(
                budget,
                &mut bindings.enums,
                &mut capacity[4],
                id,
                Self::scalar(budget, EnumId(id))?,
            )?;
        }
        for index in 0..world.interfaces.len() {
            let id = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            Self::insert(
                budget,
                &mut bindings.interfaces,
                &mut capacity[5],
                id,
                Self::scalar(budget, InterfaceId(id))?,
            )?;
        }
        for index in 0..world.conformances.len() {
            let id = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            Self::insert(
                budget,
                &mut bindings.conformances,
                &mut capacity[6],
                id,
                Self::scalar(budget, ConformanceId(id))?,
            )?;
        }
        for id in world.effects.all() {
            Self::insert(
                budget,
                &mut bindings.effects,
                &mut capacity[7],
                id.0,
                Self::scalar(budget, id)?,
            )?;
        }
        for (index, module_coordinates) in coordinates.modules.iter().enumerate() {
            let module = Self::module(
                budget,
                &mut bindings,
                &mut capacity[0],
                STD_MODULES + index,
                STD_MODULES + index,
            )?;
            budget.work(1)?;
            module.identity = Some((
                module_coordinates.expressions.len(),
                module_coordinates.patterns.len(),
                module_coordinates.owners[0].span,
            ));
        }
        budget.poll()?;
        Ok(bindings)
    }

    pub(in crate::check::definitions) fn resolve_bindings<'current_identity>(
        &self,
        budget: &dyn Budget,
        world: &World,
        catalog: &Catalog,
        coordinates: &Coordinates,
        current_identity: &'current_identity Bindings,
    ) -> Result<Option<ProjectionBindings<'current_identity>>, CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        if catalog.same_namespace(budget, world, self.world.as_ref())?
            && coordinates.same_data(budget, &self.coordinates)?
        {
            budget.poll()?;
            return Ok(Some(
                owner
                    .create(|| ProjectionBindings::Borrowed(current_identity))
                    .into_inner(),
            ));
        }
        let Some(bindings) = self.bindings(budget, catalog, coordinates)? else {
            budget.poll()?;
            return Ok(None);
        };
        budget.nodes(1)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let payload = RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        let bindings = payload.create(|| Box::new(bindings)).into_inner();
        Ok(Some(
            owner
                .create(|| ProjectionBindings::Owned(bindings))
                .into_inner(),
        ))
    }

    pub(in crate::check::definitions) fn bindings(
        &self,
        budget: &dyn Budget,
        catalog: &Catalog,
        coordinates: &Coordinates,
    ) -> Result<Option<Bindings>, CompilerError> {
        let mut bindings = Bindings::new(budget)?;
        let mut binder = Binder {
            budget,
            catalog,
            coordinates,
            bindings: &mut bindings,
            capacity: [0_u64; 8],
        };
        let outcome = (|| {
            for value in &self.uses {
                budget.work(1)?;
                budget.poll()?;
                if !binder.bind(value)? {
                    return Ok(false);
                }
            }
            for module in binder.bindings.modules.values_mut() {
                budget.sort(
                    u64::try_from(module.spans.len()).map_err(|_| budget.overflow_error())?,
                    0,
                )?;
                module
                    .spans
                    .sort_by_key(|binding| (binding.source.start, binding.source.end));
            }
            Ok(true)
        })();
        match outcome {
            Ok(true) => Ok(Some(bindings)),
            Ok(false) => {
                retire::finish(budget, bindings, Ok(()))?;
                Ok(None)
            }
            Err(error) => Err(retire::reject_owner(budget, bindings, error)),
        }
    }

    pub(in crate::check::definitions) fn same_coordinates(
        &self,
        budget: &dyn Budget,
        coordinates: &Coordinates,
    ) -> Result<bool, CompilerError> {
        coordinates.same_data(budget, &self.coordinates)
    }

    pub(in crate::check::definitions) fn key_count(&self) -> usize {
        self.uses.len()
    }

    pub(in crate::check) fn keys(&self) -> impl Iterator<Item = &Arc<Identity>> {
        self.uses.iter().map(|value| match value {
            Projected::Definition { key, .. } => key,
            Projected::Expression { owner, .. }
            | Projected::Pattern { owner, .. }
            | Projected::Span { owner, .. } => owner,
        })
    }

    fn scalar<T>(budget: &dyn Budget, value: T) -> Result<T, CompilerError> {
        budget.nodes(1)?;
        retire::admit(budget, 1, || value)
    }

    fn module<'bindings>(
        budget: &dyn Budget,
        bindings: &'bindings mut Bindings,
        capacity: &mut u64,
        module: usize,
        target: usize,
    ) -> Result<&'bindings mut ModuleBinding, CompilerError> {
        budget.lookup(8)?;
        if !bindings.modules.contains_key(&module) {
            let value = ModuleBinding::new(budget, target)?;
            Self::insert(budget, &mut bindings.modules, capacity, module, value)?;
        }
        budget.lookup(8)?;
        if bindings.modules[&module].target != target {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        Ok(bindings
            .modules
            .get_mut(&module)
            .expect("admitted result module binding"))
    }

    fn insert<K: Copy + Eq + Hash + Retirement, V>(
        budget: &dyn Budget,
        map: &mut HashMap<K, V>,
        capacity: &mut u64,
        key: K,
        value: V,
    ) -> Result<(), CompilerError> {
        budget.lookup(std::mem::size_of::<K>() as u64)?;
        if map.contains_key(&key) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let needed = map
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(budget, map, capacity, needed)?;
        let key_work = key.retirement_work_in(budget)?;
        budget.nodes(1)?;
        let (key, value) = RetirementPermit::new(budget, 1 + key_work)?
            .create(|| (key, value))
            .into_inner();
        map.insert(key, value);
        Ok(())
    }
}

impl Retirement for Projection {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.uses as &dyn Retirement,
                &self.world,
                &self.coordinates,
            ],
        )
    }
}

pub(in crate::check::definitions) enum ProjectionBindings<'bindings> {
    Borrowed(&'bindings Bindings),
    Owned(Box<Bindings>),
}

impl std::ops::Deref for ProjectionBindings<'_> {
    type Target = Bindings;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(bindings) => bindings,
            Self::Owned(bindings) => bindings,
        }
    }
}

impl Retirement for ProjectionBindings<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        match self {
            Self::Borrowed(_) => retire::record(budget, []),
            Self::Owned(bindings) => {
                budget.work(1)?;
                let work = retire::record(budget, [bindings.as_ref()])?;
                retire::add(budget, 1, work)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::check) struct BindingContext<'context> {
    pub(in crate::check) world: &'context World,
    pub(in crate::check) catalog: &'context Catalog,
    pub(in crate::check) coordinates: &'context Coordinates,
    pub(in crate::check) bindings: &'context Bindings,
}

impl BindingContext<'_> {
    pub(in crate::check::definitions) fn rebound<T>(
        self,
        budget: &dyn Budget,
        projection: &Projection,
        module: usize,
        rebind: impl FnOnce(&Rebinding<'_>) -> Result<T, CompilerError>,
    ) -> Result<Option<T>, CompilerError> {
        let Some(bindings) = projection.resolve_bindings(
            budget,
            self.world,
            self.catalog,
            self.coordinates,
            self.bindings,
        )?
        else {
            return Ok(None);
        };
        let rebinding = Rebinding {
            budget,
            bindings: &bindings,
            module,
            observer: None,
        };
        match rebind(&rebinding) {
            Ok(value) => {
                retire::finish(budget, bindings, Ok(()))?;
                Ok(Some(value))
            }
            Err(error) => Err(retire::reject_owner(budget, bindings, error)),
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::check) struct BodySite<'site> {
    pub(in crate::check) context: BindingContext<'site>,
    pub(in crate::check) module: usize,
    pub(in crate::check) key: &'site Arc<Identity>,
    pub(in crate::check) span: Span,
}

impl BodySite<'_> {
    pub(in crate::check::definitions) fn observed<T>(
        self,
        budget: &dyn Budget,
        rebind: impl FnOnce(&Rebinding<'_>) -> Result<T, CompilerError>,
    ) -> Result<(T, Projection), CompilerError> {
        let collector = BindingCollector::new(budget)?;
        let observer = |value| collector.observe(budget, value);
        let rebinding = Rebinding {
            budget,
            bindings: self.context.bindings,
            module: self.module,
            observer: Some(&observer),
        };
        let value = rebind(&rebinding)?;
        let projection = collector.finish(
            budget,
            self.context.world,
            self.context.catalog,
            self.context.coordinates,
            self.key,
            self.span,
        )?;
        Ok((value, projection))
    }
}

struct Projector<'projection> {
    budget: &'projection dyn Budget,
    world: &'projection World,
    keys: &'projection DefinitionKeys,
    coordinates: &'projection Coordinates,
    body_key: &'projection Arc<Identity>,
    body_span: Span,
}

impl Projector<'_> {
    fn project(&self, value: BindingUse) -> Result<Projected, CompilerError> {
        let budget = self.budget;
        budget.nodes(1)?;
        let record = RetirementPermit::new(budget, 1)?;
        match value {
            BindingUse::Definition(kind, old) => self.definition(record, kind, old),
            BindingUse::Expr(module, old) => {
                let (owner, node) =
                    BindingCollector::node(budget, self.coordinates, module, old.0, false)?;
                Ok(record
                    .create(|| Projected::Expression {
                        module,
                        old,
                        owner,
                        span: node.span,
                        ordinal: node.ordinal,
                    })
                    .into_inner())
            }
            BindingUse::Pat(module, old) => {
                let (owner, node) =
                    BindingCollector::node(budget, self.coordinates, module, old.0, true)?;
                Ok(record
                    .create(|| Projected::Pattern {
                        module,
                        old,
                        owner,
                        span: node.span,
                        ordinal: node.ordinal,
                    })
                    .into_inner())
            }
            BindingUse::Span(module, span) => self.span(record, module, span),
        }
    }

    fn definition(
        &self,
        record: RetirementPermit,
        kind: Kind,
        old: u32,
    ) -> Result<Projected, CompilerError> {
        let budget = self.budget;
        let keys = self.keys;
        budget.lookup(1)?;
        let values = match kind {
            Kind::Module => &keys.modules,
            Kind::Function => &keys.functions,
            Kind::Constant => &keys.constants,
            Kind::Test => &keys.tests,
            Kind::Struct => &keys.structs,
            Kind::Enum => &keys.enums,
            Kind::Interface => &keys.interfaces,
            Kind::Conformance => &keys.conformances,
            Kind::Effect => &keys.effects,
        };
        let key = values
            .get(old as usize)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let source_module = if kind == Kind::Function {
            budget.lookup(1)?;
            self.world.fns[old as usize].module.0 as usize
        } else {
            0
        };
        let key = Identity::share(budget, key)?;
        Ok(record
            .create(|| Projected::Definition {
                kind,
                old,
                source_module,
                key,
            })
            .into_inner())
    }

    fn span(
        &self,
        record: RetirementPermit,
        module: usize,
        span: Span,
    ) -> Result<Projected, CompilerError> {
        let budget = self.budget;
        let index = module
            .checked_sub(STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(1)?;
        let module_coordinates = self
            .coordinates
            .modules
            .get(index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let (key, source) = if self.body_span.start <= span.start && span.end <= self.body_span.end
        {
            (self.body_key, self.body_span)
        } else {
            let index = module_coordinates.owner_at(budget, span)?;
            let owner = &module_coordinates.owners[index];
            (&owner.key, owner.span)
        };
        let owner = Identity::share(budget, key)?;
        Ok(record
            .create(|| Projected::Span {
                module,
                source,
                owner,
            })
            .into_inner())
    }
}

struct Binder<'binder> {
    budget: &'binder dyn Budget,
    catalog: &'binder Catalog,
    coordinates: &'binder Coordinates,
    bindings: &'binder mut Bindings,
    capacity: [u64; 8],
}

impl Binder<'_> {
    fn bind(&mut self, value: &Projected) -> Result<bool, CompilerError> {
        match value {
            Projected::Definition {
                kind,
                old,
                source_module,
                key,
            } => self.definition(*kind, *old, *source_module, key),
            Projected::Expression {
                module,
                old,
                owner,
                span,
                ordinal,
            } => self.expression(*module, *old, owner, *span, *ordinal),
            Projected::Pattern {
                module,
                old,
                owner,
                span,
                ordinal,
            } => self.pattern(*module, *old, owner, *span, *ordinal),
            Projected::Span {
                module,
                source,
                owner,
            } => self.span(*module, *source, owner),
        }
    }

    fn definition(
        &mut self,
        kind: Kind,
        old: u32,
        source_module: usize,
        key: &Arc<Identity>,
    ) -> Result<bool, CompilerError> {
        let budget = self.budget;
        let bindings = &mut *self.bindings;
        let capacity = &mut self.capacity;
        let Some(version) = self.catalog.find_shared(budget, key)? else {
            return Ok(false);
        };
        match kind {
            Kind::Function => {
                let value = Projection::scalar(
                    budget,
                    FunctionBinding {
                        id: FnId(version.index),
                        source_module,
                    },
                )?;
                Projection::insert(
                    budget,
                    &mut bindings.functions,
                    &mut capacity[1],
                    old,
                    value,
                )?;
            }
            Kind::Constant => Projection::insert(
                budget,
                &mut bindings.constants,
                &mut capacity[2],
                old,
                Projection::scalar(budget, ConstId(version.index))?,
            )?,
            Kind::Struct => Projection::insert(
                budget,
                &mut bindings.structs,
                &mut capacity[3],
                old,
                Projection::scalar(budget, StructId(version.index))?,
            )?,
            Kind::Enum => Projection::insert(
                budget,
                &mut bindings.enums,
                &mut capacity[4],
                old,
                Projection::scalar(budget, EnumId(version.index))?,
            )?,
            Kind::Interface => Projection::insert(
                budget,
                &mut bindings.interfaces,
                &mut capacity[5],
                old,
                Projection::scalar(budget, InterfaceId(version.index))?,
            )?,
            Kind::Conformance => Projection::insert(
                budget,
                &mut bindings.conformances,
                &mut capacity[6],
                old,
                Projection::scalar(budget, ConformanceId(version.index))?,
            )?,
            Kind::Effect => Projection::insert(
                budget,
                &mut bindings.effects,
                &mut capacity[7],
                old,
                Projection::scalar(budget, crate::check::effects::EffectId(version.index))?,
            )?,
            Kind::Module | Kind::Test => {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        }
        Ok(true)
    }

    fn span(
        &mut self,
        module: usize,
        source: Span,
        owner: &Arc<Identity>,
    ) -> Result<bool, CompilerError> {
        let budget = self.budget;
        let Some((target_module, target_owner)) =
            self.coordinates.find_shared_owner(budget, owner)?
        else {
            return Ok(false);
        };
        let target = self.coordinates.modules[target_module].owners[target_owner].span;
        let module = Projection::module(
            budget,
            self.bindings,
            &mut self.capacity[0],
            module,
            STD_MODULES + target_module,
        )?;
        for existing in &module.spans {
            budget.work(1)?;
            if existing.source == source {
                if existing.target != target {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
                return Ok(true);
            }
        }
        let needed = module
            .spans
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut module.spans, &mut module.span_capacity, needed)?;
        module
            .spans
            .push(Projection::scalar(budget, SpanBinding { source, target })?);
        Ok(true)
    }

    fn expression(
        &mut self,
        module: usize,
        old: ExprId,
        owner: &Arc<Identity>,
        span: Span,
        ordinal: u32,
    ) -> Result<bool, CompilerError> {
        let budget = self.budget;
        let Some((source, owner)) = self.coordinates.find_shared_owner(budget, owner)? else {
            return Ok(false);
        };
        let Some(id) = self.coordinates.modules[source].expression(budget, owner, span, ordinal)?
        else {
            return Ok(false);
        };
        let (value, module) = self.scalar_in_module(module, source, id)?;
        Projection::insert(
            budget,
            &mut module.exprs,
            &mut module.expr_capacity,
            old.0,
            value,
        )?;
        Ok(true)
    }

    fn pattern(
        &mut self,
        module: usize,
        old: PatId,
        owner: &Arc<Identity>,
        span: Span,
        ordinal: u32,
    ) -> Result<bool, CompilerError> {
        let budget = self.budget;
        let Some((source, owner)) = self.coordinates.find_shared_owner(budget, owner)? else {
            return Ok(false);
        };
        let Some(id) = self.coordinates.modules[source].pattern(budget, owner, span, ordinal)?
        else {
            return Ok(false);
        };
        let (value, module) = self.scalar_in_module(module, source, id)?;
        Projection::insert(
            budget,
            &mut module.pats,
            &mut module.pat_capacity,
            old.0,
            value,
        )?;
        Ok(true)
    }

    fn scalar_in_module<T>(
        &mut self,
        module: usize,
        source: usize,
        value: T,
    ) -> Result<(T, &mut ModuleBinding), CompilerError> {
        let budget = self.budget;
        let value = Projection::scalar(budget, value)?;
        let module = Projection::module(
            budget,
            self.bindings,
            &mut self.capacity[0],
            module,
            STD_MODULES + source,
        )?;
        Ok((value, module))
    }
}

pub(in crate::check::definitions) struct BindingCollector {
    uses: RefCell<HashSet<BindingUse>>,
    capacity: Cell<u64>,
}

impl BindingCollector {
    pub(in crate::check::definitions) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let uses = retire::admit(budget, 1, HashSet::new)?;
        Ok(owner
            .create(|| Self {
                uses: RefCell::new(uses),
                capacity: Cell::new(0),
            })
            .into_inner())
    }

    pub(in crate::check) fn observe(
        &self,
        budget: &dyn Budget,
        value: BindingUse,
    ) -> Result<(), CompilerError> {
        budget.lookup(24)?;
        budget.poll()?;
        let mut uses = self.uses.borrow_mut();
        if uses.contains(&value) {
            return Ok(());
        }
        let needed = uses
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.capacity.get();
        reserve_set(budget, &mut uses, &mut capacity, needed)?;
        self.capacity.set(capacity);
        budget.nodes(1)?;
        uses.insert(retire::admit(budget, 1, || value)?);
        Ok(())
    }

    pub(in crate::check) fn finish(
        self,
        budget: &dyn Budget,
        world: &World,
        catalog: &Catalog,
        coordinates: &Coordinates,
        body_key: &Arc<Identity>,
        body_span: Span,
    ) -> Result<Projection, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let mut ordered = self.ordered_uses(budget)?;
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let mut uses = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut uses, &mut 0, ordered.len())?;
        let projector = Projector {
            budget,
            world,
            keys: &catalog.keys,
            coordinates,
            body_key,
            body_span,
        };
        let outcome = (|| {
            for value in ordered.drain(..) {
                budget.work(1)?;
                uses.push(projector.project(value)?);
                budget.work(1)?;
            }
            Ok(())
        })();
        retire::finish(budget, ordered, outcome)?;
        let world = catalog.share_namespace(budget, world)?;
        let coordinates = coordinates.weak_data(budget)?;
        budget.poll()?;
        Ok(owner
            .create(|| Projection {
                uses,
                world,
                coordinates,
            })
            .into_inner())
    }

    fn ordered_uses(self, budget: &dyn Budget) -> Result<Vec<BindingUse>, CompilerError> {
        let mut observed = self.uses.into_inner();
        budget.nodes(1)?;
        let mut ordered = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut ordered, &mut 0, observed.len())?;
        for value in observed.drain() {
            budget.work(1)?;
            ordered.push(value);
        }
        retire::finish(budget, observed, Ok(()))?;
        budget.sort(
            u64::try_from(ordered.len()).map_err(|_| budget.overflow_error())?,
            24,
        )?;
        budget.poll()?;
        ordered.sort_unstable_by_key(|value| match value {
            BindingUse::Definition(kind, id) => (0, *kind as usize, *id, 0),
            BindingUse::Expr(module, id) => (1, *module, id.0, 0),
            BindingUse::Pat(module, id) => (2, *module, id.0, 0),
            BindingUse::Span(module, span) => (3, *module, span.start, span.end),
        });
        Ok(ordered)
    }

    fn node(
        budget: &dyn Budget,
        coordinates: &Coordinates,
        module: usize,
        id: u32,
        pattern: bool,
    ) -> Result<(Arc<Identity>, Node), CompilerError> {
        let module = module
            .checked_sub(STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(1)?;
        let coordinates = coordinates
            .modules
            .get(module)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let nodes = if pattern {
            &coordinates.patterns
        } else {
            &coordinates.expressions
        };
        budget.lookup(1)?;
        let node = *nodes
            .get(id as usize)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(1)?;
        let key = &coordinates
            .owners
            .get(node.owner)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
            .key;
        Ok((Identity::share(budget, key)?, node))
    }
}
