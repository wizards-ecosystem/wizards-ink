use super::*;
use crate::check::effects::{EffectId, EffectSet};
use crate::compiler_control::materialize::{
    admit_collection_growth, copy_owned_text, push_prepaid, reserve_vec,
};
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthorityChange {
    Unchanged,
    Increased,
    Decreased,
    Mixed,
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CeilingChange {
    Unchanged,
    Widened,
    Narrowed,
    Mixed,
    Incomplete,
}

#[derive(Serialize)]
pub struct CeilingDelta {
    pub complete: bool,
    pub change: CeilingChange,
    pub added: Vec<NominalAuthority>,
    pub removed: Vec<NominalAuthority>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PublicCompatibility {
    Compatible,
    EffectBreaking,
    Unassessed,
    NotApplicable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionOverall {
    NoChange,
    Audit,
    Changed,
    Unassessed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionOutcome {
    Checked,
    Invalid,
}

#[derive(Serialize)]
pub struct TransitionProfile {
    pub accounting_version: u32,
    pub limits: CompilerLimits,
}

#[derive(Serialize)]
pub struct TransitionSource {
    pub module: String,
    pub file: String,
    pub source: String,
    pub revision: Option<u64>,
}

#[derive(Serialize)]
pub struct TransitionSourcePair {
    pub entry: String,
    pub file: String,
    pub base_revision: u64,
    pub before_offset: u32,
    pub after_offset: u32,
    pub replacement: String,
    pub context: Vec<TransitionSource>,
}

#[derive(Serialize)]
pub struct TransitionDeclaration {
    pub module: String,
    pub name: String,
    pub is_pub: bool,
    pub declared_at: Location,
    pub callable: CallableFacts,
    pub ground: Vec<NominalAuthority>,
    pub effective_bound: Vec<NominalAuthority>,
    pub forwarding_positions: Vec<u32>,
    pub cleanup_positions: Vec<u32>,
    pub nonescaping_positions: Vec<u32>,
}

#[derive(Serialize)]
pub struct TransitionSnapshot {
    pub outcome: TransitionOutcome,
    pub inference_complete: bool,
    pub diagnostics: Vec<FileDiagnostic>,
    pub declaration: Option<TransitionDeclaration>,
}

#[derive(Serialize)]
pub struct NominalAuthority {
    pub module: String,
    pub file: Option<String>,
    pub effect: String,
}

#[derive(Serialize)]
pub struct AuthorityDelta {
    pub complete: bool,
    pub change: AuthorityChange,
    pub added: Vec<NominalAuthority>,
    pub removed: Vec<NominalAuthority>,
}

#[derive(Serialize)]
pub struct PositionDelta {
    pub complete: bool,
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
}

#[derive(Serialize)]
pub struct TextDelta {
    pub complete: bool,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Serialize)]
pub struct OriginDelta {
    pub complete: bool,
    pub added: Vec<CaptureOrigin>,
    pub removed: Vec<CaptureOrigin>,
}

#[derive(Serialize)]
pub struct AuthorityTransition {
    pub source_pair: TransitionSourcePair,
    pub profile: TransitionProfile,
    pub before: TransitionSnapshot,
    pub after: TransitionSnapshot,
    pub assessed: bool,
    pub reason: Option<&'static str>,
    pub exercise: AuthorityDelta,
    pub ceiling: CeilingDelta,
    pub forwarding: PositionDelta,
    pub cleanup: PositionDelta,
    pub nonescaping: PositionDelta,
    pub behavior: TextDelta,
    pub provenance: OriginDelta,
    pub public_compatibility: PublicCompatibility,
    pub overall: TransitionOverall,
}

struct Candidate<'a>(Option<PreparedSessionEdit<'a>>);
impl Drop for Candidate<'_> {
    fn drop(&mut self) {
        if let Some(edit) = self.0.take() {
            edit.discard();
        }
    }
}

impl Session {
    /// Compares declaration names at byte offsets against a candidate that is never committed.
    pub fn authority_transition_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: &str,
        expected_revision: u64,
        before_offset: u32,
        after_offset: u32,
    ) -> Result<Box<AuthorityTransition>, CompilerError> {
        request.poll()?;
        if self.revision_with_request(request, file)? != Some(expected_revision) {
            return Err(request.fail(CompilerError::Invalidated));
        }
        let meter = request.control();
        let index = self
            .index_of_with_request(request, file)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        request.admit_source(&self.modules[index].path, source)?;
        let mut context = Vec::new();
        let mut capacity = 0;
        for (index, module) in self.modules.iter().enumerate() {
            meter.work(1)?;
            admit_aggregate_owner(meter)?;
            let row = TransitionSource {
                module: copy_owned_text(meter, &module.name)?,
                file: copy_owned_text(meter, &module.path)?,
                source: copy_owned_text(meter, &module.source)?,
                revision: self.revisions.get(index).copied(),
            };
            push_owner(request, &mut context, &mut capacity, row)?;
        }
        admit_aggregate_owner(meter)?;
        let source_pair = TransitionSourcePair {
            entry: copy_owned_text(meter, &self.modules[self.entry].path)?,
            file: copy_owned_text(meter, &self.modules[index].path)?,
            base_revision: expected_revision,
            before_offset,
            after_offset,
            replacement: copy_owned_text(meter, source)?,
            context,
        };
        let (before, before_id) = snapshot(self.view(), request, index, before_offset)?;
        let headers = self.checked.authority_headers(meter, &self.modules)?;
        let prepared = self
            .prepare_edit_with_request(request, file, source)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let candidate = Candidate(Some(prepared));
        let view = candidate.0.as_ref().expect("owned candidate").view();
        let result = (|| {
            let (after, after_id) = snapshot(view, request, index, after_offset)?;
            let next_headers = view.checked.authority_headers(meter, view.modules)?;
            let difference = headers.difference(meter, &next_headers);
            next_headers.retire(meter)?;
            let difference = difference?;
            let correspondence =
                difference.is_none() && before_id.is_some() && before_id == after_id;
            let reason = if difference.is_some() {
                difference
            } else if before_id.is_none() || after_id.is_none() {
                Some("selector is not one ordinary source function declaration name")
            } else if before_id != after_id {
                Some("selected declarations do not correspond")
            } else if before.outcome == TransitionOutcome::Invalid
                || after.outcome == TransitionOutcome::Invalid
            {
                Some("source diagnostics prevent a compatibility assessment")
            } else if !before.inference_complete || !after.inference_complete {
                Some("incomplete inference prevents a compatibility assessment")
            } else {
                None
            };
            classify(request, source_pair, before, after, reason, correspondence)
        })();
        drop(candidate);
        headers.retire(meter)?;
        request.poll()?;
        result
    }

    /// Converts zero-based UTF-16 coordinates under the same comparison request.
    pub fn authority_transition_utf16_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: &str,
        expected_revision: u64,
        before: At,
        after: At,
    ) -> Result<Box<AuthorityTransition>, CompilerError> {
        if self.revision_with_request(request, file)? != Some(expected_revision) {
            return Err(request.fail(CompilerError::Invalidated));
        }
        let index = self
            .index_of_with_request(request, file)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        request.admit_source(&self.modules[index].path, source)?;
        let positions = SourcePositions::new(request, &self.modules[index].source)?;
        let before_offset = positions.utf16_offset(before.line, before.column);
        positions.retire_with_request(request)?;
        let positions = SourcePositions::new(request, source)?;
        let after_offset = positions.utf16_offset(after.line, after.column);
        positions.retire_with_request(request)?;
        self.authority_transition_with_request(
            request,
            file,
            source,
            expected_revision,
            before_offset?.unwrap_or(u32::MAX),
            after_offset?.unwrap_or(u32::MAX),
        )
    }
}

