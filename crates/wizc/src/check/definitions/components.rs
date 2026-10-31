pub(in crate::check) use projection::{BindingCollector, Projection};

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use crate::ast::{ExprId, PatId};
use crate::check::transaction::retire::{self, Retirement};
use crate::check::world::{STD_MODULES, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_map, reserve_vec};
use crate::span::Span;

use super::identity::{DefinitionKeys, Identity, SourceModule};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Coordinate {
    owner: usize,
    start: u32,
    end: u32,
    ordinal: u32,
}

impl Retirement for Coordinate {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Group {
    owner: usize,
    start: u32,
    end: u32,
}

impl Retirement for Group {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

pub(in crate::check) struct Owner {
    pub(in crate::check) key: Arc<Identity>,
    pub(in crate::check) span: Span,
}

impl Retirement for Owner {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.key])
    }
}

#[derive(Clone, Copy)]
pub(in crate::check) struct Node {
    pub(in crate::check) owner: usize,
    pub(in crate::check) span: Span,
    pub(in crate::check) ordinal: u32,
}

impl Retirement for Node {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

pub(in crate::check) struct ModuleCoordinates {
    pub(in crate::check) owners: Vec<Owner>,
    owner_capacity: u64,
    pub(in crate::check) expressions: Vec<Node>,
    pub(in crate::check) patterns: Vec<Node>,
    expression_ids: HashMap<Coordinate, ExprId>,
    pattern_ids: HashMap<Coordinate, PatId>,
}

impl ModuleCoordinates {
    pub(in crate::check) fn owner_at(
        &self,
        budget: &dyn Budget,
        span: Span,
    ) -> Result<usize, CompilerError> {
        let (mut low, mut high) = (1, self.owners.len());
        while low < high {
            budget.lookup(8)?;
            let middle = low + (high - low) / 2;
            if self.owners[middle].span.start <= span.start {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low > 1 {
            let index = low - 1;
            if span.end <= self.owners[index].span.end {
                return Ok(index);
            }
        }
        budget.lookup(1)?;
        if span.end <= self.owners[0].span.end {
            Ok(0)
        } else {
            Err(budget.stop_error(CompilerError::Invalidated))
        }
    }

    pub(in crate::check) fn expression(
        &self,
        budget: &dyn Budget,
        owner: usize,
        span: Span,
        ordinal: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        budget.lookup(20)?;
        Ok(self
            .expression_ids
            .get(&Coordinate {
                owner,
                start: span.start,
                end: span.end,
                ordinal,
            })
            .copied())
    }

    pub(in crate::check) fn pattern(
        &self,
        budget: &dyn Budget,
        owner: usize,
        span: Span,
        ordinal: u32,
    ) -> Result<Option<PatId>, CompilerError> {
        budget.lookup(20)?;
        Ok(self
            .pattern_ids
            .get(&Coordinate {
                owner,
                start: span.start,
                end: span.end,
                ordinal,
            })
            .copied())
    }

    fn new(budget: &dyn Budget, key: &Arc<Identity>, length: usize) -> Result<Self, CompilerError> {
        budget.nodes(6)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let mut owners = retire::admit(budget, 1, Vec::new)?;
        let mut owner_capacity = 0;
        reserve_vec(budget, &mut owners, &mut owner_capacity, 1)?;
        budget.nodes(1)?;
        let length = u32::try_from(length).map_err(|_| budget.overflow_error())?;
        let key = Identity::share(budget, key)?;
        owners.push(retire::admit(budget, 1, || Owner {
            key,
            span: Span::new(0, length),
        })?);
        let expressions = retire::admit(budget, 1, Vec::new)?;
        let patterns = retire::admit(budget, 1, Vec::new)?;
        let expression_ids = retire::admit(budget, 1, HashMap::new)?;
        let pattern_ids = retire::admit(budget, 1, HashMap::new)?;
        Ok(owner
            .create(|| Self {
                owners,
                owner_capacity,
                expressions,
                patterns,
                expression_ids,
                pattern_ids,
            })
            .into_inner())
    }

    fn add_owner(
        &mut self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
        span: Span,
    ) -> Result<(), CompilerError> {
        let needed = self
            .owners
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.owners, &mut self.owner_capacity, needed)?;
        budget.nodes(1)?;
        let key = Identity::share(budget, key)?;
        self.owners
            .push(retire::admit(budget, 1, || Owner { key, span })?);
        Ok(())
    }

    fn collect_nodes<I: Copy + Retirement>(
        &self,
        budget: &dyn Budget,
        spans: impl ExactSizeIterator<Item = (I, Span)>,
    ) -> Result<(Vec<Node>, HashMap<Coordinate, I>), CompilerError> {
        budget.nodes(3)?;
        let mut nodes = retire::admit(budget, 1, Vec::new)?;
        let mut ids = retire::admit(budget, 1, HashMap::new)?;
        let mut counts = retire::admit(budget, 1, HashMap::new)?;
        let mut node_capacity = 0;
        let mut id_capacity = 0;
        let mut count_capacity = 0;
        reserve_vec(budget, &mut nodes, &mut node_capacity, spans.len())?;
        reserve_map(budget, &mut ids, &mut id_capacity, spans.len())?;
        reserve_map(budget, &mut counts, &mut count_capacity, spans.len())?;
        let outcome = (|| {
            for (id, span) in spans {
                budget.work(1)?;
                let owner = self.owner_at(budget, span)?;
                let origin = self.owners[owner].span.start;
                let relative = Span::new(span.start - origin, span.end - origin);
                let group = Group {
                    owner,
                    start: relative.start,
                    end: relative.end,
                };
                budget.lookup(16)?;
                let ordinal = counts.get(&group).copied().unwrap_or(0_u32);
                let next = ordinal
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                if ordinal == 0 {
                    budget.nodes(1)?;
                    let pair = RetirementPermit::new(budget, 3)?;
                    let (group, next) = pair.create(|| (group, next)).into_inner();
                    counts.insert(group, next);
                } else {
                    *counts.get_mut(&group).expect("existing coordinate ordinal") = next;
                }
                budget.nodes(2)?;
                nodes.push(retire::admit(budget, 1, || Node {
                    owner,
                    span: relative,
                    ordinal,
                })?);
                let retirement = id.retirement_work_in(budget)?;
                let pair = RetirementPermit::new(budget, 2 + retirement)?;
                let (coordinate, id) = pair
                    .create(|| {
                        (
                            Coordinate {
                                owner,
                                start: relative.start,
                                end: relative.end,
                                ordinal,
                            },
                            id,
                        )
                    })
                    .into_inner();
                if ids.insert(coordinate, id).is_some() {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
            budget.poll()?;
            Ok(())
        })();
        retire::finish(budget, counts, outcome)?;
        Ok((nodes, ids))
    }
}

impl Retirement for ModuleCoordinates {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.owners,
                &self.expressions,
                &self.patterns,
                &self.expression_ids,
                &self.pattern_ids,
            ],
        )
    }
}

pub(in crate::check) struct CoordinateData {
    pub(in crate::check) modules: Vec<ModuleCoordinates>,
    owners: HashMap<u64, (Vec<(usize, usize)>, u64)>,
}

impl CoordinateData {
    pub(in crate::check) fn same_allocation(
        budget: &dyn Budget,
        current: &Arc<Self>,
        captured: &Weak<Self>,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(captured.strong_count() != 0 && std::ptr::eq(captured.as_ptr(), Arc::as_ptr(current)))
    }
}

impl Retirement for CoordinateData {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.modules as &dyn Retirement, &self.owners])
    }
}

