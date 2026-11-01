use std::cmp::Ordering;

use crate::check::determinism::Site;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{ContextId, ContextNode, Workspace};

impl Workspace<'_> {
    pub(in crate::check::determinism) fn context_push(
        &mut self,
        budget: &dyn Budget,
        parent: ContextId,
        site: Site,
    ) -> Result<ContextId, CompilerError> {
        let (len, anchor) = match parent {
            Some(parent) => {
                let node = self.contexts.values[parent];
                (
                    node.len
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?,
                    node.anchor,
                )
            }
            None => (1, site),
        };
        self.contexts
            .push_shallow(budget, || ContextNode {
                parent,
                site,
                len,
                anchor,
            })
            .map(Some)
    }

    pub(in crate::check::determinism) fn context_parent(&self, context: ContextId) -> ContextId {
        context.and_then(|id| self.contexts.values[id].parent)
    }

    pub(super) fn context_anchor(&self, context: ContextId) -> Option<Site> {
        context.map(|id| self.contexts.values[id].anchor)
    }

    pub(super) fn context_extends(
        &self,
        budget: &dyn Budget,
        mut context: ContextId,
        prefix: ContextId,
    ) -> Result<bool, CompilerError> {
        let target = prefix.map_or(0, |id| self.contexts.values[id].len);
        while let Some(id) = context {
            let node = self.contexts.values[id];
            if node.len <= target {
                break;
            }
            budget.work(1)?;
            context = node.parent;
        }
        Ok(self.context_cmp(budget, context, prefix)? == Ordering::Equal)
    }

    pub(super) fn context_cmp(
        &self,
        budget: &dyn Budget,
        mut left: ContextId,
        mut right: ContextId,
    ) -> Result<Ordering, CompilerError> {
        let left_len = left.map_or(0, |id| self.contexts.values[id].len);
        let right_len = right.map_or(0, |id| self.contexts.values[id].len);
        let mut left_depth = left_len;
        let mut right_depth = right_len;
        while left_depth > right_depth {
            budget.work(1)?;
            left = self.contexts.values[left.expect("left context depth")].parent;
            left_depth -= 1;
        }
        while right_depth > left_depth {
            budget.work(1)?;
            right = self.contexts.values[right.expect("right context depth")].parent;
            right_depth -= 1;
        }
        let mut ordering = Ordering::Equal;
        while let (Some(left_id), Some(right_id)) = (left, right) {
            budget.work(1)?;
            let left_node = self.contexts.values[left_id];
            let right_node = self.contexts.values[right_id];
            let compared = left_node.site.cmp(&right_node.site);
            if compared != Ordering::Equal {
                ordering = compared;
            }
            left = left_node.parent;
            right = right_node.parent;
        }
        budget.work(1)?;
        budget.poll()?;
        if ordering == Ordering::Equal {
            Ok(left_len.cmp(&right_len))
        } else {
            Ok(ordering)
        }
    }
}
