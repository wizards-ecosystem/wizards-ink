use std::cmp::Ordering;

use crate::check::determinism::Site;
use crate::check::transaction::retire::{self, Retirement};
use crate::compiler_control::materialize::{Budget, RetirementPermit};
use crate::compiler_control::{CompilerError, materialize};

use super::{
    CanonicalCandidates, ChannelId, ContextId, IndexKey, KnownChannel, PathId, Projection, Segment,
    ValueBuild, ValueId, ValueListId, ValueRecord, Workspace,
};

impl<'paths> Workspace<'paths> {
    pub(in crate::check::determinism) fn channel_cmp(
        &self,
        budget: &dyn Budget,
        left: ChannelId,
        right: ChannelId,
    ) -> Result<Ordering, CompilerError> {
        budget.work(1)?;
        match (left, right) {
            (
                ChannelId::Created {
                    site: left_site,
                    context: left_context,
                },
                ChannelId::Created {
                    site: right_site,
                    context: right_context,
                },
            ) => match left_site.cmp(&right_site) {
                Ordering::Equal => self.context_cmp(budget, left_context, right_context),
                ordering => Ok(ordering),
            },
            (ChannelId::Created { .. }, ChannelId::External { .. }) => Ok(Ordering::Less),
            (ChannelId::External { .. }, ChannelId::Created { .. }) => Ok(Ordering::Greater),
            (
                ChannelId::External {
                    site: left_site,
                    path: left_path,
                },
                ChannelId::External {
                    site: right_site,
                    path: right_path,
                },
            ) => match left_site.cmp(&right_site) {
                Ordering::Equal => self.path_cmp(budget, left_path, right_path),
                ordering => Ok(ordering),
            },
        }
    }

    pub(in crate::check::determinism) fn begin_value(&self) -> ValueBuild {
        ValueBuild {
            known: Segment {
                start: self.known_channels.values.len(),
                len: 0,
            },
            unknown: Segment {
                start: self.unknown_paths.values.len(),
                len: 0,
            },
        }
    }

    pub(super) fn append_built_known(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        channel: KnownChannel,
    ) -> Result<(), CompilerError> {
        self.known_channels
            .push_tail_segment(budget, &mut value.known, || channel)
    }

    pub(super) fn append_built_unknown(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        path: PathId,
    ) -> Result<(), CompilerError> {
        self.unknown_paths
            .push_tail_segment(budget, &mut value.unknown, || path)
    }

    pub(in crate::check::determinism) fn value_push_external(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        site: Site,
        path: PathId,
    ) -> Result<(), CompilerError> {
        self.push_built_known(
            budget,
            value,
            KnownChannel {
                path,
                id: ChannelId::External { site, path },
            },
        )
    }