pub(in crate::check) struct Coordinates {
    data: Arc<CoordinateData>,
    mappings: super::identity::Mappings<(usize, usize)>,
}

impl Coordinates {
    pub(in crate::check) fn weak_data(
        &self,
        budget: &dyn Budget,
    ) -> Result<Weak<CoordinateData>, CompilerError> {
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let owner = RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        Ok(owner.create(|| Arc::downgrade(&self.data)).into_inner())
    }

    pub(in crate::check) fn create(
        budget: &dyn Budget,
        world: &World,
        keys: &DefinitionKeys,
        sources: &[SourceModule<'_>],
    ) -> Result<Self, CompilerError> {
        budget.nodes(3)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let mut owners = retire::admit(budget, 1, HashMap::new)?;
        let mappings = super::identity::Mappings::new(budget)?;
        let mut owner_capacity = 0;
        let mut modules = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        reserve_vec(budget, &mut modules, &mut capacity, sources.len())?;
        for (index, source) in sources.iter().enumerate() {
            budget.work(1)?;
            // Derived source follows the module's text, and the module owns it.
            let length = match &source.ast.derived {
                Some(derived) => derived.text.end as usize,
                None => source.text.len(),
            };
            modules.push(ModuleCoordinates::new(
                budget,
                &keys.modules[STD_MODULES + index],
                length,
            )?);
        }
        let outcome = (|| {
            let mut add = |module: crate::check::types::ModuleId, key, span| {
                budget.work(1)?;
                if let Some(index) = (module.0 as usize).checked_sub(STD_MODULES) {
                    budget.lookup(1)?;
                    modules[index].add_owner(budget, key, span)?;
                }
                Ok::<_, CompilerError>(())
            };
            // A derived function or codec block has no source of its own: its
            // nodes belong to the declaration it is derived from.
            for (index, info) in world.fns.iter().enumerate() {
                if world.is_derived(crate::check::types::FnId(index as u32)) {
                    continue;
                }
                add(info.module, &keys.functions[index], info.span)?;
            }
            for (index, info) in world.consts.iter().enumerate() {
                add(info.module, &keys.constants[index], info.span)?;
            }
            for (index, info) in world.tests.iter().enumerate() {
                add(info.module, &keys.tests[index], info.span)?;
            }
            for (index, info) in world.structs.iter().enumerate() {
                add(info.module, &keys.structs[index], info.span)?;
            }
            for (index, info) in world.enums.iter().enumerate() {
                add(info.module, &keys.enums[index], info.span)?;
            }
            for (index, info) in world.interfaces.iter().enumerate() {
                add(info.module, &keys.interfaces[index], info.span)?;
            }
            for (index, info) in world.conformances.iter().enumerate() {
                if info.derived {
                    continue;
                }
                add(info.module, &keys.conformances[index], info.span)?;
            }
            for (index, module) in modules.iter_mut().enumerate() {
                budget.sort(
                    u64::try_from(module.owners.len()).map_err(|_| budget.overflow_error())?,
                    0,
                )?;
                module.owners[1..].sort_by_key(|owner| (owner.span.start, owner.span.end));
                for pair in module.owners[1..].windows(2) {
                    budget.work(1)?;
                    if pair[0].span.end > pair[1].span.start {
                        return Err(budget.stop_error(CompilerError::Invalidated));
                    }
                }
                let ast = sources[index].ast;
                let (expressions, expression_ids) = module.collect_nodes(
                    budget,
                    ast.exprs
                        .iter()
                        .enumerate()
                        .map(|(index, expr)| (ExprId(index as u32), expr.span)),
                )?;
                let (patterns, pattern_ids) = module.collect_nodes(
                    budget,
                    ast.pats
                        .iter()
                        .enumerate()
                        .map(|(index, pat)| (PatId(index as u32), pat.span)),
                )?;
                retire::finish(
                    budget,
                    std::mem::replace(&mut module.expressions, expressions),
                    Ok(()),
                )?;
                retire::finish(
                    budget,
                    std::mem::replace(&mut module.expression_ids, expression_ids),
                    Ok(()),
                )?;
                retire::finish(
                    budget,
                    std::mem::replace(&mut module.patterns, patterns),
                    Ok(()),
                )?;
                retire::finish(
                    budget,
                    std::mem::replace(&mut module.pattern_ids, pattern_ids),
                    Ok(()),
                )?;
            }
            Ok(())
        })();
        outcome?;
        for (module_index, module) in modules.iter().enumerate() {
            for (owner_index, owner) in module.owners.iter().enumerate() {
                let fingerprint = owner.key.fingerprint;
                budget.lookup(8)?;
                if !owners.contains_key(&fingerprint) {
                    let needed = owners
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    reserve_map(budget, &mut owners, &mut owner_capacity, needed)?;
                    budget.nodes(3)?;
                    let pair = RetirementPermit::new(budget, 2)?;
                    let bucket = RetirementPermit::new(budget, 2)?;
                    let values = retire::admit(budget, 1, Vec::new)?;
                    let bucket = bucket.create(|| (values, 0_u64)).into_inner();
                    let (key, bucket) = pair.create(|| (fingerprint, bucket)).into_inner();
                    owners.insert(key, bucket);
                }
                budget.lookup(8)?;
                let (positions, capacity) = owners
                    .get_mut(&fingerprint)
                    .expect("admitted source owner bucket");
                let needed = positions
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_vec(budget, positions, capacity, needed)?;
                budget.nodes(1)?;
                positions.push(retire::admit(budget, 3, || (module_index, owner_index))?);
            }
        }
        budget.nodes(2)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let data_owner = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        let data = data_owner
            .create(|| CoordinateData { modules, owners })
            .into_inner();
        let data = handle.create(|| Arc::new(data)).into_inner();
        Ok(owner.create(|| Self { data, mappings }).into_inner())
    }

    pub(in crate::check) fn share_data(
        &self,
        budget: &dyn Budget,
    ) -> Result<Arc<CoordinateData>, CompilerError> {
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let owner = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(owner.create(|| Arc::clone(&self.data)).into_inner())
    }

    pub(in crate::check) fn from_data(
        budget: &dyn Budget,
        data: &Arc<CoordinateData>,
    ) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        let record = RetirementPermit::new(budget, 1)?;
        let mappings = super::identity::Mappings::new(budget)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        let data = handle.create(|| Arc::clone(data)).into_inner();
        Ok(record.create(|| Self { data, mappings }).into_inner())
    }

