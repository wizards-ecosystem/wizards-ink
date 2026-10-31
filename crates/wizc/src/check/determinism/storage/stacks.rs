use super::{
    CleanupNominal, FnStackId, FnStackNode, NominalStackId, NominalStackNode, ReturnFrame,
    ReturnStackId, Segment, SiteStackId, SiteStackNode, TrieRoot, TypeRef, TypeStackId,
    TypeStackNode, ValueId, ValueListId, Workspace,
};
use crate::check::determinism::Site;
use crate::check::types::{FnId, Ty};
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::compiler_control::{CompilerError, materialize};

impl<'a> Workspace<'a> {
    pub(crate) fn return_frame_push(
        &mut self,
        budget: &dyn Budget,
        parent: ReturnStackId,
    ) -> Result<ReturnStackId, CompilerError> {
        self.return_frames
            .push_shallow(budget, || ReturnFrame {
                values: ValueListId::EMPTY,
                parent,
            })
            .map(Some)
    }

    pub(crate) fn return_frame_add(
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

    pub(crate) fn return_frame_pop(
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

    pub(crate) fn return_frame_discard(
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

    pub(crate) fn site_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: SiteStackId,
        site: Site,
    ) -> Result<SiteStackId, CompilerError> {
        self.site_stacks
            .push_shallow(budget, || SiteStackNode { site, parent })
            .map(Some)
    }

    pub(crate) fn site_stack_top(&self, stack: SiteStackId) -> Option<Site> {
        stack.map(|id| self.site_stacks.values[id].site)
    }

    pub(crate) fn site_stack_pop(&self, stack: SiteStackId) -> SiteStackId {
        stack.and_then(|id| self.site_stacks.values[id].parent)
    }

    pub(crate) fn fn_stack_contains(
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

    pub(crate) fn fn_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: FnStackId,
        function: FnId,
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
        let index = self.fn_stacks.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.fn_stacks.capacity;
        materialize::reserve_vec(budget, &mut self.fn_stacks.values, &mut capacity, required)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, 1)?;
        let members = self
            .memberships
            .insert(budget, parent_members, function.0, ())?;
        let node = permit
            .create(|| FnStackNode { parent, members })
            .into_inner();
        self.fn_stacks.values.push(node);
        self.fn_stacks.capacity = capacity;
        Ok(Some(index))
    }

    pub(crate) fn fn_stack_pop(&self, stack: FnStackId) -> FnStackId {
        stack.and_then(|id| self.fn_stacks.values[id].parent)
    }

    pub(crate) fn type_stack_push(
        &mut self,
        budget: &dyn Budget,
        parent: TypeStackId,
        args: Segment,
    ) -> Result<TypeStackId, CompilerError> {
        self.type_stacks
            .push_shallow(budget, || TypeStackNode { args, parent })
            .map(Some)
    }

    pub(crate) fn type_stack_top(&self, stack: TypeStackId) -> Segment {
        stack
            .map(|id| self.type_stacks.values[id].args)
            .unwrap_or(Segment::EMPTY)
    }

    pub(crate) fn type_stack_pop(&self, stack: TypeStackId) -> TypeStackId {
        stack.and_then(|id| self.type_stacks.values[id].parent)
    }

    pub(crate) fn nominal_push(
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
        let index = self.nominal_stacks.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut capacity = self.nominal_stacks.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.nominal_stacks.values,
            &mut capacity,
            required,
        )?;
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

    pub(crate) fn nominal_contains(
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

    pub(crate) fn push_type_prepaid(
        &mut self,
        budget: &dyn Budget,
        ty: crate::check::types::PrepaidTy,
    ) -> Result<usize, CompilerError> {
        let index = self.types.prepare_slot(budget)?;
        budget.nodes(1)?;
        self.types.values.push(ty.transfer());
        Ok(index)
    }

    pub(crate) fn push_type(
        &mut self,
        budget: &dyn Budget,
        ty: Ty,
    ) -> Result<usize, CompilerError> {
        let index = self.types.prepare_slot(budget)?;
        budget.nodes(1)?;
        self.types.values.push(ty);
        Ok(index)
    }

    pub(crate) fn type_ref(&self, ty: TypeRef<'a>) -> &Ty {
        match ty {
            TypeRef::Borrowed(ty) => ty,
            TypeRef::Stored(id) => &self.types.values[id],
        }
    }

    pub(crate) fn type_slice(&self, segment: Segment) -> &[Ty] {
        &self.types.values[segment.start..segment.start + segment.len]
    }

    pub(crate) fn begin_types(&self) -> usize {
        self.types.values.len()
    }

    pub(crate) fn finish_types(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        self.types.segment_from(budget, start)
    }
}

#[cfg(test)]
mod tests;