    pub(in crate::check::determinism) fn value_push_unknown_path(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        path: PathId,
    ) -> Result<(), CompilerError> {
        let end = value.unknown.end(budget)?;
        if end != self.unknown_paths.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        if value.unknown.len != 0 {
            let previous = self.unknown_paths.values[end - 1];
            match self.path_cmp(budget, previous, path)? {
                Ordering::Less => {}
                Ordering::Equal => {
                    budget.poll()?;
                    return Ok(());
                }
                Ordering::Greater => {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
        }
        self.append_built_unknown(budget, value, path)
    }

    pub(in crate::check::determinism) fn finish_value_build(
        &mut self,
        budget: &dyn Budget,
        value: ValueBuild,
    ) -> Result<ValueId, CompilerError> {
        self.finish_value(budget, value.known, value.unknown)
    }

    pub(super) fn value_record(&self, value: ValueId) -> Option<ValueRecord> {
        value.map(|id| self.values.values[id])
    }

    pub(in crate::check::determinism) fn value_created(
        &mut self,
        budget: &dyn Budget,
        site: Site,
        context: ContextId,
    ) -> Result<ValueId, CompilerError> {
        let mut value = self.begin_value();
        self.append_built_known(
            budget,
            &mut value,
            KnownChannel {
                path: None,
                id: ChannelId::Created { site, context },
            },
        )?;
        self.finish_value_build(budget, value)
    }

    pub(in crate::check::determinism) fn value_unknown(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<ValueId, CompilerError> {
        if self.unknown_value.is_some() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(self.unknown_value);
        }
        let mut value = self.begin_value();
        self.append_built_unknown(budget, &mut value, None)?;
        let value = self.finish_value_build(budget, value)?;
        self.unknown_value = value;
        Ok(value)
    }

    #[cfg(test)]
    pub(in crate::check::determinism) fn value_with_unknown_path(
        &mut self,
        budget: &dyn Budget,
        path: PathId,
    ) -> Result<ValueId, CompilerError> {
        let mut value = self.begin_value();
        self.append_built_unknown(budget, &mut value, path)?;
        self.finish_value_build(budget, value)
    }

    pub(in crate::check::determinism) fn value_merge(
        &mut self,
        budget: &dyn Budget,
        left: ValueId,
        right: ValueId,
    ) -> Result<ValueId, CompilerError> {
        if left == right {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left);
        }
        if left.is_none() || right.is_none() {
            budget.work(1)?;
            budget.poll()?;
            return Ok(left.or(right));
        }
        let left = self.value_record(left).expect("present left value record");
        let right = self
            .value_record(right)
            .expect("present right value record");
        let mut value = self.begin_value();
        let mut left_at = 0usize;
        let mut right_at = 0usize;
        while left_at < left.known.len || right_at < right.known.len {
            budget.work(1)?;
            let candidate = match (
                (left_at < left.known.len)
                    .then(|| self.known_channels.values[left.known.start + left_at]),
                (right_at < right.known.len)
                    .then(|| self.known_channels.values[right.known.start + right_at]),
            ) {
                (Some(left), Some(right)) => match self.known_cmp(budget, left, right)? {
                    Ordering::Less => {
                        left_at += 1;
                        left
                    }
                    Ordering::Equal => {
                        left_at += 1;
                        right_at += 1;
                        left
                    }
                    Ordering::Greater => {
                        right_at += 1;
                        right
                    }
                },
                (Some(left), None) => {
                    left_at += 1;
                    left
                }
                (None, Some(right)) => {
                    right_at += 1;
                    right
                }
                (None, None) => unreachable!("an unfinished known-value merge"),
            };
            self.append_built_known(budget, &mut value, candidate)?;
        }
        left_at = 0;
        right_at = 0;
        while left_at < left.unknown.len || right_at < right.unknown.len {
            budget.work(1)?;
            let candidate = match (
                (left_at < left.unknown.len)
                    .then(|| self.unknown_paths.values[left.unknown.start + left_at]),
                (right_at < right.unknown.len)
                    .then(|| self.unknown_paths.values[right.unknown.start + right_at]),
            ) {
                (Some(left), Some(right)) => match self.path_cmp(budget, left, right)? {
                    Ordering::Less => {
                        left_at += 1;
                        left
                    }
                    Ordering::Equal => {
                        left_at += 1;
                        right_at += 1;
                        left
                    }
                    Ordering::Greater => {
                        right_at += 1;
                        right
                    }
                },
                (Some(left), None) => {
                    left_at += 1;
                    left
                }
                (None, Some(right)) => {
                    right_at += 1;
                    right
                }
                (None, None) => unreachable!("an unfinished unknown-value merge"),
            };
            self.append_built_unknown(budget, &mut value, candidate)?;
        }
        self.finish_value_build(budget, value)
    }

    pub(in crate::check::determinism) fn value_prefixed(
        &mut self,
        budget: &dyn Budget,
        value: ValueId,
        projection: Projection<'paths>,
    ) -> Result<ValueId, CompilerError> {
        let Some(record) = self.value_record(value) else {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        };
        let mut prefixed = self.begin_value();
        for index in 0..record.known.len {
            budget.work(1)?;
            let mut entry = self.known_channels.values[record.known.start + index];
            entry.path = self.path_prepend(budget, projection, entry.path)?;
            self.append_built_known(budget, &mut prefixed, entry)?;
        }
        for index in 0..record.unknown.len {
            budget.work(1)?;
            let path = self.unknown_paths.values[record.unknown.start + index];
            let path = self.path_prepend(budget, projection, path)?;
            self.append_built_unknown(budget, &mut prefixed, path)?;
        }
        self.finish_value_build(budget, prefixed)
    }

    pub(in crate::check::determinism) fn value_projected(
        &mut self,
        budget: &dyn Budget,
        value: ValueId,
        projection: Projection<'paths>,
    ) -> Result<ValueId, CompilerError> {
        let Some(record) = self.value_record(value) else {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        };
        if matches!(
            projection,
            Projection::Field(_) | Projection::Variant(_) | Projection::TaskResult
        ) {
            return self.value_projected_exact(budget, record, projection);
        }
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = (|| {
            for index in 0..record.known.len {
                budget.work(1)?;
                let mut entry = self.known_channels.values[record.known.start + index];
                let Some(first) = self.path_first(entry.path) else {
                    continue;
                };
                if self.projections_overlap(budget, first, projection)? {
                    entry.path = self.path_tail(entry.path);
                    known.push(budget, entry)?;
                }
            }
            for index in 0..record.unknown.len {
                budget.work(1)?;
                let path = self.unknown_paths.values[record.unknown.start + index];
                match self.path_first(path) {
                    None => unknown.push(budget, None)?,
                    Some(first) if self.projections_overlap(budget, first, projection)? => {
                        unknown.push(budget, self.path_tail(path))?;
                    }
                    Some(_) => {}
                }
            }
            self.publish_value_candidates(budget, &mut known, &mut unknown)
        })();
        match result {
            Ok(value) => {
                drop(unknown);
                drop(known);
                Ok(value)
            }
            Err(error) => {
                let result = unknown.finish(budget, Err(error));
                known.finish(budget, result)
            }
        }
    }

    pub(in crate::check::determinism) fn value_join_list(
        &mut self,
        budget: &dyn Budget,
        values: ValueListId,
    ) -> Result<ValueId, CompilerError> {
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = (|| {
            for index in 0..self.value_list_len(values) {
                budget.work(1)?;
                let value = self
                    .value_list_get(budget, values, index)?
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                if let Some(record) = self.value_record(value) {
                    for index in 0..record.known.len {
                        budget.work(1)?;
                        known.push(
                            budget,
                            self.known_channels.values[record.known.start + index],
                        )?;
                    }
                    for index in 0..record.unknown.len {
                        budget.work(1)?;
                        unknown.push(
                            budget,
                            self.unknown_paths.values[record.unknown.start + index],
                        )?;
                    }
                }
            }
            self.publish_value_candidates(budget, &mut known, &mut unknown)
        })();
        match result {
            Ok(value) => {
                drop(unknown);
                drop(known);
                Ok(value)
            }
            Err(error) => {
                let result = unknown.finish(budget, Err(error));
                known.finish(budget, result)
            }
        }
    }

    pub(in crate::check::determinism) fn value_projected_path(
        &mut self,
        budget: &dyn Budget,
        mut value: ValueId,
        mut path: PathId,
    ) -> Result<ValueId, CompilerError> {
        while let Some(path_id) = path {
            budget.work(1)?;
            let node = self.paths.values[path_id];
            value = self.value_projected(budget, value, node.head)?;
            path = node.tail;
        }
        budget.poll()?;
        Ok(value)
    }

    pub(in crate::check::determinism) fn value_replace(
        &mut self,
        budget: &dyn Budget,
        base: ValueId,
        path: PathId,
        replacement: ValueId,
    ) -> Result<ValueId, CompilerError> {
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = (|| {
            let precise = self.path_precise(budget, path)?;
            if let Some(record) = self.value_record(base) {
                for index in 0..record.known.len {
                    budget.work(1)?;
                    let entry = self.known_channels.values[record.known.start + index];
                    if !precise || !self.path_starts_with(budget, entry.path, path)? {
                        known.push(budget, entry)?;
                    }
                }
                for index in 0..record.unknown.len {
                    budget.work(1)?;
                    let candidate = self.unknown_paths.values[record.unknown.start + index];
                    if !precise || !self.path_starts_with(budget, candidate, path)? {
                        unknown.push(budget, candidate)?;
                    }
                }
            }
            if let Some(record) = self.value_record(replacement) {
                for index in 0..record.known.len {
                    budget.work(1)?;
                    let mut entry = self.known_channels.values[record.known.start + index];
                    entry.path = self.path_concat(budget, path, entry.path)?;
                    known.push(budget, entry)?;
                }
                for index in 0..record.unknown.len {
                    budget.work(1)?;
                    let candidate = self.unknown_paths.values[record.unknown.start + index];
                    let prefixed = self.path_concat(budget, path, candidate)?;
                    unknown.push(budget, prefixed)?;
                }
            }
            self.publish_value_candidates(budget, &mut known, &mut unknown)
        })();
        match result {
            Ok(value) => {
                drop(unknown);
                drop(known);
                Ok(value)
            }
            Err(error) => {
                let result = unknown.finish(budget, Err(error));
                known.finish(budget, result)
            }
        }
    }

    pub(in crate::check::determinism) fn value_direct(
        &self,
        budget: &dyn Budget,
        value: ValueId,
    ) -> Result<(Segment, bool), CompilerError> {
        let Some(record) = self.value_record(value) else {
            budget.work(1)?;
            return Ok((Segment::EMPTY, false));
        };
        let mut direct_start = None;
        let mut direct_len = 0usize;
        for (offset, entry) in self.known_slice(record.known).iter().enumerate() {
            budget.work(1)?;
            if entry.path.is_none() {
                direct_start.get_or_insert(record.known.start + offset);
                direct_len += 1;
            }
        }
        let mut unknown = false;
        for path in self.unknown_slice(record.unknown) {
            budget.work(1)?;
            unknown |= path.is_none();
        }
        Ok((
            Segment {
                start: direct_start.unwrap_or(0),
                len: direct_len,
            },
            unknown,
        ))
    }

    pub(in crate::check::determinism) fn direct_channel(
        &self,
        segment: Segment,
        index: usize,
    ) -> ChannelId {
        self.known_channels.values[segment.start + index].id
    }

    pub(in crate::check::determinism) fn value_known_entries(
        &self,
        value: ValueId,
    ) -> impl Iterator<Item = (PathId, ChannelId)> + '_ {
        let segment = self
            .value_record(value)
            .map_or(Segment::EMPTY, |record| record.known);
        self.known_slice(segment)
            .iter()
            .map(|entry| (entry.path, entry.id))
    }

