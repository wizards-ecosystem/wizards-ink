use std::collections::HashMap;

use crate::check::transaction::retire::{add, admit};
use crate::check::types::Ty;
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{reserve_map, reserve_vec};

use super::MAX_INHABITATION_POINTS;

type Result<T> = std::result::Result<T, CompilerError>;

/// Where a fixed point starts: the least from `Never`, the greatest from `Always`.
#[derive(Clone, Copy)]
pub(super) enum Seed {
    Never,
    Always,
}

/// A declaration, a struct or an enum by its index, applied to arguments that each hold a value or hold none.
type Key = (bool, u32, Vec<bool>);

const NONE: usize = usize::MAX;

/// Whether each declaration holds a value at every argument pattern the declarations apply each other at, solved in
/// rounds that each read only the values the previous round left (ADR-0227), so which patterns are asked depends on
/// the program alone. The first points are every struct and then every enum with each argument holding a value.
pub(super) struct Table {
    points: Vec<(Key, bool)>,
    point_capacity: u64,
    index: HashMap<Key, usize>,
    index_capacity: u64,
    links: Vec<Links>,
    link_capacity: u64,
    /// Each point that read a point, and the next such edge of the same point.
    edges: Vec<(usize, usize)>,
    edge_capacity: u64,
    seed: bool,
    structs: usize,
    /// Each struct's and then each enum's points so far, past the limit once one more was asked for.
    counts: Vec<usize>,
    over: bool,
}

#[derive(Clone, Copy)]
struct Links {
    first_edge: usize,
    last_reader: usize,
    queued: usize,
}

