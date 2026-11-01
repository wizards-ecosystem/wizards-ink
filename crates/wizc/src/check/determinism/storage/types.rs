use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{Segment, TypeRef, Workspace};

impl<'paths> Workspace<'paths> {
    pub(in crate::check::determinism) fn stored_type(&self, id: usize) -> Option<&Ty> {
        self.types.values.get(id)
    }

    pub(in crate::check::determinism) fn push_type_prepaid(
        &mut self,
        budget: &dyn Budget,
        ty: crate::check::types::PrepaidTy,
    ) -> Result<usize, CompilerError> {
        let index = self.types.prepare_slot(budget)?;
        budget.nodes(1)?;
        self.types.values.push(ty.transfer());
        Ok(index)
    }

    pub(in crate::check::determinism) fn push_type(
        &mut self,
        budget: &dyn Budget,
        ty: Ty,
    ) -> Result<usize, CompilerError> {
        let index = self.types.prepare_slot(budget)?;
        budget.nodes(1)?;
        self.types.values.push(ty);
        Ok(index)
    }

    pub(in crate::check::determinism) fn type_ref(&self, ty: TypeRef<'paths>) -> &Ty {
        match ty {
            TypeRef::Borrowed(ty) => ty,
            TypeRef::Stored(id) => &self.types.values[id],
        }
    }

    pub(in crate::check::determinism) fn type_slice(&self, segment: Segment) -> &[Ty] {
        &self.types.values[segment.start..segment.start + segment.len]
    }

    pub(in crate::check::determinism) fn begin_types(&self) -> usize {
        self.types.values.len()
    }

    pub(in crate::check::determinism) fn finish_types(
        &self,
        budget: &dyn Budget,
        start: usize,
    ) -> Result<Segment, CompilerError> {
        self.types.segment_from(budget, start)
    }
}