    pub(super) fn value_covers(
        &self,
        budget: &dyn Budget,
        wide: ValueId,
        narrow: ValueId,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        let Some(narrow) = self.value_record(narrow) else {
            return Ok(true);
        };
        let Some(wide) = self.value_record(wide) else {
            return Ok(false);
        };
        let wide_unknown = self.unknown_slice(wide.unknown);
        if wide_unknown.iter().any(Option::is_none) {
            return Ok(true);
        }
        let wide_known = self.known_slice(wide.known);
        let mut at = 0usize;
        for &entry in self.known_slice(narrow.known) {
            loop {
                budget.work(1)?;
                let Some(&held) = wide_known.get(at) else {
                    return Ok(false);
                };
                match self.known_cmp(budget, held, entry)? {
                    Ordering::Less => at += 1,
                    Ordering::Equal => break,
                    Ordering::Greater => return Ok(false),
                }
            }
        }
        let mut at = 0usize;
        for &path in self.unknown_slice(narrow.unknown) {
            loop {
                budget.work(1)?;
                let Some(&held) = wide_unknown.get(at) else {
                    return Ok(false);
                };
                match self.path_cmp(budget, held, path)? {
                    Ordering::Less => at += 1,
                    Ordering::Equal => break,
                    Ordering::Greater => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    fn push_built_known(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        channel: KnownChannel,
    ) -> Result<(), CompilerError> {
        let end = value.known.end(budget)?;
        if end != self.known_channels.values.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        if value.known.len != 0 {
            let previous = self.known_channels.values[end - 1];
            match self.known_cmp(budget, previous, channel)? {
                Ordering::Less => {}
                Ordering::Equal => {
                    budget.poll()?;
                    return Ok(());
                }
                Ordering::Greater => {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
        }
        self.append_built_known(budget, value, channel)
    }

    fn finish_value(
        &mut self,
        budget: &dyn Budget,
        known: Segment,
        unknown: Segment,
    ) -> Result<ValueId, CompilerError> {
        if known.end(budget)? != self.known_channels.values.len()
            || unknown.end(budget)? != self.unknown_paths.values.len()
        {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        if known.len == 0 && unknown.len == 0 {
            return Ok(None);
        }
        self.values
            .push_shallow(budget, || ValueRecord { known, unknown })
            .map(Some)
    }

    fn known_cmp(
        &self,
        budget: &dyn Budget,
        left: KnownChannel,
        right: KnownChannel,
    ) -> Result<Ordering, CompilerError> {
        match self.path_cmp(budget, left.path, right.path)? {
            Ordering::Equal => self.channel_cmp(budget, left.id, right.id),
            ordering => Ok(ordering),
        }
    }

    fn value_projected_exact(
        &mut self,
        budget: &dyn Budget,
        record: ValueRecord,
        projection: Projection<'paths>,
    ) -> Result<ValueId, CompilerError> {
        let known_start = self.known_projection_bound(budget, record.known, projection, false)?;
        let known_end = self.known_projection_bound(budget, record.known, projection, true)?;
        let unknown_start =
            self.unknown_projection_bound(budget, record.unknown, projection, false)?;
        let unknown_end =
            self.unknown_projection_bound(budget, record.unknown, projection, true)?;
        let mut projected = self.begin_value();
        for index in known_start..known_end {
            budget.work(1)?;
            let mut entry = self.known_channels.values[record.known.start + index];
            entry.path = self.path_tail(entry.path);
            self.append_built_known(budget, &mut projected, entry)?;
        }
        let direct_unknown =
            record.unknown.len != 0 && self.unknown_paths.values[record.unknown.start].is_none();
        if direct_unknown {
            self.append_built_unknown(budget, &mut projected, None)?;
        }
        for index in unknown_start..unknown_end {
            budget.work(1)?;
            let path = self.path_tail(self.unknown_paths.values[record.unknown.start + index]);
            if direct_unknown && path.is_none() {
                continue;
            }
            self.append_built_unknown(budget, &mut projected, path)?;
        }
        self.finish_value_build(budget, projected)
    }

    fn projections_overlap(
        &self,
        budget: &dyn Budget,
        left: Projection<'paths>,
        right: Projection<'paths>,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        match (left, right) {
            (Projection::Field(left), Projection::Field(right))
            | (Projection::Variant(left), Projection::Variant(right)) => Ok(left == right),
            (Projection::Element(left), Projection::Element(right))
            | (Projection::MapKey(left), Projection::MapKey(right)) => {
                if matches!(left, IndexKey::Any) || matches!(right, IndexKey::Any) {
                    Ok(true)
                } else {
                    Ok(self.index_cmp(budget, left, right)? == Ordering::Equal)
                }
            }
            (Projection::TaskResult, Projection::TaskResult) => Ok(true),
            _ => Ok(false),
        }
    }

    fn publish_value_candidates(
        &mut self,
        budget: &dyn Budget,
        known: &mut CanonicalCandidates<KnownChannel>,
        unknown: &mut CanonicalCandidates<PathId>,
    ) -> Result<ValueId, CompilerError> {
        known.sort_by(budget, |left, right| self.known_cmp(budget, left, right))?;
        unknown.sort_by(budget, |left, right| self.path_cmp(budget, left, right))?;
        known.dedup_by(budget, |left, right| {
            Ok(self.known_cmp(budget, left, right)? == Ordering::Equal)
        })?;
        unknown.dedup_by(budget, |left, right| {
            Ok(self.path_cmp(budget, left, right)? == Ordering::Equal)
        })?;

        let retirement = retire::add(
            budget,
            known.retirement_work_in(budget)?,
            unknown.retirement_work_in(budget)?,
        )?;
        let count = known
            .len()
            .checked_add(unknown.len())
            .ok_or_else(|| budget.overflow_error())?;
        if count == 0 {
            budget.work(retirement)?;
            budget.poll()?;
            return Ok(None);
        }

        let known_start = self.known_channels.values.len();
        let known_required = known_start
            .checked_add(known.len())
            .ok_or_else(|| budget.overflow_error())?;
        let mut known_capacity = self.known_channels.capacity;
        if known.len() != 0 {
            materialize::reserve_vec(
                budget,
                &mut self.known_channels.values,
                &mut known_capacity,
                known_required,
            )?;
        }
        let unknown_start = self.unknown_paths.values.len();
        let unknown_required = unknown_start
            .checked_add(unknown.len())
            .ok_or_else(|| budget.overflow_error())?;
        let mut unknown_capacity = self.unknown_paths.capacity;
        if unknown.len() != 0 {
            materialize::reserve_vec(
                budget,
                &mut self.unknown_paths.values,
                &mut unknown_capacity,
                unknown_required,
            )?;
        }
        let value_index = self.values.values.len();
        let value_required = value_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut value_capacity = self.values.capacity;
        materialize::reserve_vec(
            budget,
            &mut self.values.values,
            &mut value_capacity,
            value_required,
        )?;

        let nodes = count
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let nodes = u64::try_from(nodes).map_err(|_| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.work(retirement)?;
        budget.poll()?;

        let record = ValueRecord {
            known: Segment {
                start: known_start,
                len: known.len(),
            },
            unknown: Segment {
                start: unknown_start,
                len: unknown.len(),
            },
        };
        permit
            .create(|| {
                for index in 0..known.len() {
                    self.known_channels
                        .values
                        .push(known.get(index).expect("prepared known candidate"));
                }
                for index in 0..unknown.len() {
                    self.unknown_paths
                        .values
                        .push(unknown.get(index).expect("prepared unknown candidate"));
                }
                self.known_channels.capacity = known_capacity;
                self.unknown_paths.capacity = unknown_capacity;
                self.values.capacity = value_capacity;
                self.values.values.push(record);
            })
            .into_inner();
        Ok(Some(value_index))
    }

    fn path_precise(&self, budget: &dyn Budget, mut path: PathId) -> Result<bool, CompilerError> {
        while let Some(id) = path {
            budget.work(1)?;
            let node = self.paths.values[id];
            if matches!(
                node.head,
                Projection::Element(IndexKey::Any) | Projection::MapKey(IndexKey::Any)
            ) {
                return Ok(false);
            }
            path = node.tail;
        }
        Ok(true)
    }

    fn known_slice(&self, segment: Segment) -> &[KnownChannel] {
        &self.known_channels.values[segment.start..segment.start + segment.len]
    }

    fn unknown_slice(&self, segment: Segment) -> &[PathId] {
        &self.unknown_paths.values[segment.start..segment.start + segment.len]
    }

    fn known_projection_bound(
        &self,
        budget: &dyn Budget,
        segment: Segment,
        projection: Projection<'paths>,
        upper: bool,
    ) -> Result<usize, CompilerError> {
        let mut low = 0usize;
        let mut high = segment.len;
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            let entry = self.known_channels.values[segment.start + middle];
            let ordering = match self.path_first(entry.path) {
                Some(first) => self.projection_cmp(budget, first, projection)?,
                None => Ordering::Less,
            };
            if ordering == Ordering::Less || (upper && ordering == Ordering::Equal) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        budget.poll()?;
        Ok(low)
    }

    fn unknown_projection_bound(
        &self,
        budget: &dyn Budget,
        segment: Segment,
        projection: Projection<'paths>,
        upper: bool,
    ) -> Result<usize, CompilerError> {
        let mut low = 0usize;
        let mut high = segment.len;
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            let path = self.unknown_paths.values[segment.start + middle];
            let ordering = match self.path_first(path) {
                Some(first) => self.projection_cmp(budget, first, projection)?,
                None => Ordering::Less,
            };
            if ordering == Ordering::Less || (upper && ordering == Ordering::Equal) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        budget.poll()?;
        Ok(low)
    }
}
