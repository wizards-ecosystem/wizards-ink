pub(super) mod projection;

pub(in crate::check) use projection::{BindingContext, BodySite, Projection};

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use crate::check::transaction::retire::{self, Retirement};
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    RetirementPermit, reserve_map, reserve_next, reserve_vec,
};
use wizir::ids::{ExprId, PatId};
use wizir::language::std_modules;
use wizir::span::Span;

use super::identity::{DefinitionKeys, Identity, SourceModule};

type OwnerBuckets = HashMap<u64, (Vec<(usize, usize)>, u64)>;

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
    pub(super) fn expression(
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

    pub(super) fn pattern(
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

    fn owner_at(&self, budget: &dyn Budget, span: Span) -> Result<usize, CompilerError> {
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

    fn index_nodes(
        &mut self,
        budget: &dyn Budget,
        ast: &crate::ast::Module,
    ) -> Result<(), CompilerError> {
        budget.sort(
            u64::try_from(self.owners.len()).map_err(|_| budget.overflow_error())?,
            0,
        )?;
        self.owners[1..].sort_by_key(|owner| (owner.span.start, owner.span.end));
        for pair in self.owners[1..].windows(2) {
            budget.work(1)?;
            if pair[0].span.end > pair[1].span.start {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        }
        let (expressions, expression_ids) = self.collect_nodes(
            budget,
            ast.exprs
                .iter()
                .enumerate()
                .map(|(index, expr)| (ExprId(index as u32), expr.span)),
        )?;
        let (patterns, pattern_ids) = self.collect_nodes(
            budget,
            ast.pats
                .iter()
                .enumerate()
                .map(|(index, pat)| (PatId(index as u32), pat.span)),
        )?;
        retire::finish(
            budget,
            std::mem::replace(&mut self.expressions, expressions),
            Ok(()),
        )?;
        retire::finish(
            budget,
            std::mem::replace(&mut self.expression_ids, expression_ids),
            Ok(()),
        )?;
        retire::finish(
            budget,
            std::mem::replace(&mut self.patterns, patterns),
            Ok(()),
        )?;
        retire::finish(
            budget,
            std::mem::replace(&mut self.pattern_ids, pattern_ids),
            Ok(()),
        )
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
                let ordinal = next_ordinal(budget, &mut counts, group)?;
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
    owners: OwnerBuckets,
}

impl CoordinateData {
    pub(super) fn same_allocation(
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
    pub(super) fn weak_data(
        &self,
        budget: &dyn Budget,
    ) -> Result<Weak<CoordinateData>, CompilerError> {
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let owner = RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        Ok(owner.create(|| Arc::downgrade(&self.data)).into_inner())
    }

    pub(in crate::check) fn new_in(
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
        let mut modules = Self::empty_modules(budget, keys, sources)?;
        Self::add_owners(budget, world, keys, sources, &mut modules)?;
        for (index, module) in modules.iter_mut().enumerate() {
            module.index_nodes(budget, sources[index].ast)?;
        }
        Self::index_owners(budget, &modules, &mut owners, &mut owner_capacity)?;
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

    pub(super) fn find_shared_owner(
        &self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
    ) -> Result<Option<(usize, usize)>, CompilerError> {
        self.mappings
            .resolve(budget, key, || self.find_owner(budget, key))
    }

    pub(super) fn find_owner(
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

    fn empty_modules(
        budget: &dyn Budget,
        keys: &DefinitionKeys,
        sources: &[SourceModule<'_>],
    ) -> Result<Vec<ModuleCoordinates>, CompilerError> {
        let mut modules = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        reserve_vec(budget, &mut modules, &mut capacity, sources.len())?;
        for (index, source) in sources.iter().enumerate() {
            budget.work(1)?;
            modules.push(ModuleCoordinates::new(
                budget,
                &keys.modules[std_modules() + index],
                source.text.len(),
            )?);
        }
        Ok(modules)
    }

    fn add_owners(
        budget: &dyn Budget,
        world: &World,
        keys: &DefinitionKeys,
        sources: &[SourceModule<'_>],
        modules: &mut [ModuleCoordinates],
    ) -> Result<(), CompilerError> {
        let generated = |module: wizir::ids::ModuleId, expr| {
            (module.0 as usize)
                .checked_sub(std_modules())
                .and_then(|index| sources.get(index))
                .is_some_and(|source| source.ast.is_generated_expr(expr))
        };
        let mut add = |module: wizir::ids::ModuleId, key, span| {
            budget.work(1)?;
            if let Some(index) = (module.0 as usize).checked_sub(std_modules()) {
                budget.lookup(1)?;
                modules[index].add_owner(budget, key, span)?;
            }
            Ok::<_, CompilerError>(())
        };
        // A generated item has no source of its own: its nodes belong to its declaration.
        for (index, info) in world.fns.iter().enumerate() {
            if generated(info.module, info.body) {
                continue;
            }
            add(info.module, &keys.functions[index], info.span)?;
        }
        for (index, info) in world.consts.iter().enumerate() {
            if generated(info.module, info.value) {
                continue;
            }
            add(info.module, &keys.constants[index], info.span)?;
        }
        for (index, info) in world.tests.iter().enumerate() {
            add(info.module, &keys.tests[index], info.span)?;
        }
        for (index, info) in world.structs.iter().enumerate() {
            if info.generated {
                continue;
            }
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
        Ok(())
    }

    fn index_owners(
        budget: &dyn Budget,
        modules: &[ModuleCoordinates],
        owners: &mut OwnerBuckets,
        owner_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        for (module_index, module) in modules.iter().enumerate() {
            for (owner_index, owner) in module.owners.iter().enumerate() {
                let fingerprint = owner.key.fingerprint;
                budget.lookup(8)?;
                if !owners.contains_key(&fingerprint) {
                    let needed = owners
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    reserve_map(budget, owners, owner_capacity, needed)?;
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
                reserve_next(budget, positions, capacity)?;
                budget.nodes(1)?;
                positions.push(retire::admit(budget, 3, || (module_index, owner_index))?);
            }
        }
        Ok(())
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

fn next_ordinal(
    budget: &dyn Budget,
    counts: &mut HashMap<Group, u32>,
    group: Group,
) -> Result<u32, CompilerError> {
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
    Ok(ordinal)
}