    pub(in crate::check) fn find_shared_owner(
        &self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
    ) -> Result<Option<(usize, usize)>, CompilerError> {
        self.mappings
            .resolve(budget, key, || self.find_owner(budget, key))
    }

    pub(in crate::check) fn find_owner(
        &self,
        budget: &dyn Budget,
        key: &Identity,
    ) -> Result<Option<(usize, usize)>, CompilerError> {
        budget.lookup(8)?;
        let Some((positions, _)) = self.owners.get(&key.fingerprint) else {
            return Ok(None);
        };
        let mut found = None;
        for &(module, index) in positions {
            budget.lookup(2)?;
            if key.same(budget, &self.modules[module].owners[index].key)? {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some((module, index));
            }
        }
        Ok(found)
    }

    fn same_data(
        &self,
        budget: &dyn Budget,
        captured: &Weak<CoordinateData>,
    ) -> Result<bool, CompilerError> {
        CoordinateData::same_allocation(budget, &self.data, captured)
    }
}

impl std::ops::Deref for Coordinates {
    type Target = CoordinateData;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl Retirement for Coordinates {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.data as &dyn Retirement, &self.mappings])
    }
}

impl Retirement for Arc<CoordinateData> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

mod projection {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};
    use std::hash::Hash;
    use std::sync::{Arc, Weak};

    use super::{CoordinateData, Coordinates, Node};
    use crate::ast::{ExprId, PatId};
    use crate::check::definitions::identity::{Identity, Kind};
    use crate::check::definitions::outline::Catalog;
    use crate::check::definitions::rebind::{
        BindingUse, Bindings, FunctionBinding, ModuleBinding, SpanBinding,
    };
    use crate::check::transaction::retire::{self, Retirement};
    use crate::check::types::{ConformanceId, ConstId, EnumId, FnId, InterfaceId, StructId};
    use crate::check::world::{STD_MODULES, World};
    use crate::compiler_control::CompilerError;
    use crate::compiler_control::materialize::{
        Budget, RetirementPermit, reserve_map, reserve_set, reserve_vec,
    };
    use crate::span::Span;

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

    pub(in crate::check) struct Projection {
        uses: Vec<Projected>,
        world: Option<Weak<World>>,
        coordinates: Weak<CoordinateData>,
    }

    pub(in crate::check) enum ProjectionBindings<'bindings> {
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

    pub(in crate::check) struct BindingCollector {
        uses: RefCell<HashSet<BindingUse>>,
        capacity: Cell<u64>,
    }

    impl BindingCollector {
        pub(in crate::check) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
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
            let keys = &catalog.keys;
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
            budget.nodes(2)?;
            let owner = RetirementPermit::new(budget, 1)?;
            let mut uses = retire::admit(budget, 1, Vec::new)?;
            reserve_vec(budget, &mut uses, &mut 0, ordered.len())?;
            let outcome = (|| {
                for value in ordered.drain(..) {
                    budget.work(1)?;
                    budget.nodes(1)?;
                    let record = RetirementPermit::new(budget, 1)?;
                    let projected = match value {
                        BindingUse::Definition(kind, old) => {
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
                                world.fns[old as usize].module.0 as usize
                            } else {
                                0
                            };
                            let key = Identity::share(budget, key)?;
                            record
                                .create(|| Projected::Definition {
                                    kind,
                                    old,
                                    source_module,
                                    key,
                                })
                                .into_inner()
                        }
                        BindingUse::Expr(module, old) => {
                            let (owner, node) =
                                Self::node(budget, coordinates, module, old.0, false)?;
                            record
                                .create(|| Projected::Expression {
                                    module,
                                    old,
                                    owner,
                                    span: node.span,
                                    ordinal: node.ordinal,
                                })
                                .into_inner()
                        }
                        BindingUse::Pat(module, old) => {
                            let (owner, node) =
                                Self::node(budget, coordinates, module, old.0, true)?;
                            record
                                .create(|| Projected::Pattern {
                                    module,
                                    old,
                                    owner,
                                    span: node.span,
                                    ordinal: node.ordinal,
                                })
                                .into_inner()
                        }
                        BindingUse::Span(module, span) => {
                            let index = module
                                .checked_sub(STD_MODULES)
                                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                            budget.lookup(1)?;
                            let module_coordinates = coordinates
                                .modules
                                .get(index)
                                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                            let (key, source) =
                                if body_span.start <= span.start && span.end <= body_span.end {
                                    (body_key, body_span)
                                } else {
                                    let index = module_coordinates.owner_at(budget, span)?;
                                    let owner = &module_coordinates.owners[index];
                                    (&owner.key, owner.span)
                                };
                            let owner = Identity::share(budget, key)?;
                            record
                                .create(|| Projected::Span {
                                    module,
                                    source,
                                    owner,
                                })
                                .into_inner()
                        }
                    };
                    uses.push(projected);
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
    }

    impl Projection {
        pub(in crate::check) fn retained_owners(
            &self,
            budget: &dyn Budget,
            counts: &mut crate::check::RetainedSemanticOwners,
        ) -> Result<(), CompilerError> {
            crate::check::definitions::count_owner(budget, &mut counts.projections)?;
            budget.work(1)?;
            budget.poll()?;
            if self.world.is_some() {
                crate::check::definitions::count_owner(
                    budget,
                    &mut counts.projection_world_anchors,
                )?;
            }
            crate::check::definitions::count_owner(
                budget,
                &mut counts.projection_coordinate_anchors,
            )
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

        pub(in crate::check) fn resolve_bindings<'current_identity>(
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

        pub(in crate::check) fn bindings(
            &self,
            budget: &dyn Budget,
            catalog: &Catalog,
            coordinates: &Coordinates,
        ) -> Result<Option<Bindings>, CompilerError> {
            let mut bindings = Bindings::new(budget)?;
            let mut capacity = [0_u64; 8];
            let outcome = (|| {
                for value in &self.uses {
                    budget.work(1)?;
                    budget.poll()?;
                    match value {
                        Projected::Definition {
                            kind,
                            old,
                            source_module,
                            key,
                        } => {
                            let Some(version) = catalog.find_shared(budget, key)? else {
                                return Ok(false);
                            };
                            match kind {
                                Kind::Function => {
                                    let value = Self::scalar(
                                        budget,
                                        FunctionBinding {
                                            id: FnId(version.index),
                                            source_module: *source_module,
                                        },
                                    )?;
                                    Self::insert(
                                        budget,
                                        &mut bindings.functions,
                                        &mut capacity[1],
                                        *old,
                                        value,
                                    )?;
                                }
                                Kind::Constant => Self::insert(
                                    budget,
                                    &mut bindings.constants,
                                    &mut capacity[2],
                                    *old,
                                    Self::scalar(budget, ConstId(version.index))?,
                                )?,
                                Kind::Struct => Self::insert(
                                    budget,
                                    &mut bindings.structs,
                                    &mut capacity[3],
                                    *old,
                                    Self::scalar(budget, StructId(version.index))?,
                                )?,
                                Kind::Enum => Self::insert(
                                    budget,
                                    &mut bindings.enums,
                                    &mut capacity[4],
                                    *old,
                                    Self::scalar(budget, EnumId(version.index))?,
                                )?,
                                Kind::Interface => Self::insert(
                                    budget,
                                    &mut bindings.interfaces,
                                    &mut capacity[5],
                                    *old,
                                    Self::scalar(budget, InterfaceId(version.index))?,
                                )?,
                                Kind::Conformance => Self::insert(
                                    budget,
                                    &mut bindings.conformances,
                                    &mut capacity[6],
                                    *old,
                                    Self::scalar(budget, ConformanceId(version.index))?,
                                )?,
                                Kind::Effect => Self::insert(
                                    budget,
                                    &mut bindings.effects,
                                    &mut capacity[7],
                                    *old,
                                    Self::scalar(
                                        budget,
                                        crate::check::effects::EffectId(version.index),
                                    )?,
                                )?,
                                Kind::Module | Kind::Test => {
                                    return Err(budget.stop_error(CompilerError::Invalidated));
                                }
                            }
                        }
                        Projected::Expression {
                            module,
                            old,
                            owner,
                            span,
                            ordinal,
                        } => {
                            let Some((source, owner)) =
                                coordinates.find_shared_owner(budget, owner)?
                            else {
                                return Ok(false);
                            };
                            let Some(id) = coordinates.modules[source]
                                .expression(budget, owner, *span, *ordinal)?
                            else {
                                return Ok(false);
                            };
                            let value = Self::scalar(budget, id)?;
                            let module = Self::module(
                                budget,
                                &mut bindings,
                                &mut capacity[0],
                                *module,
                                STD_MODULES + source,
                            )?;
                            Self::insert(
                                budget,
                                &mut module.exprs,
                                &mut module.expr_capacity,
                                old.0,
                                value,
                            )?;
                        }
                        Projected::Pattern {
                            module,
                            old,
                            owner,
                            span,
                            ordinal,
                        } => {
                            let Some((source, owner)) =
                                coordinates.find_shared_owner(budget, owner)?
                            else {
                                return Ok(false);
                            };
                            let Some(id) = coordinates.modules[source]
                                .pattern(budget, owner, *span, *ordinal)?
                            else {
                                return Ok(false);
                            };
                            let value = Self::scalar(budget, id)?;
                            let module = Self::module(
                                budget,
                                &mut bindings,
                                &mut capacity[0],
                                *module,
                                STD_MODULES + source,
                            )?;
                            Self::insert(
                                budget,
                                &mut module.pats,
                                &mut module.pat_capacity,
                                old.0,
                                value,
                            )?;
                        }
                        Projected::Span {
                            module,
                            source,
                            owner,
                        } => {
                            let Some((target_module, target_owner)) =
                                coordinates.find_shared_owner(budget, owner)?
                            else {
                                return Ok(false);
                            };
                            let target =
                                coordinates.modules[target_module].owners[target_owner].span;
                            let module = Self::module(
                                budget,
                                &mut bindings,
                                &mut capacity[0],
                                *module,
                                STD_MODULES + target_module,
                            )?;
                            let mut present = false;
                            for existing in &module.spans {
                                budget.work(1)?;
                                if existing.source == *source {
                                    if existing.target != target {
                                        return Err(budget.stop_error(CompilerError::Invalidated));
                                    }
                                    present = true;
                                    break;
                                }
                            }
                            if !present {
                                let needed = module
                                    .spans
                                    .len()
                                    .checked_add(1)
                                    .ok_or_else(|| budget.overflow_error())?;
                                reserve_vec(
                                    budget,
                                    &mut module.spans,
                                    &mut module.span_capacity,
                                    needed,
                                )?;
                                module.spans.push(Self::scalar(
                                    budget,
                                    SpanBinding {
                                        source: *source,
                                        target,
                                    },
                                )?);
                            }
                        }
                    }
                }
                for module in bindings.modules.values_mut() {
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

        pub(in crate::check) fn key_count(&self) -> usize {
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
}
