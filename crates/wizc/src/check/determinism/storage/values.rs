use std::cmp::Ordering;
use std::ops::Range;

use crate::check::determinism::{LoopAt, Site};
use crate::check::transaction::retire::{self, Retirement};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;

use super::paths::{index_cmp, projection_cmp};
use super::{
    CanonicalCandidates, ChannelId, ContextId, IndexKey, KnownChannel, PathId, Projection, Segment,
    Stack, ValueBuild, ValueId, ValueListId, ValueRecord, Workspace,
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
        let extends = extends_sorted_tail(
            budget,
            value.unknown,
            &self.unknown_paths.values,
            path,
            |previous, path| self.path_cmp(budget, previous, path),
        )?;
        if !extends {
            return Ok(());
        }
        self.append_built_unknown(budget, value, path)
    }

    pub(in crate::check::determinism) fn finish_value_build(
        &mut self,
        budget: &dyn Budget,
        ValueBuild { known, unknown }: ValueBuild,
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
        let mut cursor = (0usize, 0usize);
        while let Some(candidate) = next_merged(
            budget,
            self.known_slice(left.known),
            self.known_slice(right.known),
            &mut cursor,
            |left, right| self.known_cmp(budget, left, right),
        )? {
            self.append_built_known(budget, &mut value, candidate)?;
        }
        let mut cursor = (0usize, 0usize);
        while let Some(candidate) = next_merged(
            budget,
            self.unknown_slice(left.unknown),
            self.unknown_slice(right.unknown),
            &mut cursor,
            |left, right| self.path_cmp(budget, left, right),
        )? {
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
        self.collect_from_candidates(budget, |workspace, known, unknown| {
            for index in 0..record.known.len {
                budget.work(1)?;
                let mut entry = workspace.known_channels.values[record.known.start + index];
                let Some(first) = workspace.path_first(entry.path) else {
                    continue;
                };
                if projections_overlap(budget, first, projection)? {
                    entry.path = workspace.path_tail(entry.path);
                    known.push(budget, entry)?;
                }
            }
            for index in 0..record.unknown.len {
                budget.work(1)?;
                let path = workspace.unknown_paths.values[record.unknown.start + index];
                match workspace.path_first(path) {
                    None => unknown.push(budget, None)?,
                    Some(first) if projections_overlap(budget, first, projection)? => {
                        unknown.push(budget, workspace.path_tail(path))?;
                    }
                    Some(_) => {}
                }
            }
            Ok(())
        })
    }

    pub(in crate::check::determinism) fn value_join_list(
        &mut self,
        budget: &dyn Budget,
        values: ValueListId,
    ) -> Result<ValueId, CompilerError> {
        self.collect_from_candidates(budget, |workspace, known, unknown| {
            for index in 0..values.len() {
                budget.work(1)?;
                let value = workspace
                    .value_list_get(budget, values, index)?
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                if let Some(record) = workspace.value_record(value) {
                    for index in 0..record.known.len {
                        budget.work(1)?;
                        known.push(
                            budget,
                            workspace.known_channels.values[record.known.start + index],
                        )?;
                    }
                    for index in 0..record.unknown.len {
                        budget.work(1)?;
                        unknown.push(
                            budget,
                            workspace.unknown_paths.values[record.unknown.start + index],
                        )?;
                    }
                }
            }
            Ok(())
        })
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
        self.collect_from_candidates(budget, |workspace, known, unknown| {
            let precise = workspace.path_precise(budget, path)?;
            if let Some(record) = workspace.value_record(base) {
                for index in 0..record.known.len {
                    budget.work(1)?;
                    let entry = workspace.known_channels.values[record.known.start + index];
                    if !precise || !workspace.path_starts_with(budget, entry.path, path)? {
                        known.push(budget, entry)?;
                    }
                }
                for index in 0..record.unknown.len {
                    budget.work(1)?;
                    let candidate = workspace.unknown_paths.values[record.unknown.start + index];
                    if !precise || !workspace.path_starts_with(budget, candidate, path)? {
                        unknown.push(budget, candidate)?;
                    }
                }
            }
            if let Some(record) = workspace.value_record(replacement) {
                for index in 0..record.known.len {
                    budget.work(1)?;
                    let mut entry = workspace.known_channels.values[record.known.start + index];
                    entry.path = workspace.path_concat(budget, path, entry.path)?;
                    known.push(budget, entry)?;
                }
                for index in 0..record.unknown.len {
                    budget.work(1)?;
                    let candidate = workspace.unknown_paths.values[record.unknown.start + index];
                    let prefixed = workspace.path_concat(budget, path, candidate)?;
                    unknown.push(budget, prefixed)?;
                }
            }
            Ok(())
        })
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

    pub(in crate::check::determinism) fn value_covers(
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
        Ok(sorted_covers(
            budget,
            self.known_slice(wide.known),
            self.known_slice(narrow.known),
            |held, entry| self.known_cmp(budget, held, entry),
        )? && sorted_covers(
            budget,
            wide_unknown,
            self.unknown_slice(narrow.unknown),
            |held, path| self.path_cmp(budget, held, path),
        )?)
    }

    /// Whether `value` holds a channel allocated under the call `context`.
    pub(in crate::check::determinism) fn value_fresh_in(
        &self,
        budget: &dyn Budget,
        value: ValueId,
        context: ContextId,
    ) -> Result<bool, CompilerError> {
        let Some(record) = self.value_record(value) else {
            return Ok(false);
        };
        for known in self.known_slice(record.known) {
            budget.work(1)?;
            if let ChannelId::Created {
                context: created, ..
            } = known.id
                && self.context_extends(budget, created, context)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn push_loop_channels(
        &self,
        budget: &dyn Budget,
        value: ValueId,
        of: LoopAt,
        held: &mut Stack<ChannelId>,
    ) -> Result<(), CompilerError> {
        let Some(record) = self.value_record(value) else {
            return Ok(());
        };
        for known in self.known_slice(record.known) {
            budget.work(1)?;
            if self.loop_fresh(budget, known.id, of)? {
                held.push(budget, known.id)?;
            }
        }
        Ok(())
    }

    fn push_built_known(
        &mut self,
        budget: &dyn Budget,
        value: &mut ValueBuild,
        channel: KnownChannel,
    ) -> Result<(), CompilerError> {
        let extends = extends_sorted_tail(
            budget,
            value.known,
            &self.known_channels.values,
            channel,
            |previous, channel| self.known_cmp(budget, previous, channel),
        )?;
        if !extends {
            return Ok(());
        }
        self.append_built_known(budget, value, channel)
    }

    fn known_slice(&self, segment: Segment) -> &[KnownChannel] {
        &self.known_channels.values[segment.start..segment.start + segment.len]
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

    fn unknown_slice(&self, segment: Segment) -> &[PathId] {
        &self.unknown_paths.values[segment.start..segment.start + segment.len]
    }

    fn value_projected_exact(
        &mut self,
        budget: &dyn Budget,
        record: ValueRecord,
        projection: Projection<'paths>,
    ) -> Result<ValueId, CompilerError> {
        let known = self.projection_range(
            budget,
            self.known_slice(record.known),
            |entry| entry.path,
            projection,
        )?;
        let unknown = self.projection_range(
            budget,
            self.unknown_slice(record.unknown),
            |path| path,
            projection,
        )?;
        let mut projected = self.begin_value();
        for index in known {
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
        for index in unknown {
            budget.work(1)?;
            let path = self.path_tail(self.unknown_paths.values[record.unknown.start + index]);
            if direct_unknown && path.is_none() {
                continue;
            }
            self.append_built_unknown(budget, &mut projected, path)?;
        }
        self.finish_value_build(budget, projected)
    }

    fn collect_from_candidates(
        &mut self,
        budget: &dyn Budget,
        collect: impl FnOnce(
            &mut Self,
            &mut CanonicalCandidates<KnownChannel>,
            &mut CanonicalCandidates<PathId>,
        ) -> Result<(), CompilerError>,
    ) -> Result<ValueId, CompilerError> {
        let mut known = CanonicalCandidates::new(budget)?;
        let mut unknown = match CanonicalCandidates::new(budget) {
            Ok(unknown) => unknown,
            Err(error) => return known.finish(budget, Err(error)),
        };
        let result = collect(self, &mut known, &mut unknown)
            .and_then(|()| self.publish_value_candidates(budget, &mut known, &mut unknown));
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

    fn projection_range<T: Copy>(
        &self,
        budget: &dyn Budget,
        entries: &[T],
        path_of: impl Fn(T) -> PathId,
        projection: Projection<'paths>,
    ) -> Result<Range<usize>, CompilerError> {
        let start = self.projection_bound(budget, entries, &path_of, projection, false)?;
        let end = self.projection_bound(budget, entries, &path_of, projection, true)?;
        Ok(start..end)
    }

    fn publish_value_candidates(
        &mut self,
        budget: &dyn Budget,
        known: &mut CanonicalCandidates<KnownChannel>,
        unknown: &mut CanonicalCandidates<PathId>,
    ) -> Result<ValueId, CompilerError> {
        self.canonicalize_value_candidates(budget, known, unknown)?;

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

        let (known_start, known_capacity) =
            self.known_channels.reserve_tail(budget, known.len())?;
        let (unknown_start, unknown_capacity) =
            self.unknown_paths.reserve_tail(budget, unknown.len())?;
        let (value_index, value_capacity) = self.values.reserve_tail(budget, 1)?;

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

    fn projection_bound<T: Copy>(
        &self,
        budget: &dyn Budget,
        entries: &[T],
        path_of: &impl Fn(T) -> PathId,
        projection: Projection<'paths>,
        upper: bool,
    ) -> Result<usize, CompilerError> {
        let mut low = 0usize;
        let mut high = entries.len();
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            let ordering = match self.path_first(path_of(entries[middle])) {
                Some(first) => projection_cmp(budget, first, projection)?,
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

    fn canonicalize_value_candidates(
        &self,
        budget: &dyn Budget,
        known: &mut CanonicalCandidates<KnownChannel>,
        unknown: &mut CanonicalCandidates<PathId>,
    ) -> Result<(), CompilerError> {
        known.sort_by(budget, |left, right| self.known_cmp(budget, left, right))?;
        unknown.sort_by(budget, |left, right| self.path_cmp(budget, left, right))?;
        known.dedup_by(budget, |left, right| {
            Ok(self.known_cmp(budget, left, right)? == Ordering::Equal)
        })?;
        unknown.dedup_by(budget, |left, right| {
            Ok(self.path_cmp(budget, left, right)? == Ordering::Equal)
        })
    }
}

fn extends_sorted_tail<T: Copy>(
    budget: &dyn Budget,
    segment: Segment,
    tail: &[T],
    item: T,
    compare: impl FnOnce(T, T) -> Result<Ordering, CompilerError>,
) -> Result<bool, CompilerError> {
    let end = segment.end(budget)?;
    if end != tail.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    if segment.len == 0 {
        return Ok(true);
    }
    match compare(tail[end - 1], item)? {
        Ordering::Less => Ok(true),
        Ordering::Equal => {
            budget.poll()?;
            Ok(false)
        }
        Ordering::Greater => Err(budget.stop_error(CompilerError::Invalidated)),
    }
}

fn next_merged<T: Copy>(
    budget: &dyn Budget,
    left: &[T],
    right: &[T],
    (left_at, right_at): &mut (usize, usize),
    mut compare: impl FnMut(T, T) -> Result<Ordering, CompilerError>,
) -> Result<Option<T>, CompilerError> {
    let left_next = left.get(*left_at).copied();
    let right_next = right.get(*right_at).copied();
    if left_next.is_none() && right_next.is_none() {
        return Ok(None);
    }
    budget.work(1)?;
    let ordering = match (left_next, right_next) {
        (Some(left), Some(right)) => compare(left, right)?,
        (Some(_), None) => Ordering::Less,
        _ => Ordering::Greater,
    };
    if ordering != Ordering::Greater {
        *left_at += 1;
    }
    if ordering != Ordering::Less {
        *right_at += 1;
    }
    Ok(if ordering == Ordering::Greater {
        right_next
    } else {
        left_next
    })
}

fn projections_overlap(
    budget: &dyn Budget,
    left: Projection<'_>,
    right: Projection<'_>,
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
                Ok(index_cmp(budget, left, right)? == Ordering::Equal)
            }
        }
        (Projection::TaskResult, Projection::TaskResult) => Ok(true),
        _ => Ok(false),
    }
}

fn sorted_covers<T: Copy>(
    budget: &dyn Budget,
    wide: &[T],
    narrow: &[T],
    mut compare: impl FnMut(T, T) -> Result<Ordering, CompilerError>,
) -> Result<bool, CompilerError> {
    let mut at = 0usize;
    for &entry in narrow {
        loop {
            budget.work(1)?;
            let Some(&held) = wide.get(at) else {
                return Ok(false);
            };
            match compare(held, entry)? {
                Ordering::Less => at += 1,
                Ordering::Equal => break,
                Ordering::Greater => return Ok(false),
            }
        }
    }
    Ok(true)
}
