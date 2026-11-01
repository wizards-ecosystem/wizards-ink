use std::sync::Arc;

use crate::check::definitions::globals::{AnalysisPass, ShapeFormula, StoredShape};
use crate::check::effects::{OrderedSet, recursive_components};
use crate::check::transaction::retire::{self, FixedRetirement, Retirement};
use crate::check::types::Ty;
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{self, Budget, RetirementPermit};

use super::super::storage::{ChannelFormula, Segment, Workspace};

const WORD_BITS: usize = usize::BITS as usize;
const SCRATCH_VECTORS: u64 = 9;
const SCRATCH_SHELL_RETIREMENT: u64 = 1 + SCRATCH_VECTORS;
const OUTPUT_SHELL_RETIREMENT: u64 = 3;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Edge {
    dependency: usize,
    dependent: usize,
}

impl FixedRetirement for Edge {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Edge {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

#[derive(Clone, Copy)]
struct Range {
    start: usize,
    len: usize,
}

impl Range {
    fn end(self, budget: &dyn Budget) -> Result<usize, CompilerError> {
        self.start
            .checked_add(self.len)
            .ok_or_else(|| budget.overflow_error())
    }
}

impl FixedRetirement for Range {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for Range {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

struct Solver<'world> {
    edges: Vec<Edge>,
    edge_capacity: u64,
    dependent_ranges: Vec<Range>,
    dependent_range_capacity: u64,
    queue: Vec<usize>,
    queue_capacity: u64,
    queued: Vec<bool>,
    queued_capacity: u64,
    always: Vec<bool>,
    always_capacity: u64,
    word_ranges: Vec<Range>,
    word_range_capacity: u64,
    words: Vec<usize>,
    word_capacity: u64,
    candidate: Vec<usize>,
    candidate_capacity: u64,
    pending: Vec<&'world Ty>,
    pending_capacity: u64,
}

impl<'world> Solver<'world> {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1 + SCRATCH_VECTORS)?;
        retire::admit(budget, SCRATCH_SHELL_RETIREMENT, || Self {
            edges: Vec::new(),
            edge_capacity: 0,
            dependent_ranges: Vec::new(),
            dependent_range_capacity: 0,
            queue: Vec::new(),
            queue_capacity: 0,
            queued: Vec::new(),
            queued_capacity: 0,
            always: Vec::new(),
            always_capacity: 0,
            word_ranges: Vec::new(),
            word_range_capacity: 0,
            words: Vec::new(),
            word_capacity: 0,
            candidate: Vec::new(),
            candidate_capacity: 0,
            pending: Vec::new(),
            pending_capacity: 0,
        })
    }

    fn initialize(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
    ) -> Result<(), CompilerError> {
        let count = shape_count(budget, world)?;
        reserve_to(
            budget,
            &mut self.dependent_ranges,
            &mut self.dependent_range_capacity,
            count,
        )?;
        reserve_to(budget, &mut self.queue, &mut self.queue_capacity, count)?;
        reserve_to(budget, &mut self.queued, &mut self.queued_capacity, count)?;
        reserve_to(budget, &mut self.always, &mut self.always_capacity, count)?;
        reserve_to(
            budget,
            &mut self.word_ranges,
            &mut self.word_range_capacity,
            count,
        )?;

        self.collect_edges(budget, world, count)?;
        self.canonicalize_edges(budget)?;
        self.index_dependents(budget, count)?;
        self.initialize_states(budget, world, count)?;
        budget.poll()
    }

    fn collect_edges(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        count: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !self.pending.is_empty() || !self.edges.is_empty() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }

        for dependent in 0..count {
            budget.work(1)?;
            self.push_roots(budget, world, dependent)?;
            while let Some(ty) = pop_fixed(budget, &mut self.pending)? {
                budget.work(1)?;
                match ty {
                    Ty::List(inner)
                    | Ty::Set(inner)
                    | Ty::Deque(inner)
                    | Ty::Heap(inner)
                    | Ty::Task(inner) => self.push_pending(budget, inner)?,
                    Ty::Map(key, value) => {
                        self.push_pending(budget, value)?;
                        self.push_pending(budget, key)?;
                    }
                    Ty::Tuple(parts) => {
                        for part in parts.iter().rev() {
                            self.push_pending(budget, part)?;
                        }
                    }
                    Ty::Struct(_, args) | Ty::Enum(_, args) => {
                        let dependency = nominal_shape(budget, world, ty)?;
                        self.push_edge(
                            budget,
                            Edge {
                                dependency,
                                dependent,
                            },
                        )?;
                        for arg in args.iter().rev() {
                            self.push_pending(budget, arg)?;
                        }
                    }
                    Ty::Chan(_)
                    | Ty::Fn(..)
                    | Ty::Param(_)
                    | Ty::Var(_)
                    | Ty::Error
                    | Ty::Never
                    | Ty::Int
                    | Ty::Float
                    | Ty::Fixed(_)
                    | Ty::Raw(_)
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Bytes => {}
                }
            }
        }
        budget.poll()
    }