impl Table {
    pub(super) fn solve(budget: &dyn Budget, world: &World, seed: Seed) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        let mut table = admit(budget, 4, || Self {
            points: Vec::new(),
            point_capacity: 0,
            index: HashMap::new(),
            index_capacity: 0,
            links: Vec::new(),
            link_capacity: 0,
            edges: Vec::new(),
            edge_capacity: 0,
            seed: matches!(seed, Seed::Always),
            structs: world.structs.len(),
            counts: Vec::new(),
            over: false,
        })?;
        let declarations = world
            .structs
            .len()
            .checked_add(world.enums.len())
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut table.counts, &mut 0, declarations)?;
        budget.work(u64::try_from(declarations).map_err(|_| budget.overflow_error())?)?;
        table.counts.resize(declarations, 0);
        for (index, info) in world.structs.iter().enumerate() {
            let args = every_arg(budget, info.generics)?;
            table.point(budget, NONE, true, budget_index(budget, index)?, args)?;
        }
        for (index, info) in world.enums.iter().enumerate() {
            let args = every_arg(budget, info.generics)?;
            table.point(budget, NONE, false, budget_index(budget, index)?, args)?;
        }
        let (mut work, mut work_capacity) = (Vec::new(), 0);
        let (mut next, mut next_capacity) = (Vec::new(), 0);
        let (mut values, mut value_capacity) = (Vec::new(), 0);
        reserve_vec(budget, &mut work, &mut work_capacity, table.points.len())?;
        budget.work(u64::try_from(table.points.len()).map_err(|_| budget.overflow_error())?)?;
        work.extend(0..table.points.len());
        let mut round = 0_usize;
        while !work.is_empty() {
            budget.work(1)?;
            round = round
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            let added = table.points.len();
            reserve_vec(budget, &mut values, &mut value_capacity, work.len())?;
            values.clear();
            for &at in &work {
                budget.work(1)?;
                values.push(table.evaluate(budget, world, at)?);
            }
            budget.poll()?;
            if table.over {
                return Ok(table);
            }
            next.clear();
            for (&at, &value) in work.iter().zip(&values) {
                budget.work(1)?;
                if value == table.points[at].1 {
                    continue;
                }
                table.points[at].1 = value;
                let mut edge = table.links[at].first_edge;
                while edge != NONE {
                    let (reader, after) = table.edges[edge];
                    table.queue(budget, &mut next, &mut next_capacity, reader, round)?;
                    edge = after;
                }
            }
            for at in added..table.points.len() {
                table.queue(budget, &mut next, &mut next_capacity, at, round)?;
            }
            std::mem::swap(&mut work, &mut next);
            std::mem::swap(&mut work_capacity, &mut next_capacity);
        }
        Ok(table)
    }

    /// Whether the solve stopped at a declaration past the limit.
    pub(super) fn over(&self) -> bool {
        self.over
    }

    /// Every declaration that asked for more points than the limit, a struct or an enum by its index.
    pub(super) fn past_limit(&self) -> impl Iterator<Item = (bool, usize)> + '_ {
        let structs = self.structs;
        self.counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > MAX_INHABITATION_POINTS)
            .map(
                move |(declaration, _)| match declaration.checked_sub(structs) {
                    Some(index) => (false, index),
                    None => (true, declaration),
                },
            )
    }

    /// Whether the declaration holds a value when every argument does.
    pub(super) fn inhabited(&self, is_struct: bool, index: usize) -> bool {
        let at = if is_struct {
            index
        } else {
            self.structs + index
        };
        self.points[at].1
    }

    pub(super) fn prepare_drop(&self, budget: &dyn Budget) -> Result<()> {
        budget.work(4)?;
        let mut retirement = 8;
        for len in [self.counts.len(), self.links.len(), self.edges.len()] {
            let len = u64::try_from(len).map_err(|_| budget.overflow_error())?;
            retirement = add(budget, retirement, len)?;
        }
        for ((_, _, args), _) in &self.points {
            let args = u64::try_from(args.len()).map_err(|_| budget.overflow_error())?;
            retirement = add(budget, retirement, 4)?;
            retirement = add(budget, retirement, add(budget, args, args)?)?;
        }
        budget.work(retirement)
    }

    /// Puts the point on the next round's list, once.
    fn queue(
        &mut self,
        budget: &dyn Budget,
        next: &mut Vec<usize>,
        capacity: &mut u64,
        at: usize,
        round: usize,
    ) -> Result<()> {
        budget.work(1)?;
        if self.links[at].queued == round {
            return Ok(());
        }
        self.links[at].queued = round;
        let required = next
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, next, capacity, required)?;
        next.push(at);
        Ok(())
    }

    /// The point of the declaration at `args` as the previous round left it, added at the seed when no field has
    /// asked for it yet; `reader` is the point whose evaluation asks.
    fn point(
        &mut self,
        budget: &dyn Budget,
        reader: usize,
        is_struct: bool,
        index: u32,
        args: Vec<bool>,
    ) -> Result<bool> {
        let length = u64::try_from(args.len()).map_err(|_| budget.overflow_error())?;
        budget.work(add(budget, length, 2)?)?;
        let key = (is_struct, index, args);
        let at = if let Some(&at) = self.index.get(&key) {
            at
        } else {
            let declaration = if is_struct {
                index as usize
            } else {
                self.structs + index as usize
            };
            if self.counts[declaration] >= MAX_INHABITATION_POINTS {
                self.counts[declaration] = MAX_INHABITATION_POINTS + 1;
                self.over = true;
                return Ok(self.seed);
            }
            self.counts[declaration] += 1;
            let at = self.points.len();
            let required = at.checked_add(1).ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut self.points, &mut self.point_capacity, required)?;
            reserve_vec(budget, &mut self.links, &mut self.link_capacity, required)?;
            reserve_map(budget, &mut self.index, &mut self.index_capacity, required)?;
            budget.work(length)?;
            let copy = key.clone();
            self.index.insert(admit(budget, 2, || copy)?, at);
            let seed = self.seed;
            self.points.push(admit(budget, 2, || (key, seed))?);
            self.links.push(Links {
                first_edge: NONE,
                last_reader: NONE,
                queued: 0,
            });
            at
        };
        if reader != NONE && self.links[at].last_reader != reader {
            let edge = self.edges.len();
            let required = edge.checked_add(1).ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut self.edges, &mut self.edge_capacity, required)?;
            self.edges.push((reader, self.links[at].first_edge));
            self.links[at].first_edge = edge;
            self.links[at].last_reader = reader;
        }
        Ok(self.points[at].1)
    }

    /// A struct holds a value when every field does, an enum when every payload of some variant does. Every field
    /// and payload is read, so the patterns asked do not depend on the order they are read in.
    fn evaluate(&mut self, budget: &dyn Budget, world: &World, at: usize) -> Result<bool> {
        let ((is_struct, index, point), _) = &self.points[at];
        let (is_struct, index) = (*is_struct, *index as usize);
        let mut args = Vec::new();
        reserve_vec(budget, &mut args, &mut 0, point.len())?;
        budget.work(u64::try_from(point.len()).map_err(|_| budget.overflow_error())?)?;
        args.extend_from_slice(point);
        let held = if is_struct {
            let mut held = true;
            for (_, ty) in &world.structs[index].fields {
                budget.work(1)?;
                held &= self.holds(budget, at, ty, &args)?;
            }
            held
        } else {
            let mut held = false;
            for (_, payload) in &world.enums[index].variants {
                budget.work(1)?;
                let mut variant = true;
                for ty in payload {
                    budget.work(1)?;
                    variant &= self.holds(budget, at, ty, &args)?;
                }
                held |= variant;
            }
            held
        };
        budget.work(u64::try_from(args.len()).map_err(|_| budget.overflow_error())?)?;
        Ok(held)
    }

    /// Whether a value of `ty` can be built, where each type parameter holds a value as `params` says.
    fn holds(
        &mut self,
        budget: &dyn Budget,
        reader: usize,
        ty: &Ty,
        params: &[bool],
    ) -> Result<bool> {
        let mut walk = Walk::new(budget)?;
        walk.step(budget, Step::Enter(ty))?;
        while let Some(step) = walk.pending.pop() {
            budget.work(2)?;
            match step {
                Step::Enter(ty) => match ty {
                    Ty::Never => walk.value(budget, false)?,
                    Ty::Param(index) => {
                        walk.value(budget, params.get(*index as usize).copied().unwrap_or(true))?;
                    }
                    Ty::Tuple(items) => walk.schedule(budget, Step::Tuple, items)?,
                    Ty::Struct(id, args) => {
                        walk.schedule(budget, |start| Step::Apply(true, id.0, start), args)?;
                    }
                    Ty::Enum(id, args) => {
                        walk.schedule(budget, |start| Step::Apply(false, id.0, start), args)?;
                    }
                    _ => walk.value(budget, true)?,
                },
                Step::Tuple(start) => {
                    budget.work(
                        u64::try_from(walk.values.len() - start)
                            .map_err(|_| budget.overflow_error())?,
                    )?;
                    let held = walk.values[start..].iter().all(|held| *held);
                    walk.values.truncate(start);
                    walk.value(budget, held)?;
                }
                Step::Apply(is_struct, index, start) => {
                    let mut args = Vec::new();
                    reserve_vec(budget, &mut args, &mut 0, walk.values.len() - start)?;
                    budget.work(
                        u64::try_from(walk.values.len() - start)
                            .map_err(|_| budget.overflow_error())?,
                    )?;
                    args.extend_from_slice(&walk.values[start..]);
                    walk.values.truncate(start);
                    let held = self.point(budget, reader, is_struct, index, args)?;
                    walk.value(budget, held)?;
                }
            }
        }
        budget.work(3)?;
        budget.poll()?;
        assert_eq!(walk.values.len(), 1, "a type walk leaves one answer");
        Ok(walk.values[0])
    }
}