fn snapshot(
    view: ProgramView<'_>,
    request: &CompilerRequest,
    module: usize,
    offset: u32,
) -> Result<(TransitionSnapshot, Option<usize>), CompilerError> {
    let meter = request.control();
    let diagnostics = view.diagnostics_with_request(request)?;
    let mut invalid = false;
    let mut recovery = false;
    for diagnostic in &diagnostics {
        meter.work(1)?;
        if diagnostic.diagnostic.severity == crate::diagnostics::Severity::Error {
            invalid = true;
            recovery |= !crate::authority::leaves_inference_complete(diagnostic.diagnostic.code);
        }
    }
    let mut selected = None;
    for (index, info) in view.checked.world.fns.iter().enumerate() {
        meter.work(1)?;
        if info.module.0 as usize != module + crate::check::world::STD_MODULES
            || info.conformance.is_some()
            || !matches!(info.site, ast::ItemId::Item(_))
            || offset < info.name_span.start
            || offset >= info.name_span.end
        {
            continue;
        }
        if selected.is_some() {
            selected = None;
            break;
        }
        selected = Some(index);
    }
    let declaration = selected
        .map(|index| {
            projection::Projection::run_view(view, request, |projection| {
                let info = &view.checked.world.fns[index];
                let summary = &view.checked.effects.fns[index];
                admit_aggregate_owner(meter)?;
                Ok(TransitionDeclaration {
                    module: copy_owned_text(meter, &view.modules[module].name)?,
                    name: copy_owned_text(meter, &info.name)?,
                    is_pub: info.is_pub,
                    declared_at: projection.locate(module, info.name_span)?,
                    callable: projection.function_facts(FnId(index as u32))?,
                    ground: atoms(request, view, &summary.ground)?,
                    effective_bound: atoms(
                        request,
                        view,
                        if info.uses_span.is_some() {
                            &info.declared_effects
                        } else {
                            &summary.ground
                        },
                    )?,
                    forwarding_positions: copy_positions(request, summary.params.iter().copied())?,
                    cleanup_positions: copy_positions(
                        request,
                        summary.cleanup_params.iter().copied(),
                    )?,
                    nonescaping_positions: copy_positions(
                        request,
                        info.params.iter().enumerate().filter_map(|(index, param)| {
                            (matches!(param.ty, Ty::Fn(..)) && param.nonescaping)
                                .then_some(index as u32)
                        }),
                    )?,
                })
            })
        })
        .transpose()?;
    let inference_complete = !recovery && declaration.as_ref().is_some_and(|d| !d.callable.unknown);
    admit_aggregate_owner(meter)?;
    Ok((
        TransitionSnapshot {
            outcome: if invalid {
                TransitionOutcome::Invalid
            } else {
                TransitionOutcome::Checked
            },
            inference_complete,
            diagnostics,
            declaration,
        },
        selected,
    ))
}