    fn canonicalize_edges(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let count = u64::try_from(self.edges.len()).map_err(|_| budget.overflow_error())?;
        budget.sort(count, 16)?;
        budget.poll()?;
        self.edges.sort_unstable();

        let mut retained = 0usize;
        for index in 0..self.edges.len() {
            budget.work(1)?;
            if index == 0 || self.edges[index - 1] != self.edges[index] {
                retained = retained
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
        }
        let removed = self
            .edges
            .len()
            .checked_sub(retained)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(removed).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.edges.dedup();
        if self.edges.len() != retained {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        Ok(())
    }

    fn index_dependents(&mut self, budget: &dyn Budget, count: usize) -> Result<(), CompilerError> {
        let mut cursor = 0usize;
        for dependency in 0..count {
            budget.work(1)?;
            let start = cursor;
            while let Some(edge) = self.edges.get(cursor).copied() {
                budget.work(1)?;
                if edge.dependency < dependency || edge.dependency >= count {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
                if edge.dependency != dependency {
                    break;
                }
                if edge.dependent >= count {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
                cursor = cursor
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
            let len = cursor
                .checked_sub(start)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            push_fixed(
                budget,
                &mut self.dependent_ranges,
                &mut self.dependent_range_capacity,
                || Range { start, len },
            )?;
        }
        budget.work(1)?;
        if cursor != self.edges.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.poll()
    }

    fn initialize_states(
        &mut self,
        budget: &dyn Budget,
        world: &World,
        count: usize,
    ) -> Result<(), CompilerError> {
        let mut widest = 0usize;
        for shape in 0..count {
            budget.work(1)?;
            let generics = shape_generics(budget, world, shape)?;
            let words = generics
                .checked_add(WORD_BITS - 1)
                .ok_or_else(|| budget.overflow_error())?
                / WORD_BITS;
            let start = self.words.len();
            for _ in 0..words {
                push_fixed(budget, &mut self.words, &mut self.word_capacity, || 0)?;
            }
            push_fixed(
                budget,
                &mut self.word_ranges,
                &mut self.word_range_capacity,
                || Range { start, len: words },
            )?;
            push_fixed(budget, &mut self.always, &mut self.always_capacity, || {
                false
            })?;
            push_fixed(budget, &mut self.queued, &mut self.queued_capacity, || {
                false
            })?;
            widest = widest.max(words);
        }
        for _ in 0..widest {
            push_fixed(
                budget,
                &mut self.candidate,
                &mut self.candidate_capacity,
                || 0,
            )?;
        }
        budget.poll()
    }

    fn formula_matches(
        &self,
        budget: &dyn Budget,
        shape: usize,
        formula: &ShapeFormula,
    ) -> Result<bool, CompilerError> {
        if self.always.get(shape) != Some(&formula.always) {
            return Ok(false);
        }
        let range = self.word_range(budget, shape)?;
        let mut cursor = 0;
        for index in 0..range.len * WORD_BITS {
            budget.work(1)?;
            if state_param(budget, &self.words, range, index)? {
                if formula.params.get(cursor).copied() != Some(index as u32) {
                    return Ok(false);
                }
                cursor += 1;
            }
        }
        budget.poll()?;
        Ok(cursor == formula.params.len())
    }
    fn solve_components(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        mut pass: Option<&mut AnalysisPass<'_>>,
    ) -> Result<(), CompilerError> {
        let count = shape_count(budget, world)?;
        let mut graph = retire::admit(budget, 1, Vec::new)?;
        materialize::reserve_vec(budget, &mut graph, &mut 0, count)?;
        let mut candidates = retire::admit(budget, 1, Vec::new)?;
        materialize::reserve_vec(budget, &mut candidates, &mut 0, count)?;
        let mut formulas = retire::admit(budget, 1, Vec::new)?;
        materialize::reserve_vec(budget, &mut formulas, &mut 0, count)?;
        let mut stored = retire::admit(budget, 1, Vec::new)?;
        materialize::reserve_vec(budget, &mut stored, &mut 0, count)?;
        for shape in 0..count {
            budget.nodes(2)?;
            graph.push(OrderedSet::<u32>::new_in(budget)?);
            let previous = match pass.as_deref() {
                Some(pass) => pass.shape_previous(budget, shape)?,
                None => None,
            };
            candidates.push(retire::admit(budget, 1, || previous)?);
            formulas.push(retire::admit(budget, 1, || None)?);
        }
        for edge in &self.edges {
            graph[edge.dependent].insert_in(
                budget,
                u32::try_from(edge.dependency).map_err(|_| budget.overflow_error())?,
            )?;
        }
        let components = recursive_components(budget, &graph, |id| id as usize)?;
        self.seed_candidates(budget, world, &candidates)?;
        for group in components.members.iter().rev() {
            let valid = self.group_valid(budget, pass.as_deref(), group, &candidates)?;
            if !valid {
                self.resolve_component(budget, world, pass.as_deref(), group, &components.owners)?;
            }
            if let Some(pass) = pass.as_deref_mut() {
                for &shape in group {
                    let formula = if valid {
                        let candidate = candidates[shape]
                            .as_ref()
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        ShapeFormula::share(budget, &candidate.formula)?
                    } else {
                        self.solved_formula(budget, world, pass, shape)?
                    };
                    formulas[shape] = Some(formula);
                }
                for &shape in group {
                    let owner = if valid {
                        reuse_stored(budget, pass, &mut candidates[shape])?
                    } else {
                        store_shape(budget, pass, shape, &graph[shape], &formulas)?
                    };
                    budget.nodes(1)?;
                    stored.push(retire::admit(budget, 1, || owner)?);
                }
            }
        }
        retire::finish(budget, graph, Ok(()))?;
        retire::finish(budget, components, Ok(()))?;
        retire::finish(budget, candidates, Ok(()))?;
        retire::finish(budget, formulas, Ok(()))?;
        match pass {
            Some(pass) => pass.shapes_publish(budget, stored),
            None => retire::finish(budget, stored, Ok(())),
        }
    }

    fn seed_candidates(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        candidates: &[Option<Arc<StoredShape>>],
    ) -> Result<(), CompilerError> {
        for (shape, candidate) in candidates.iter().enumerate() {
            if let Some(candidate) = candidate {
                let range = self.word_range(budget, shape)?;
                self.always[shape] = candidate.formula.always;
                let generics = shape_generics(budget, world, shape)?;
                for param in &candidate.formula.params {
                    budget.work(1)?;
                    let index = *param as usize;
                    if index < generics {
                        self.words[range.start + index / WORD_BITS] |= 1 << (index % WORD_BITS);
                    }
                }
            }
        }
        Ok(())
    }

    fn group_valid(
        &self,
        budget: &dyn Budget,
        pass: Option<&AnalysisPass<'_>>,
        group: &[usize],
        candidates: &[Option<Arc<StoredShape>>],
    ) -> Result<bool, CompilerError> {
        let mut valid = pass.is_some();
        for &shape in group {
            budget.work(1)?;
            valid &= match (pass, &candidates[shape]) {
                (Some(pass), Some(candidate)) => {
                    pass.shape_valid(budget, shape, candidate, |id, formula| {
                        self.formula_matches(budget, id, formula)
                    })?
                }
                _ => false,
            };
        }
        Ok(valid)
    }

    fn resolve_component(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        pass: Option<&AnalysisPass<'_>>,
        group: &[usize],
        owners: &[usize],
    ) -> Result<(), CompilerError> {
        if let Some(pass) = pass {
            pass.shape_component();
        }
        for &shape in group {
            if let Some(pass) = pass {
                pass.shape_execute();
            }
            let range = self.word_range(budget, shape)?;
            for offset in 0..range.len {
                budget.work(1)?;
                self.words[range.start + offset] = 0;
            }
            self.always[shape] = false;
            self.wake(budget, shape)?;
        }
        while let Some(shape) = self.pop_queue(budget)? {
            if let Some(pass) = pass {
                pass.shape_iteration();
            }
            if self.evaluate(budget, world, shape)? {
                let range = self.dependent_ranges[shape];
                for edge in range.start..range.end(budget)? {
                    budget.work(1)?;
                    let dependent = self.edges[edge].dependent;
                    if owners[dependent] == owners[shape] {
                        self.wake(budget, dependent)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn solved_formula(
        &self,
        budget: &dyn Budget,
        world: &World,
        pass: &AnalysisPass<'_>,
        shape: usize,
    ) -> Result<Arc<ShapeFormula>, CompilerError> {
        let range = self.word_range(budget, shape)?;
        let mut params = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        for index in 0..shape_generics(budget, world, shape)? {
            if state_param(budget, &self.words, range, index)? {
                push_fixed(budget, &mut params, &mut capacity, || index as u32)?;
            }
        }
        pass.shape_formula(budget, self.always[shape], params)
    }

    fn evaluate(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        shape: usize,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if !self.pending.is_empty() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let range = self.word_range(budget, shape)?;
        let end = range.end(budget)?;
        if end > self.words.len() || range.len > self.candidate.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        for index in 0..range.len {
            budget.work(1)?;
            self.candidate[index] = 0;
        }
        budget.poll()?;

        let generics = shape_generics(budget, world, shape)?;
        let mut candidate_always = false;
        self.push_roots(budget, world, shape)?;
        while let Some(ty) = pop_fixed(budget, &mut self.pending)? {
            budget.work(1)?;
            match ty {
                Ty::Chan(_) | Ty::Var(_) | Ty::Error => candidate_always = true,
                Ty::Param(index) => {
                    let index = usize::try_from(*index).map_err(|_| budget.overflow_error())?;
                    if index >= generics {
                        candidate_always = true;
                    } else {
                        let word = index / WORD_BITS;
                        let bit = index % WORD_BITS;
                        budget.work(1)?;
                        let candidate = self
                            .candidate
                            .get_mut(word)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        *candidate |= 1usize << bit;
                    }
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner) => self.push_pending(budget, inner)?,
                Ty::Map(key, value) => {
                    self.push_pending(budget, value)?;
                    self.push_pending(budget, key)?;
                }
                Ty::Tuple(parts) => {
                    for part in parts.iter().rev() {
                        self.push_pending(budget, part)?;
                    }
                }
                Ty::Struct(_, args) | Ty::Enum(_, args) => {
                    candidate_always |= self.push_callee_params(budget, world, ty, args)?;
                }
                Ty::Fn(..)
                | Ty::Never
                | Ty::Int
                | Ty::Float
                | Ty::Fixed(_)
                | Ty::Raw(_)
                | Ty::Bool
                | Ty::Str
                | Ty::Bytes => {}
            }
        }
        self.commit_candidate(budget, shape, range, candidate_always)
    }

    fn push_callee_params(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        ty: &Ty,
        args: &'world [Ty],
    ) -> Result<bool, CompilerError> {
        let callee = nominal_shape(budget, world, ty)?;
        let callee_range = self.word_range(budget, callee)?;
        let callee_end = callee_range.end(budget)?;
        if callee_end > self.words.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut always = *self
            .always
            .get(callee)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let callee_generics = shape_generics(budget, world, callee)?;
        for index in (0..callee_generics).rev() {
            budget.work(1)?;
            if state_param(budget, &self.words, callee_range, index)? {
                match args.get(index) {
                    Some(arg) => self.push_pending(budget, arg)?,
                    None => always = true,
                }
            }
        }
        Ok(always)
    }

    fn commit_candidate(
        &mut self,
        budget: &dyn Budget,
        shape: usize,
        range: Range,
        candidate_always: bool,
    ) -> Result<bool, CompilerError> {
        let old_always = *self
            .always
            .get(shape)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        if old_always && !candidate_always {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut changed = candidate_always && !old_always;
        for offset in 0..range.len {
            budget.work(1)?;
            let old = self.words[range.start + offset];
            let next = self.candidate[offset];
            if old & !next != 0 {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            changed |= old != next;
        }
        budget.poll()?;
        self.always[shape] = candidate_always;
        let end = range.end(budget)?;
        self.words[range.start..end].copy_from_slice(&self.candidate[..range.len]);
        Ok(changed)
    }

    fn wake(&mut self, budget: &dyn Budget, shape: usize) -> Result<(), CompilerError> {
        budget.work(1)?;
        let queued = *self
            .queued
            .get(shape)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        if queued {
            return budget.poll();
        }
        push_fixed(budget, &mut self.queue, &mut self.queue_capacity, || shape)?;
        budget.poll()?;
        self.queued[shape] = true;
        Ok(())
    }

    fn pop_queue(&mut self, budget: &dyn Budget) -> Result<Option<usize>, CompilerError> {
        budget.work(1)?;
        let Some(&shape) = self.queue.last() else {
            budget.poll()?;
            return Ok(None);
        };
        if self.queued.get(shape) != Some(&true) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        budget.work(1)?;
        budget.poll()?;
        let popped = self.queue.pop();
        if popped != Some(shape) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        self.queued[shape] = false;
        Ok(Some(shape))
    }

    fn materialize_output(
        &self,
        budget: &dyn Budget,
        world: &World,
        output: &mut ShapeOutput,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !output.params.is_empty() || !output.formulas.is_empty() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let count = shape_count(budget, world)?;
        for shape in 0..count {
            let generics = shape_generics(budget, world, shape)?;
            let range = self.word_range(budget, shape)?;
            let end = range.end(budget)?;
            if end > self.words.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            let start = output.params.len();
            for index in 0..generics {
                budget.work(1)?;
                if state_param(budget, &self.words, range, index)? {
                    let param = u32::try_from(index).map_err(|_| budget.overflow_error())?;
                    push_fixed(
                        budget,
                        &mut output.params,
                        &mut output.param_capacity,
                        || param,
                    )?;
                }
            }
            let len = output
                .params
                .len()
                .checked_sub(start)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let always = *self
                .always
                .get(shape)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            push_fixed(
                budget,
                &mut output.formulas,
                &mut output.formula_capacity,
                || ChannelFormula {
                    always,
                    params: Segment { start, len },
                },
            )?;
        }
        budget.poll()
    }

    fn push_roots(
        &mut self,
        budget: &dyn Budget,
        world: &'world World,
        shape: usize,
    ) -> Result<(), CompilerError> {
        if shape < world.structs.len() {
            let info = world
                .structs
                .get(shape)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            for (_, ty) in info.fields.iter().rev() {
                self.push_pending(budget, ty)?;
            }
            return Ok(());
        }
        let index = shape
            .checked_sub(world.structs.len())
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let info = world
            .enums
            .get(index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        for (_, fields) in info.variants.iter().rev() {
            for ty in fields.iter().rev() {
                self.push_pending(budget, ty)?;
            }
        }
        Ok(())
    }

    fn push_pending(&mut self, budget: &dyn Budget, ty: &'world Ty) -> Result<(), CompilerError> {
        push_fixed(budget, &mut self.pending, &mut self.pending_capacity, || ty)
    }

    fn push_edge(&mut self, budget: &dyn Budget, edge: Edge) -> Result<(), CompilerError> {
        push_fixed(budget, &mut self.edges, &mut self.edge_capacity, || edge)
    }

    fn word_range(&self, budget: &dyn Budget, shape: usize) -> Result<Range, CompilerError> {
        budget.work(1)?;
        self.word_ranges
            .get(shape)
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }
}

impl Retirement for Solver<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.edges,
                &self.dependent_ranges,
                &self.queue,
                &self.queued,
                &self.always,
                &self.word_ranges,
                &self.words,
                &self.candidate,
                &self.pending,
            ],
        )
    }
}

struct ShapeOutput {
    params: Vec<u32>,
    param_capacity: u64,
    formulas: Vec<ChannelFormula>,
    formula_capacity: u64,
}

impl ShapeOutput {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(3)?;
        retire::admit(budget, OUTPUT_SHELL_RETIREMENT, || Self {
            params: Vec::new(),
            param_capacity: 0,
            formulas: Vec::new(),
            formula_capacity: 0,
        })
    }

    fn prepare(self, budget: &dyn Budget) -> Result<PreparedShapeOutput, CompilerError> {
        let result = (|| {
            let retirement = self.retirement_work_in(budget)?;
            budget.work(retirement)?;
            budget.poll()
        })();
        match result {
            Ok(()) => Ok(PreparedShapeOutput(self)),
            Err(error) => Err(retire::reject_owner(budget, self, error)),
        }
    }
}

impl Retirement for ShapeOutput {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.params, &self.formulas])
    }
}

#[must_use = "publish the prepared shape output"]
struct PreparedShapeOutput(ShapeOutput);

impl PreparedShapeOutput {
    fn publish(
        self,
        budget: &dyn Budget,
        workspace: &mut Workspace<'_>,
        struct_count: usize,
    ) -> Result<(), CompilerError> {
        let result = workspace.publish_channel_shapes(
            budget,
            &self.0.params,
            &self.0.formulas,
            struct_count,
        );
        drop(self);
        result
    }
}

impl FixedRetirement for ChannelFormula {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for ChannelFormula {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [])
    }
}

pub(super) fn solve(
    budget: &dyn Budget,
    world: &World,
    workspace: &mut Workspace<'_>,
    pass: Option<&mut AnalysisPass<'_>>,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    if !workspace.struct_shapes.values.is_empty() || !workspace.enum_shapes.values.is_empty() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }

    let mut solver = Solver::new(budget)?;
    let analyzed = (|| {
        solver.initialize(budget, world)?;
        solver.solve_components(budget, world, pass)
    })();
    if let Err(error) = analyzed {
        return retire::finish(budget, solver, Err(error));
    }

    let mut output = match ShapeOutput::new(budget) {
        Ok(output) => output,
        Err(error) => return retire::finish(budget, solver, Err(error)),
    };
    let built = solver.materialize_output(budget, world, &mut output);
    match retire::finish(budget, solver, built) {
        Ok(()) => output
            .prepare(budget)?
            .publish(budget, workspace, world.structs.len()),
        Err(error) => retire::finish(budget, output, Err(error)),
    }
}

fn shape_count(budget: &dyn Budget, world: &World) -> Result<usize, CompilerError> {
    budget.work(1)?;
    world
        .structs
        .len()
        .checked_add(world.enums.len())
        .ok_or_else(|| budget.overflow_error())
}

fn reserve_to<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    required: usize,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    materialize::reserve_vec(budget, values, capacity, required)
}

fn pop_fixed<T: Copy + FixedRetirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
) -> Result<Option<T>, CompilerError> {
    budget.work(1)?;
    if values.is_empty() {
        budget.poll()?;
        return Ok(None);
    }
    budget.work(T::RETIREMENT_WORK)?;
    budget.poll()?;
    Ok(values.pop())
}

fn nominal_shape(budget: &dyn Budget, world: &World, ty: &Ty) -> Result<usize, CompilerError> {
    budget.work(1)?;
    let shape = match ty {
        Ty::Struct(id, _) => {
            let index = usize::try_from(id.0).map_err(|_| budget.overflow_error())?;
            if index >= world.structs.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            index
        }
        Ty::Enum(id, _) => {
            let index = usize::try_from(id.0).map_err(|_| budget.overflow_error())?;
            if index >= world.enums.len() {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            world
                .structs
                .len()
                .checked_add(index)
                .ok_or_else(|| budget.overflow_error())?
        }
        _ => return Err(budget.stop_error(CompilerError::Invalidated)),
    };
    if shape >= shape_count(budget, world)? {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    Ok(shape)
}

fn push_fixed<T: FixedRetirement + Retirement>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    make: impl FnOnce() -> T,
) -> Result<(), CompilerError> {
    budget.work(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    materialize::reserve_vec(budget, values, capacity, required)?;
    budget.nodes(1)?;
    let value = retire::admit_fixed(budget, make)?;
    values.push(value);
    Ok(())
}

fn shape_generics(
    budget: &dyn Budget,
    world: &World,
    shape: usize,
) -> Result<usize, CompilerError> {
    budget.work(1)?;
    let generics = if shape < world.structs.len() {
        world
            .structs
            .get(shape)
            .map(|info| info.generics)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
    } else {
        let index = shape
            .checked_sub(world.structs.len())
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        world
            .enums
            .get(index)
            .map(|info| info.generics)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
    };
    usize::try_from(generics).map_err(|_| budget.overflow_error())
}

fn state_param(
    budget: &dyn Budget,
    words: &[usize],
    range: Range,
    index: usize,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    let word = index / WORD_BITS;
    let bit = index % WORD_BITS;
    if word >= range.len {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let position = range
        .start
        .checked_add(word)
        .ok_or_else(|| budget.overflow_error())?;
    let value = words
        .get(position)
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    Ok(value & (1usize << bit) != 0)
}

fn reuse_stored(
    budget: &dyn Budget,
    pass: &AnalysisPass<'_>,
    candidate: &mut Option<Arc<StoredShape>>,
) -> Result<Arc<StoredShape>, CompilerError> {
    pass.shape_reuse();
    budget.work(1)?;
    budget.poll()?;
    candidate
        .take()
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
}

fn store_shape(
    budget: &dyn Budget,
    pass: &mut AnalysisPass<'_>,
    shape: usize,
    edges: &OrderedSet<u32>,
    formulas: &[Option<Arc<ShapeFormula>>],
) -> Result<Arc<StoredShape>, CompilerError> {
    let mut dependencies = retire::admit(budget, 1, Vec::new)?;
    let mut capacity = 0;
    for dependency in edges {
        budget.work(1)?;
        let dependency = *dependency as usize;
        let needed = dependencies
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut dependencies, &mut capacity, needed)?;
        let formula = formulas[dependency]
            .as_ref()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.nodes(1)?;
        let pair = RetirementPermit::new(budget, 2)?;
        let formula = ShapeFormula::share(budget, formula)?;
        dependencies.push(pair.create(|| (dependency, formula)).into_inner());
    }
    let formula = formulas[shape]
        .as_ref()
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    let formula = ShapeFormula::share(budget, formula)?;
    let outcome = pass.shape_store(budget, shape, formula, &dependencies);
    match outcome {
        Ok(owner) => {
            retire::finish(budget, dependencies, Ok(()))?;
            Ok(owner)
        }
        Err(error) => Err(retire::reject_owner(budget, dependencies, error)),
    }
}

#[cfg(test)]
mod tests;
