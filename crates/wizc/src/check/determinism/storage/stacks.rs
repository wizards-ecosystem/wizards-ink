use crate::check::determinism::structure::ty_equal;
use crate::check::determinism::{LoopAt, RECURSIVE_WALKS, Site, TaskOwner};
use crate::check::types::FnId;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;

use super::{
    Activation, CallSummary, CleanupNominal, ContextId, EnvId, FinishedWalk, FnStackId,
    FnStackNode, LoopElement, LoopExit, NamedWalk, NominalStackId, NominalStackNode, Recursion,
    ReturnFrame, ReturnStackId, Segment, SiteStackId, SiteStackNode, TrieRoot, TypeStackId,
    TypeStackNode, ValueId, ValueListId, Workspace,
};

impl Workspace<'_> {
    pub(in crate::check::determinism) fn return_frame_push(
        &mut self,
        budget: &dyn Budget,
        parent: ReturnStackId,
    ) -> Result<ReturnStackId, CompilerError> {
        self.return_frames
            .push_shallow(budget, || ReturnFrame {
                values: ValueListId::EMPTY,
                env: None,
                parent,
            })
            .map(Some)
    }

    pub(in crate::check::determinism) fn return_frame_add(
        &mut self,
        budget: &dyn Budget,
        frame: ReturnStackId,
        value: ValueId,
    ) -> Result<(), CompilerError> {
        let id = frame.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let current = self
            .return_frames
            .values
            .get(id)
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let values = self.value_list_push(budget, current.values, value)?;
        self.return_frames.values[id].values = values;
        Ok(())
    }

    pub(in crate::check::determinism) fn return_frame_add_env(
        &mut self,
        budget: &dyn Budget,
        frame: ReturnStackId,
        env: EnvId,
    ) -> Result<(), CompilerError> {
        let id = frame.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let merged = self.env_merge(budget, self.return_frames.values[id].env, env)?;
        self.return_frames.values[id].env = merged;
        Ok(())
    }

    pub(in crate::check::determinism) fn return_frame_env(&self, frame: ReturnStackId) -> EnvId {
        frame.and_then(|id| self.return_frames.values[id].env)
    }

    pub(in crate::check::determinism) fn return_frame_pop(
        &mut self,
        budget: &dyn Budget,
        frame: ReturnStackId,
    ) -> Result<(ValueId, ReturnStackId), CompilerError> {
        let frame = frame
            .and_then(|id| self.return_frames.values.get(id))
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let value = self.value_join_list(budget, frame.values)?;
        Ok((value, frame.parent))
    }

    pub(in crate::check::determinism) fn return_frame_discard(
        &self,
        budget: &dyn Budget,
        frame: ReturnStackId,
    ) -> Result<ReturnStackId, CompilerError> {
        budget.work(1)?;
        let parent = frame
            .and_then(|id| self.return_frames.values.get(id))
            .map(|frame| frame.parent)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.poll()?;
        Ok(parent)
    }

    pub(in crate::check::determinism) fn site_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: SiteStackId,
        site: Site,
        context: ContextId,
        owner: TaskOwner,
        entry: EnvId,
    ) -> Result<SiteStackId, CompilerError> {
        self.site_stacks
            .push_shallow(budget, || SiteStackNode {
                site,
                context,
                owner,
                entry,
                first_bound: None,
                in_header: false,
                broke: false,
                breaks: None,
                continues: None,
                returns: None,
                element: None,
                parent,
            })
            .map(Some)
    }

    pub(in crate::check::determinism) fn site_stack_top(&self, stack: SiteStackId) -> Option<Site> {
        stack.map(|id| self.site_stacks.values[id].site)
    }

    pub(in crate::check::determinism) fn loop_entry(&self, stack: SiteStackId) -> EnvId {
        stack.and_then(|id| self.site_stacks.values[id].entry)
    }

    pub(in crate::check::determinism) fn loop_first_bound(
        &self,
        stack: SiteStackId,
    ) -> Option<u32> {
        stack.and_then(|id| self.site_stacks.values[id].first_bound)
    }

    pub(in crate::check::determinism) fn loops_note_bound(
        &mut self,
        budget: &dyn Budget,
        mut stack: SiteStackId,
        context: ContextId,
        owner: TaskOwner,
        slot: u32,
    ) -> Result<(), CompilerError> {
        while let Some(id) = stack {
            budget.work(1)?;
            let node = &mut self.site_stacks.values[id];
            if node.context != context || !node.owner.same_role(owner) {
                break;
            }
            node.first_bound = Some(node.first_bound.map_or(slot, |first| first.min(slot)));
            stack = node.parent;
        }
        Ok(())
    }

    pub(in crate::check::determinism) fn loop_at(&self, stack: SiteStackId) -> Option<LoopAt> {
        stack.map(|id| {
            let node = self.site_stacks.values[id];
            LoopAt {
                body: node.site,
                context: node.context,
            }
        })
    }

    pub(in crate::check::determinism) fn site_stack_pop(&self, stack: SiteStackId) -> SiteStackId {
        stack.and_then(|id| self.site_stacks.values[id].parent)
    }

    pub(in crate::check::determinism) fn loop_exit(&self, stack: SiteStackId) -> Option<LoopExit> {
        stack.map(|id| {
            let node = self.site_stacks.values[id];
            LoopExit {
                returns: node.returns,
                element: node.element,
                parent: node.parent,
            }
        })
    }

    pub(in crate::check::determinism) fn loop_set_returns(
        &mut self,
        stack: SiteStackId,
        returns: ReturnStackId,
    ) {
        if let Some(id) = stack {
            self.site_stacks.values[id].returns = returns;
        }
    }

    pub(in crate::check::determinism) fn loop_set_element(
        &mut self,
        stack: SiteStackId,
        element: LoopElement,
    ) {
        if let Some(id) = stack {
            self.site_stacks.values[id].element = Some(element);
        }
    }

    pub(in crate::check::determinism) fn loop_set_header(&mut self, stack: SiteStackId, on: bool) {
        if let Some(id) = stack {
            self.site_stacks.values[id].in_header = on;
        }
    }

    pub(in crate::check::determinism) fn loop_add_break(
        &mut self,
        budget: &dyn Budget,
        stack: SiteStackId,
        env: EnvId,
    ) -> Result<(), CompilerError> {
        if let Some(id) = self.exit_target(stack) {
            let merged = self.env_merge(budget, self.site_stacks.values[id].breaks, env)?;
            self.site_stacks.values[id].breaks = merged;
            self.site_stacks.values[id].broke = true;
        }
        Ok(())
    }

    pub(in crate::check::determinism) fn loop_add_continue(
        &mut self,
        budget: &dyn Budget,
        stack: SiteStackId,
        env: EnvId,
    ) -> Result<(), CompilerError> {
        if let Some(id) = self.exit_target(stack) {
            let merged = self.env_merge(budget, self.site_stacks.values[id].continues, env)?;
            self.site_stacks.values[id].continues = merged;
        }
        Ok(())
    }

    pub(in crate::check::determinism) fn loop_breaks(&self, stack: SiteStackId) -> EnvId {
        stack.and_then(|id| self.site_stacks.values[id].breaks)
    }

    pub(in crate::check::determinism) fn loop_broke(&self, stack: SiteStackId) -> bool {
        stack.is_some_and(|id| self.site_stacks.values[id].broke)
    }

    pub(in crate::check::determinism) fn loop_continues(&self, stack: SiteStackId) -> EnvId {
        stack.and_then(|id| self.site_stacks.values[id].continues)
    }

    pub(in crate::check::determinism) fn loop_clear_exits(&mut self, stack: SiteStackId) {
        if let Some(id) = stack {
            let node = &mut self.site_stacks.values[id];
            node.broke = false;
            node.breaks = None;
            node.continues = None;
        }
    }

    pub(in crate::check::determinism) fn fn_stack_contains(
        &self,
        budget: &dyn Budget,
        stack: FnStackId,
        function: FnId,
    ) -> Result<bool, CompilerError> {
        let members = match stack {
            Some(id) => {
                self.fn_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .members
            }
            None => TrieRoot::EMPTY,
        };
        Ok(self.memberships.get(budget, members, function.0)?.is_some())
    }

    /// How a call of `function` stands against the walks of it already in progress.
    pub(in crate::check::determinism) fn fn_stack_recursion(
        &mut self,
        budget: &dyn Budget,
        stack: FnStackId,
        function: FnId,
        activation: Activation,
        spent: bool,
    ) -> Result<Recursion, CompilerError> {
        let mut repeats = 0;
        let mut next = stack;
        while let Some(id) = next {
            budget.work(1)?;
            let node = self.fn_stacks.values[id];
            next = node.parent;
            repeats += u32::from(node.repeat);
            if node.function != function {
                continue;
            }
            if self.activation_covers(budget, node.walk.activation, activation)? {
                self.fn_stacks.values[id].reentered = true;
                if self.summary_fresh_in(budget, node.walk.summary, node.walk.context)? {
                    self.mark_through_covered(stack, id);
                }
                return Ok(Recursion::Covered(node.walk.summary));
            }
        }
        Ok(if !spent && repeats < RECURSIVE_WALKS {
            Recursion::New
        } else {
            Recursion::Exhausted
        })
    }

    pub(in crate::check::determinism) fn fn_stack_through_covered(&self, stack: FnStackId) -> bool {
        stack.is_some_and(|id| self.fn_stacks.values[id].through_covered)
    }

    pub(in crate::check::determinism) fn summary_fresh_in(
        &self,
        budget: &dyn Budget,
        summary: CallSummary,
        context: ContextId,
    ) -> Result<bool, CompilerError> {
        if self.value_fresh_in(budget, summary.returned, context)? {
            return Ok(true);
        }
        for index in 0..summary.inout.len() {
            budget.work(1)?;
            let value = self.value_list_get(budget, summary.inout, index)?.flatten();
            if self.value_fresh_in(budget, value, context)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The finished walk with these arguments, whichever task made it.
    pub(in crate::check::determinism) fn finished_walk(
        &self,
        budget: &dyn Budget,
        function: FnId,
        activation: Activation,
    ) -> Result<Option<(usize, FinishedWalk)>, CompilerError> {
        let mut next = self
            .finished_heads
            .get(budget, self.finished_root, function.0)?;
        while let Some(index) = next {
            budget.work(1)?;
            let walk = self.finished_walks.values[index];
            if self.activation_covers(budget, walk.activation, activation)?
                && self.activation_covers(budget, activation, walk.activation)?
            {
                return Ok(Some((index, walk)));
            }
            next = walk.previous;
        }
        Ok(None)
    }

    pub(in crate::check::determinism) fn finished_add(
        &mut self,
        budget: &dyn Budget,
        walk: FinishedWalk,
    ) -> Result<(), CompilerError> {
        let index = if let Some((index, found)) =
            self.finished_walk(budget, walk.function, walk.activation)?
        {
            self.finished_walks.values[index] = FinishedWalk {
                previous: found.previous,
                ..walk
            };
            index
        } else {
            let index = self.finished_walks.values.len();
            let previous = self
                .finished_heads
                .get(budget, self.finished_root, walk.function.0)?;
            self.finished_walks
                .push_shallow(budget, || FinishedWalk { previous, ..walk })?;
            self.finished_root =
                self.finished_heads
                    .insert(budget, self.finished_root, walk.function.0, index)?;
            index
        };
        if walk.memo {
            self.finished_log.push_shallow(budget, || index)?;
        }
        Ok(())
    }

    pub(in crate::check::determinism) fn finished_mark(&self) -> usize {
        self.finished_log.values.len()
    }

    /// The facts of walks since `mark` were rewound, so those walks may only seed a new one.
    pub(in crate::check::determinism) fn finished_rewind(
        &mut self,
        budget: &dyn Budget,
        mark: usize,
    ) -> Result<(), CompilerError> {
        while self.finished_log.values.len() > mark {
            budget.work(1)?;
            if let Some(index) = self.finished_log.values.pop() {
                self.finished_walks.values[index].memo = false;
            }
        }
        Ok(())
    }

    pub(in crate::check::determinism) fn finished_clear(&mut self) {
        self.finished_root = TrieRoot::EMPTY;
    }

    pub(in crate::check::determinism) fn fn_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: FnStackId,
        function: FnId,
        walk: NamedWalk,
    ) -> Result<FnStackId, CompilerError> {
        let parent_members = match parent {
            Some(id) => {
                self.fn_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .members
            }
            None => TrieRoot::EMPTY,
        };
        let repeat = self
            .memberships
            .get(budget, parent_members, function.0)?
            .is_some();
        let (index, capacity) = self.fn_stacks.reserve_tail(budget, 1)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        let members = self
            .memberships
            .insert(budget, parent_members, function.0, ())?;
        let node = permit
            .create(|| FnStackNode {
                function,
                walk,
                reentered: false,
                through_covered: false,
                repeat,
                parent,
                members,
            })
            .into_inner();
        self.fn_stacks.values.push(node);
        self.fn_stacks.capacity = capacity;
        Ok(Some(index))
    }

    pub(in crate::check::determinism) fn fn_stack_walk(
        &self,
        budget: &dyn Budget,
        stack: FnStackId,
    ) -> Result<NamedWalk, CompilerError> {
        stack
            .map(|id| self.fn_stacks.values[id].walk)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    pub(in crate::check::determinism) fn fn_stack_reentered(&self, stack: FnStackId) -> bool {
        stack.is_some_and(|id| self.fn_stacks.values[id].reentered)
    }

    pub(in crate::check::determinism) fn fn_stack_pop(&self, stack: FnStackId) -> FnStackId {
        stack.and_then(|id| self.fn_stacks.values[id].parent)
    }

    pub(in crate::check::determinism) fn type_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: TypeStackId,
        args: Segment,
    ) -> Result<TypeStackId, CompilerError> {
        self.type_stacks
            .push_shallow(budget, || TypeStackNode { args, parent })
            .map(Some)
    }

    pub(in crate::check::determinism) fn type_stack_top(&self, stack: TypeStackId) -> Segment {
        stack.map_or(Segment::EMPTY, |id| self.type_stacks.values[id].args)
    }

    pub(in crate::check::determinism) fn type_stack_pop(&self, stack: TypeStackId) -> TypeStackId {
        stack.and_then(|id| self.type_stacks.values[id].parent)
    }

    pub(in crate::check::determinism) fn nominal_push(
        &mut self,
        budget: &dyn Budget,
        parent: NominalStackId,
        nominal: CleanupNominal,
    ) -> Result<NominalStackId, CompilerError> {
        let (mut structs, mut enums) = match parent {
            Some(id) => {
                let node = self
                    .nominal_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                (node.structs, node.enums)
            }
            None => (TrieRoot::EMPTY, TrieRoot::EMPTY),
        };
        let (index, capacity) = self.nominal_stacks.reserve_tail(budget, 1)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        match nominal {
            CleanupNominal::Struct(index) => {
                structs = self.memberships.insert(budget, structs, index, ())?;
            }
            CleanupNominal::Enum(index) => {
                enums = self.memberships.insert(budget, enums, index, ())?;
            }
        }
        let node = permit
            .create(|| NominalStackNode { structs, enums })
            .into_inner();
        self.nominal_stacks.values.push(node);
        self.nominal_stacks.capacity = capacity;
        Ok(Some(index))
    }

    pub(in crate::check::determinism) fn nominal_contains(
        &self,
        budget: &dyn Budget,
        stack: NominalStackId,
        nominal: CleanupNominal,
    ) -> Result<bool, CompilerError> {
        let roots = match stack {
            Some(id) => {
                let node = self
                    .nominal_stacks
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                (node.structs, node.enums)
            }
            None => (TrieRoot::EMPTY, TrieRoot::EMPTY),
        };
        let found = match nominal {
            CleanupNominal::Struct(index) => self.memberships.get(budget, roots.0, index)?,
            CleanupNominal::Enum(index) => self.memberships.get(budget, roots.1, index)?,
        };
        Ok(found.is_some())
    }

    // A `break` or `continue` in a while condition belongs to the loop around it.
    fn exit_target(&self, mut stack: SiteStackId) -> SiteStackId {
        while let Some(id) = stack {
            let node = self.site_stacks.values[id];
            if !node.in_header {
                break;
            }
            stack = node.parent;
        }
        stack
    }

    fn activation_covers(
        &self,
        budget: &dyn Budget,
        wide: Activation,
        narrow: Activation,
    ) -> Result<bool, CompilerError> {
        if !wide.owner.same_role(narrow.owner) || wide.innermost_loop != narrow.innermost_loop {
            return Ok(false);
        }
        if wide.type_args.len != narrow.type_args.len {
            return Ok(false);
        }
        for (held, given) in self
            .type_slice(wide.type_args)
            .iter()
            .zip(self.type_slice(narrow.type_args))
        {
            if !ty_equal(budget, held, given)? {
                return Ok(false);
            }
        }
        for index in 0..narrow.actuals.len() {
            budget.work(1)?;
            let held = self.value_list_get(budget, wide.actuals, index)?.flatten();
            let given = self
                .value_list_get(budget, narrow.actuals, index)?
                .flatten();
            if !self.value_covers(budget, held, given)? {
                return Ok(false);
            }
        }
        for index in 0..narrow.callables.len as usize {
            budget.work(1)?;
            let held = self
                .callable_list_get(budget, wide.callables, index)?
                .flatten();
            let given = self
                .callable_list_get(budget, narrow.callables, index)?
                .flatten();
            if !self.callable_covers(budget, held, given)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The walks above `covered` now hold an allocation of a walk still in progress.
    fn mark_through_covered(&mut self, mut stack: FnStackId, covered: usize) {
        while let Some(id) = stack {
            if id == covered {
                break;
            }
            self.fn_stacks.values[id].through_covered = true;
            stack = self.fn_stacks.values[id].parent;
        }
    }
}

#[cfg(test)]
mod tests;