fn copy_positions(
    request: &CompilerRequest,
    values: impl Iterator<Item = u32>,
) -> Result<Vec<u32>, CompilerError> {
    let meter = request.control();
    let mut output = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        push_value(request, &mut output, &mut capacity, value)?;
    }
    meter.sort(u64_len(meter, output.len())?, 0)?;
    output.sort_unstable();
    Ok(output)
}

fn push_value<T>(
    request: &CompilerRequest,
    output: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let meter = request.control();
    let needed = output
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    admit_collection_growth(meter, *capacity, needed)?;
    reserve_vec(meter, output, capacity, needed)?;
    meter.admit_retirement(1)?;
    meter.work(1)?;
    output.push(value);
    Ok(())
}

fn push_owner<T>(
    request: &CompilerRequest,
    output: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    request.control().admit_retirement(1)?;
    push_prepaid(request.control(), output, capacity, value)
}

fn atoms(
    request: &CompilerRequest,
    view: ProgramView<'_>,
    set: &EffectSet,
) -> Result<Vec<NominalAuthority>, CompilerError> {
    let meter = request.control();
    let effects = &view.checked.world.effects;
    let mut pending = Vec::<EffectId>::new();
    let mut pending_capacity = 0;
    let mut output = Vec::<NominalAuthority>::new();
    let mut capacity = 0;
    for id in set.iter() {
        push_value(request, &mut pending, &mut pending_capacity, id)?;
    }
    while let Some(id) = pending.pop() {
        meter.work(2)?;
        if !effects.is_declared(id) {
            for child in effects.children(id) {
                meter.work(1)?;
                push_value(request, &mut pending, &mut pending_capacity, *child)?;
            }
            continue;
        }
        let owner = effects.declaration_owner(id).map(|(module, _)| module);
        let owner_index = owner
            .and_then(|module| (module.0 as usize).checked_sub(crate::check::world::STD_MODULES));
        let module = owner
            .map(|module| view.checked.world.module(module).name.as_str())
            .unwrap_or("std");
        let file = owner_index
            .and_then(|index| view.modules.get(index))
            .map(|module| module.path.as_str());
        let effect = effects.path(id);
        let mut duplicate = false;
        for row in &output {
            meter.work(1)?;
            if text_eq(meter, &row.module, module)?
                && optional_text_eq(meter, row.file.as_deref(), file)?
                && text_eq(meter, &row.effect, effect)?
            {
                duplicate = true;
                break;
            }
        }
        if !duplicate {
            admit_aggregate_owner(meter)?;
            let row = NominalAuthority {
                module: copy_owned_text(meter, module)?,
                file: file.map(|file| copy_owned_text(meter, file)).transpose()?,
                effect: copy_owned_text(meter, effect)?,
            };
            push_owner(request, &mut output, &mut capacity, row)?;
        }
    }
    crate::compiler_control::materialize::retire_collection(
        meter,
        pending.iter(),
        pending_capacity != 0,
        |meter, _| meter.work(1),
    )?;
    Ok(output)
}