fn every_arg(budget: &dyn Budget, generics: u32) -> Result<Vec<bool>> {
    let count = usize::try_from(generics).map_err(|_| budget.overflow_error())?;
    let mut args = Vec::new();
    reserve_vec(budget, &mut args, &mut 0, count)?;
    budget.work(u64::from(generics))?;
    args.resize(count, true);
    Ok(args)
}

fn budget_index(budget: &dyn Budget, index: usize) -> Result<u32> {
    u32::try_from(index).map_err(|_| budget.overflow_error())
}

enum Step<'ty> {
    Enter(&'ty Ty),
    Tuple(usize),
    Apply(bool, u32, usize),
}

#[derive(Default)]
struct Walk<'pending> {
    pending: Vec<Step<'pending>>,
    pending_capacity: u64,
    values: Vec<bool>,
    value_capacity: u64,
}

impl<'pending> Walk<'pending> {
    fn new(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        admit(budget, 3, Self::default)
    }

    fn schedule(
        &mut self,
        budget: &dyn Budget,
        finish: impl FnOnce(usize) -> Step<'pending>,
        children: &'pending [Ty],
    ) -> Result<()> {
        let start = self.values.len();
        self.step(budget, finish(start))?;
        for child in children.iter().rev() {
            self.step(budget, Step::Enter(child))?;
        }
        Ok(())
    }

    fn step(&mut self, budget: &dyn Budget, step: Step<'pending>) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        let required = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(
            budget,
            &mut self.pending,
            &mut self.pending_capacity,
            required,
        )?;
        self.pending.push(step);
        Ok(())
    }

    fn value(&mut self, budget: &dyn Budget, held: bool) -> Result<()> {
        budget.work(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.values, &mut self.value_capacity, required)?;
        self.values.push(held);
        Ok(())
    }
}
