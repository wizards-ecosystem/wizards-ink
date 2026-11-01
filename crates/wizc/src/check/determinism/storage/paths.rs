use std::cmp::Ordering;

use crate::check::determinism::Site;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{ContextId, ContextNode, IndexKey, PathId, PathNode, Projection, Stack, Workspace};

impl<'paths> Workspace<'paths> {
    pub(in crate::check::determinism) fn text_cmp(
        &self,
        budget: &dyn Budget,
        left: &str,
        right: &str,
    ) -> Result<Ordering, CompilerError> {
        let common = left.len().min(right.len());
        for index in 0..common {
            budget.work(2)?;
            match left.as_bytes()[index].cmp(&right.as_bytes()[index]) {
                Ordering::Equal => {}
                ordering => return Ok(ordering),
            }
        }
        budget.work(1)?;
        Ok(left.len().cmp(&right.len()))
    }

    pub(super) fn index_cmp(
        &self,
        budget: &dyn Budget,
        left: IndexKey<'paths>,
        right: IndexKey<'paths>,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        let rank = |key: IndexKey<'_>| match key {
            IndexKey::Any => 0,
            IndexKey::Int(_) => 1,
            IndexKey::Bool(_) => 2,
            IndexKey::Str(_) => 3,
        };
        let ordering = rank(left).cmp(&rank(right));
        if ordering != Ordering::Equal {
            return Ok(ordering);
        }
        match (left, right) {
            (IndexKey::Any, IndexKey::Any) => Ok(Ordering::Equal),
            (IndexKey::Int(left), IndexKey::Int(right)) => {
                budget.work(1)?;
                Ok(left.cmp(&right))
            }
            (IndexKey::Bool(left), IndexKey::Bool(right)) => {
                budget.work(1)?;
                Ok(left.cmp(&right))
            }
            (IndexKey::Str(left), IndexKey::Str(right)) => self.text_cmp(budget, left, right),
            _ => unreachable!("equal index-key ranks have equal variants"),
        }
    }

    pub(super) fn projection_cmp(
        &self,
        budget: &dyn Budget,
        left: Projection<'paths>,
        right: Projection<'paths>,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        let rank = |projection: Projection<'_>| match projection {
            Projection::Field(_) => 0,
            Projection::Variant(_) => 1,
            Projection::Element(_) => 2,
            Projection::MapKey(_) => 3,
            Projection::TaskResult => 4,
        };
        let ordering = rank(left).cmp(&rank(right));
        if ordering != Ordering::Equal {
            return Ok(ordering);
        }
        match (left, right) {
            (Projection::Field(left), Projection::Field(right))
            | (Projection::Variant(left), Projection::Variant(right)) => {
                budget.work(1)?;
                Ok(left.cmp(&right))
            }
            (Projection::Element(left), Projection::Element(right))
            | (Projection::MapKey(left), Projection::MapKey(right)) => {
                self.index_cmp(budget, left, right)
            }
            (Projection::TaskResult, Projection::TaskResult) => Ok(Ordering::Equal),
            _ => unreachable!("equal projection ranks have equal variants"),
        }
    }

    pub(in crate::check::determinism) fn path_prepend(
        &mut self,
        budget: &dyn Budget,
        head: Projection<'paths>,
        tail: PathId,
    ) -> Result<PathId, CompilerError> {
        self.paths
            .push_shallow(budget, || PathNode { head, tail })
            .map(Some)
    }

    pub(in crate::check::determinism) fn path_first(
        &self,
        path: PathId,
    ) -> Option<Projection<'paths>> {
        path.map(|id| self.paths.values[id].head)
    }

    pub(in crate::check::determinism) fn path_tail(&self, path: PathId) -> PathId {
        path.and_then(|id| self.paths.values[id].tail)
    }

    pub(super) fn path_concat(
        &mut self,
        budget: &dyn Budget,
        prefix: PathId,
        mut suffix: PathId,
    ) -> Result<PathId, CompilerError> {
        let mut projections = Stack::new(budget)?;
        let result = (|| {
            let mut path = prefix;
            while let Some(id) = path {
                budget.work(1)?;
                let node = self.paths.values[id];
                projections.push(budget, node.head)?;
                path = node.tail;
            }
            while let Some(projection) = projections.pop(budget)? {
                suffix = self.path_prepend(budget, projection, suffix)?;
            }
            budget.poll()?;
            Ok(suffix)
        })();
        projections.finish(budget, result)
    }

    pub(in crate::check::determinism) fn path_cmp(
        &self,
        budget: &dyn Budget,
        mut left: PathId,
        mut right: PathId,
    ) -> Result<Ordering, CompilerError> {
        loop {
            budget.work(1)?;
            match (left, right) {
                (None, None) => return Ok(Ordering::Equal),
                (None, Some(_)) => return Ok(Ordering::Less),
                (Some(_), None) => return Ok(Ordering::Greater),
                (Some(left_id), Some(right_id)) => {
                    let left_node = self.paths.values[left_id];
                    let right_node = self.paths.values[right_id];
                    let ordering = self.projection_cmp(budget, left_node.head, right_node.head)?;
                    if ordering != Ordering::Equal {
                        return Ok(ordering);
                    }
                    left = left_node.tail;
                    right = right_node.tail;
                }
            }
        }
    }

    pub(in crate::check::determinism) fn path_starts_with(
        &self,
        budget: &dyn Budget,
        mut path: PathId,
        mut prefix: PathId,
    ) -> Result<bool, CompilerError> {
        while let Some(prefix_id) = prefix {
            budget.work(1)?;
            let Some(path_id) = path else {
                return Ok(false);
            };
            let path_node = self.paths.values[path_id];
            let prefix_node = self.paths.values[prefix_id];
            if self.projection_cmp(budget, path_node.head, prefix_node.head)? != Ordering::Equal {
                return Ok(false);
            }
            path = path_node.tail;
            prefix = prefix_node.tail;
        }
        Ok(true)
    }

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

    pub(in crate::check::determinism) fn index_keys_overlap(
        &self,
        budget: &dyn Budget,
        left: IndexKey<'paths>,
        right: IndexKey<'paths>,
    ) -> Result<bool, CompilerError> {
        if matches!(left, IndexKey::Any) || matches!(right, IndexKey::Any) {
            budget.work(1)?;
            return Ok(true);
        }
        Ok(self.index_cmp(budget, left, right)? == Ordering::Equal)
    }
}