fn optional_text_eq(
    meter: &dyn Budget,
    left: Option<&str>,
    right: Option<&str>,
) -> Result<bool, CompilerError> {
    match (left, right) {
        (Some(left), Some(right)) => text_eq(meter, left, right),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn nominal_eq(
    meter: &dyn Budget,
    left: &NominalAuthority,
    right: &NominalAuthority,
) -> Result<bool, CompilerError> {
    Ok(text_eq(meter, &left.module, &right.module)?
        && optional_text_eq(meter, left.file.as_deref(), right.file.as_deref())?
        && text_eq(meter, &left.effect, &right.effect)?)
}

fn copy_atom(
    request: &CompilerRequest,
    row: &NominalAuthority,
) -> Result<NominalAuthority, CompilerError> {
    let meter = request.control();
    admit_aggregate_owner(meter)?;
    Ok(NominalAuthority {
        module: copy_owned_text(meter, &row.module)?,
        file: row
            .file
            .as_deref()
            .map(|file| copy_owned_text(meter, file))
            .transpose()?,
        effect: copy_owned_text(meter, &row.effect)?,
    })
}

fn difference<T>(
    request: &CompilerRequest,
    left: &[T],
    right: &[T],
    equal: impl Fn(&T, &T) -> Result<bool, CompilerError>,
    copy: impl Fn(&T) -> Result<T, CompilerError>,
) -> Result<Vec<T>, CompilerError> {
    let meter = request.control();
    let mut output = Vec::new();
    let mut capacity = 0;
    for row in left {
        meter.work(1)?;
        let mut found = false;
        for candidate in right {
            meter.work(1)?;
            if equal(row, candidate)? {
                found = true;
                break;
            }
        }
        if !found {
            let row = copy(row)?;
            push_owner(request, &mut output, &mut capacity, row)?;
        }
    }
    Ok(output)
}

fn authority_delta(
    request: &CompilerRequest,
    before: &[NominalAuthority],
    after: &[NominalAuthority],
    complete: bool,
) -> Result<AuthorityDelta, CompilerError> {
    let meter = request.control();
    let added = difference(
        request,
        after,
        before,
        |a, b| nominal_eq(meter, a, b),
        |row| copy_atom(request, row),
    )?;
    let removed = difference(
        request,
        before,
        after,
        |a, b| nominal_eq(meter, a, b),
        |row| copy_atom(request, row),
    )?;
    let change = if !complete {
        AuthorityChange::Incomplete
    } else {
        match (added.is_empty(), removed.is_empty()) {
            (true, true) => AuthorityChange::Unchanged,
            (false, true) => AuthorityChange::Increased,
            (true, false) => AuthorityChange::Decreased,
            (false, false) => AuthorityChange::Mixed,
        }
    };
    admit_aggregate_owner(meter)?;
    Ok(AuthorityDelta {
        complete,
        change,
        added,
        removed,
    })
}

fn position_delta(
    request: &CompilerRequest,
    before: &[u32],
    after: &[u32],
    complete: bool,
) -> Result<PositionDelta, CompilerError> {
    let equal = |a: &u32, b: &u32| Ok(a == b);
    let copy = |row: &u32| Ok(*row);
    let added = difference(request, after, before, equal, copy)?;
    let removed = difference(request, before, after, equal, copy)?;
    admit_aggregate_owner(request.control())?;
    Ok(PositionDelta {
        complete,
        added,
        removed,
    })
}

fn classify(
    request: &CompilerRequest,
    source_pair: TransitionSourcePair,
    before: TransitionSnapshot,
    after: TransitionSnapshot,
    reason: Option<&'static str>,
    correspondence: bool,
) -> Result<Box<AuthorityTransition>, CompilerError> {
    let meter = request.control();
    let selected = before.declaration.as_ref().zip(after.declaration.as_ref());
    let complete = reason.is_none();
    let (
        old_ground,
        new_ground,
        old_bound,
        new_bound,
        old_forward,
        new_forward,
        old_cleanup,
        new_cleanup,
        old_behavior,
        new_behavior,
        old_origins,
        new_origins,
    ) = match selected {
        Some((old, new)) => (
            old.ground.as_slice(),
            new.ground.as_slice(),
            old.effective_bound.as_slice(),
            new.effective_bound.as_slice(),
            old.forwarding_positions.as_slice(),
            new.forwarding_positions.as_slice(),
            old.cleanup_positions.as_slice(),
            new.cleanup_positions.as_slice(),
            old.callable.behavior.as_slice(),
            new.callable.behavior.as_slice(),
            old.callable.origins.as_slice(),
            new.callable.origins.as_slice(),
        ),
        None => (
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
            &[][..],
        ),
    };
    let exercise_complete = correspondence
        && before.inference_complete
        && after.inference_complete
        && selected.is_some();
    let exercise = authority_delta(request, old_ground, new_ground, exercise_complete)?;
    let bound = authority_delta(request, old_bound, new_bound, complete)?;
    let ceiling = CeilingDelta {
        complete: bound.complete,
        change: match bound.change {
            AuthorityChange::Unchanged => CeilingChange::Unchanged,
            AuthorityChange::Increased => CeilingChange::Widened,
            AuthorityChange::Decreased => CeilingChange::Narrowed,
            AuthorityChange::Mixed => CeilingChange::Mixed,
            AuthorityChange::Incomplete => CeilingChange::Incomplete,
        },
        added: bound.added,
        removed: bound.removed,
    };
    let forwarding = position_delta(request, old_forward, new_forward, exercise_complete)?;
    let cleanup = position_delta(request, old_cleanup, new_cleanup, exercise_complete)?;
    let (old_nonescaping, new_nonescaping) = selected
        .map(|(old, new)| {
            (
                old.nonescaping_positions.as_slice(),
                new.nonescaping_positions.as_slice(),
            )
        })
        .unwrap_or((&[], &[]));
    let nonescaping = position_delta(request, old_nonescaping, new_nonescaping, exercise_complete)?;
    let added = difference(
        request,
        new_behavior,
        old_behavior,
        |a, b| text_eq(meter, a, b),
        |row| copy_owned_text(meter, row),
    )?;
    let removed = difference(
        request,
        old_behavior,
        new_behavior,
        |a, b| text_eq(meter, a, b),
        |row| copy_owned_text(meter, row),
    )?;
    admit_aggregate_owner(meter)?;
    let behavior = TextDelta {
        complete: exercise_complete,
        added,
        removed,
    };
    let origin_eq = |a: &CaptureOrigin, b: &CaptureOrigin| {
        Ok(text_eq(meter, &a.module, &b.module)?
            && text_eq(meter, &a.effect, &b.effect)?
            && text_eq(meter, &a.provenance, &b.provenance)?)
    };
    let origin_copy = |row: &CaptureOrigin| {
        admit_aggregate_owner(meter)?;
        Ok(CaptureOrigin {
            module: copy_owned_text(meter, &row.module)?,
            effect: copy_owned_text(meter, &row.effect)?,
            provenance: copy_owned_text(meter, &row.provenance)?,
        })
    };
    let added = difference(request, new_origins, old_origins, origin_eq, origin_copy)?;
    let removed = difference(request, old_origins, new_origins, origin_eq, origin_copy)?;
    admit_aggregate_owner(meter)?;
    let provenance = OriginDelta {
        complete: exercise_complete,
        added,
        removed,
    };
    let public_compatibility = if selected.is_some_and(|(old, new)| !old.is_pub && !new.is_pub) {
        PublicCompatibility::NotApplicable
    } else if !complete {
        PublicCompatibility::Unassessed
    } else if !ceiling.added.is_empty() {
        PublicCompatibility::EffectBreaking
    } else {
        PublicCompatibility::Compatible
    };
    let mut written_changed = false;
    if let Some((old, new)) = selected {
        written_changed = old.callable.declared.is_some() != new.callable.declared.is_some();
        if let Some((old, new)) = old
            .callable
            .declared
            .as_ref()
            .zip(new.callable.declared.as_ref())
        {
            written_changed |= old.len() != new.len();
            for (old, new) in old.iter().zip(new) {
                written_changed |= !text_eq(meter, old, new)?;
            }
        }
    }
    let other_changed = written_changed
        || !forwarding.added.is_empty()
        || !forwarding.removed.is_empty()
        || !cleanup.added.is_empty()
        || !cleanup.removed.is_empty()
        || !nonescaping.added.is_empty()
        || !nonescaping.removed.is_empty()
        || !behavior.added.is_empty()
        || !behavior.removed.is_empty()
        || !provenance.added.is_empty()
        || !provenance.removed.is_empty();
    let overall = if !complete {
        TransitionOverall::Unassessed
    } else if exercise.change == AuthorityChange::Unchanged
        && ceiling.change == CeilingChange::Unchanged
        && !other_changed
    {
        TransitionOverall::NoChange
    } else if ceiling.change == CeilingChange::Unchanged
        && exercise.change == AuthorityChange::Increased
    {
        TransitionOverall::Audit
    } else {
        TransitionOverall::Changed
    };
    admit_aggregate_owner(meter)?;
    let profile = TransitionProfile {
        accounting_version: ACCOUNTING_VERSION,
        limits: meter.limits(),
    };
    admit_aggregate_owner(meter)?;
    meter.admit_retirement(1)?;
    meter.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
    let owner = crate::compiler_control::allocation::prepare_box(meter)?;
    Ok(owner.write(AuthorityTransition {
        source_pair,
        profile,
        before,
        after,
        assessed: complete,
        reason,
        exercise,
        ceiling,
        forwarding,
        cleanup,
        nonescaping,
        behavior,
        provenance,
        public_compatibility,
        overall,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_candidate_is_discarded_on_cancel_allocation_and_unwind() {
        let before = "pub fn answer() -> Int { 1 }\n";
        let after = "pub fn answer() -> Int { 2 }\n";
        let initial = CompilerRequest::new(CompilerProfile::default());
        let mut session = Session::from_buffer_with_request(&initial, "main.wzi", before).unwrap();
        initial.try_publish().unwrap();
        drop(initial);
        let retained = session.retained();
        for stop in ["cancel", "allocation", "panic"] {
            let request = CompilerRequest::new(CompilerProfile::default());
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let candidate = Candidate(Some(
                    session
                        .prepare_edit_with_request(&request, "main.wzi", after)
                        .unwrap()
                        .unwrap(),
                ));
                assert_eq!(
                    candidate.0.as_ref().unwrap().view().modules[0].source,
                    after
                );
                match stop {
                    "cancel" => {
                        request.cancel_handle().cancel();
                    }
                    "allocation" => {
                        request.fail(CompilerError::AllocationFailed);
                    }
                    _ => panic!("candidate projection panic"),
                }
                drop(candidate);
            }));
            assert_eq!(result.is_err(), stop == "panic");
            drop(request);
            assert_eq!(session.modules[0].source, before);
            assert_eq!(session.revision("main.wzi").unwrap(), Some(0));
            assert_eq!(session.retained().semantic, retained.semantic);
            assert_eq!(session.retained().arenas.sources, retained.arenas.sources);
            assert_eq!(session.retained().arenas.programs, retained.arenas.programs);
            assert!(
                session
                    .effects()
                    .unwrap()
                    .iter()
                    .any(|row| row.function == "answer")
            );
        }
    }
}
