use std::fmt;

use crate::check::effects::{EffectId, EffectSet};
use crate::check::types::Ty;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, admit_collection_growth, copy_prepaid_text, next_len,
    push_admitting_shell, reserve_vec, text_eq, u64_len,
};
use crate::compiler_control::{
    ACCOUNTING_VERSION, CompilerControl, CompilerError, CompilerLimits, CompilerRequest,
};
use wizir::ids::FnId;

use super::interface::Verdict;
use super::{
    At, CallableFacts, CaptureOrigin, FileDiagnostic, Location, PreparedSessionEdit, ProgramView,
    Session, SourcePositions, projection,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthorityChange {
    Unchanged,
    Increased,
    Decreased,
    Mixed,
    Incomplete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CeilingChange {
    Unchanged,
    Widened,
    Narrowed,
    Mixed,
    Incomplete,
}

#[derive(Debug, serde::Serialize)]
pub struct CeilingDelta {
    pub complete: bool,
    pub change: CeilingChange,
    pub added: Vec<NominalAuthority>,
    pub removed: Vec<NominalAuthority>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PublicCompatibility {
    Assessed(Verdict),
    Unassessed,
    NotApplicable,
}

impl fmt::Display for PublicCompatibility {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Assessed(verdict) => verdict.fmt(formatter),
            Self::Unassessed => formatter.write_str("unassessed"),
            Self::NotApplicable => formatter.write_str("not-applicable"),
        }
    }
}

impl serde::Serialize for PublicCompatibility {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionOverall {
    NoChange,
    Audit,
    Changed,
    Unassessed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionOutcome {
    Checked,
    Invalid,
}

#[derive(Debug, serde::Serialize)]
pub struct TransitionProfile {
    pub accounting_version: u32,
    pub limits: CompilerLimits,
}

#[derive(Debug, serde::Serialize)]
pub struct TransitionSource {
    pub module: String,
    pub file: String,
    pub source: String,
    pub revision: Option<u64>,
}

#[derive(Debug, serde::Serialize)]
pub struct TransitionSourcePair {
    pub entry: String,
    pub file: String,
    pub base_revision: u64,
    pub before_offset: u32,
    pub after_offset: u32,
    pub replacement: String,
    pub context: Vec<TransitionSource>,
}

#[derive(Debug, serde::Serialize)]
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

#[derive(Debug, serde::Serialize)]
pub struct TransitionSnapshot {
    pub outcome: TransitionOutcome,
    pub inference_complete: bool,
    pub diagnostics: Vec<FileDiagnostic>,
    pub declaration: Option<TransitionDeclaration>,
}

#[derive(Debug, serde::Serialize)]
pub struct NominalAuthority {
    pub module: String,
    pub file: Option<String>,
    pub effect: String,
}

#[derive(Debug, serde::Serialize)]
pub struct AuthorityDelta {
    pub complete: bool,
    pub change: AuthorityChange,
    pub added: Vec<NominalAuthority>,
    pub removed: Vec<NominalAuthority>,
}

#[derive(Debug, serde::Serialize)]
pub struct PositionDelta {
    pub complete: bool,
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
}

#[derive(Debug, serde::Serialize)]
pub struct TextDelta {
    pub complete: bool,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
pub struct OriginDelta {
    pub complete: bool,
    pub added: Vec<CaptureOrigin>,
    pub removed: Vec<CaptureOrigin>,
}

#[derive(Debug, serde::Serialize)]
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

struct Candidate<'edit>(Option<PreparedSessionEdit<'edit>>);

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
                module: copy_prepaid_text(meter, &module.name)?,
                file: copy_prepaid_text(meter, &module.path)?,
                source: copy_prepaid_text(meter, &module.source)?,
                revision: self.revisions.get(index).copied(),
            };
            push_owner(request, &mut context, &mut capacity, row)?;
        }
        admit_aggregate_owner(meter)?;
        let source_pair = TransitionSourcePair {
            entry: copy_prepaid_text(meter, &self.modules[self.entry].path)?,
            file: copy_prepaid_text(meter, &self.modules[index].path)?,
            base_revision: expected_revision,
            before_offset,
            after_offset,
            replacement: copy_prepaid_text(meter, source)?,
            context,
        };
        charge_version(meter, self.view())?;
        let (before, before_id) = snapshot(self.view(), request, index, before_offset)?;
        let headers = self.checked.authority_headers(meter, &self.modules)?;
        let prepared = self
            .prepare_edit_with_request(request, file, source)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let candidate = Candidate(Some(prepared));
        let view = candidate.0.as_ref().expect("owned candidate").view();
        let result = (|| {
            charge_version(meter, view)?;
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
            analyze_transition(request, source_pair, before, after, reason, correspondence)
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

fn push_owner<T>(
    request: &CompilerRequest,
    output: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    request.control().admit_retirement(1)?;
    push_admitting_shell(request.control(), output, capacity, value)
}

/// Each snapshot holds one version's diagnostics, reused or checked, so each is counted alone for what it holds.
fn charge_version(meter: &CompilerControl, view: ProgramView<'_>) -> Result<(), CompilerError> {
    crate::project::charge_shown_diagnostics(meter, view.modules, view.checked)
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
    let selected = selected_declaration(meter, view, module, offset)?;
    let declaration = selected
        .map(|index| transition_declaration(view, request, module, index))
        .transpose()?;
    let inference_complete = !recovery
        && declaration
            .as_ref()
            .is_some_and(|declaration| !declaration.callable.unknown);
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

fn analyze_transition(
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
    let exercise_complete = correspondence
        && before.inference_complete
        && after.inference_complete
        && selected.is_some();
    let (old, new) = old_and_new(selected, |declaration| declaration.ground.as_slice());
    let exercise = authority_delta(request, old, new, exercise_complete)?;
    let (old, new) = old_and_new(selected, |declaration| {
        declaration.effective_bound.as_slice()
    });
    let ceiling = ceiling_delta(authority_delta(request, old, new, complete)?);
    let (old, new) = old_and_new(selected, |declaration| {
        declaration.forwarding_positions.as_slice()
    });
    let forwarding = position_delta(request, old, new, exercise_complete)?;
    let (old, new) = old_and_new(selected, |declaration| {
        declaration.cleanup_positions.as_slice()
    });
    let cleanup = position_delta(request, old, new, exercise_complete)?;
    let (old, new) = old_and_new(selected, |declaration| {
        declaration.nonescaping_positions.as_slice()
    });
    let nonescaping = position_delta(request, old, new, exercise_complete)?;
    let (old, new) = old_and_new(selected, |declaration| {
        declaration.callable.behavior.as_slice()
    });
    let behavior = behavior_delta(request, old, new, exercise_complete)?;
    let (old, new) = old_and_new(selected, |declaration| {
        declaration.callable.origins.as_slice()
    });
    let provenance = provenance_delta(request, old, new, exercise_complete)?;
    let public_compatibility = public_compatibility_of(selected, complete, &ceiling);
    let other_changed = written_clause_changed(meter, selected)?
        || delta_changed(&forwarding.added, &forwarding.removed)
        || delta_changed(&cleanup.added, &cleanup.removed)
        || delta_changed(&nonescaping.added, &nonescaping.removed)
        || delta_changed(&behavior.added, &behavior.removed)
        || delta_changed(&provenance.added, &provenance.removed);
    let overall = transition_overall(complete, exercise.change, ceiling.change, other_changed);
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

fn selected_declaration(
    meter: &CompilerControl,
    view: ProgramView<'_>,
    module: usize,
    offset: u32,
) -> Result<Option<usize>, CompilerError> {
    let ast = view.modules[module].ast();
    let mut selected = None;
    for (index, info) in view.checked.world.fns.iter().enumerate() {
        meter.work(1)?;
        if info.module != super::module_id(module)
            || info.conformance.is_some()
            || !matches!(info.site, wizir::ids::ItemId::Item(_))
            || ast.is_generated_expr(info.body)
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
    Ok(selected)
}

fn transition_declaration(
    view: ProgramView<'_>,
    request: &CompilerRequest,
    module: usize,
    index: usize,
) -> Result<TransitionDeclaration, CompilerError> {
    let meter = request.control();
    projection::Projection::run_view(view, request, |projection| {
        let info = &view.checked.world.fns[index];
        let summary = &view.checked.effects.fns[index];
        admit_aggregate_owner(meter)?;
        Ok(TransitionDeclaration {
            module: copy_prepaid_text(meter, &view.modules[module].name)?,
            name: copy_prepaid_text(meter, &info.name)?,
            is_pub: info.public,
            declared_at: projection.locate(module, info.name_span)?,
            callable: projection.function_facts(FnId(index as u32))?,
            ground: nominal_authorities(request, view, &summary.ground)?,
            effective_bound: nominal_authorities(
                request,
                view,
                if info.uses_span.is_some() {
                    &info.declared_effects
                } else {
                    &summary.ground
                },
            )?,
            forwarding_positions: copy_positions(request, summary.params.iter().copied())?,
            cleanup_positions: copy_positions(request, summary.cleanup_params.iter().copied())?,
            nonescaping_positions: copy_positions(
                request,
                info.params.iter().enumerate().filter_map(|(index, param)| {
                    (matches!(param.ty, Ty::Fn(..)) && param.nonescaping).then_some(index as u32)
                }),
            )?,
        })
    })
}

fn old_and_new<'declaration, T>(
    selected: Option<(
        &'declaration TransitionDeclaration,
        &'declaration TransitionDeclaration,
    )>,
    rows: impl Fn(&'declaration TransitionDeclaration) -> &'declaration [T],
) -> (&'declaration [T], &'declaration [T]) {
    selected.map_or((&[], &[]), |(old, new)| (rows(old), rows(new)))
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
        |left, right| nominal_eq(meter, left, right),
        |row| copy_nominal(request, row),
    )?;
    let removed = difference(
        request,
        before,
        after,
        |left, right| nominal_eq(meter, left, right),
        |row| copy_nominal(request, row),
    )?;
    let change = if complete {
        match (added.is_empty(), removed.is_empty()) {
            (true, true) => AuthorityChange::Unchanged,
            (false, true) => AuthorityChange::Increased,
            (true, false) => AuthorityChange::Decreased,
            (false, false) => AuthorityChange::Mixed,
        }
    } else {
        AuthorityChange::Incomplete
    };
    admit_aggregate_owner(meter)?;
    Ok(AuthorityDelta {
        complete,
        change,
        added,
        removed,
    })
}

fn ceiling_delta(bound: AuthorityDelta) -> CeilingDelta {
    CeilingDelta {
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
    }
}

fn position_delta(
    request: &CompilerRequest,
    before: &[u32],
    after: &[u32],
    complete: bool,
) -> Result<PositionDelta, CompilerError> {
    let equal = |left: &u32, right: &u32| Ok(left == right);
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

fn behavior_delta(
    request: &CompilerRequest,
    before: &[String],
    after: &[String],
    complete: bool,
) -> Result<TextDelta, CompilerError> {
    let meter = request.control();
    let added = difference(
        request,
        after,
        before,
        |left, right| text_eq(meter, left, right),
        |row| copy_prepaid_text(meter, row),
    )?;
    let removed = difference(
        request,
        before,
        after,
        |left, right| text_eq(meter, left, right),
        |row| copy_prepaid_text(meter, row),
    )?;
    admit_aggregate_owner(meter)?;
    Ok(TextDelta {
        complete,
        added,
        removed,
    })
}

fn provenance_delta(
    request: &CompilerRequest,
    before: &[CaptureOrigin],
    after: &[CaptureOrigin],
    complete: bool,
) -> Result<OriginDelta, CompilerError> {
    let meter = request.control();
    let origin_eq = |left: &CaptureOrigin, right: &CaptureOrigin| {
        Ok(text_eq(meter, &left.module, &right.module)?
            && text_eq(meter, &left.effect, &right.effect)?
            && text_eq(meter, &left.provenance, &right.provenance)?)
    };
    let origin_copy = |row: &CaptureOrigin| {
        admit_aggregate_owner(meter)?;
        Ok(CaptureOrigin {
            module: copy_prepaid_text(meter, &row.module)?,
            effect: copy_prepaid_text(meter, &row.effect)?,
            provenance: copy_prepaid_text(meter, &row.provenance)?,
        })
    };
    let added = difference(request, after, before, origin_eq, origin_copy)?;
    let removed = difference(request, before, after, origin_eq, origin_copy)?;
    admit_aggregate_owner(meter)?;
    Ok(OriginDelta {
        complete,
        added,
        removed,
    })
}

fn public_compatibility_of(
    selected: Option<(&TransitionDeclaration, &TransitionDeclaration)>,
    complete: bool,
    ceiling: &CeilingDelta,
) -> PublicCompatibility {
    if selected.is_some_and(|(old, new)| !old.is_pub && !new.is_pub) {
        PublicCompatibility::NotApplicable
    } else if !complete {
        PublicCompatibility::Unassessed
    } else {
        PublicCompatibility::Assessed(Verdict::of_ceiling(!ceiling.added.is_empty()))
    }
}

fn written_clause_changed(
    meter: &CompilerControl,
    selected: Option<(&TransitionDeclaration, &TransitionDeclaration)>,
) -> Result<bool, CompilerError> {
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
    Ok(written_changed)
}

fn delta_changed<T>(added: &[T], removed: &[T]) -> bool {
    !added.is_empty() || !removed.is_empty()
}

fn transition_overall(
    complete: bool,
    exercise: AuthorityChange,
    ceiling: CeilingChange,
    other_changed: bool,
) -> TransitionOverall {
    if !complete {
        TransitionOverall::Unassessed
    } else if exercise == AuthorityChange::Unchanged
        && ceiling == CeilingChange::Unchanged
        && !other_changed
    {
        TransitionOverall::NoChange
    } else if ceiling == CeilingChange::Unchanged && exercise == AuthorityChange::Increased {
        TransitionOverall::Audit
    } else {
        TransitionOverall::Changed
    }
}

pub(super) fn nominal_authorities(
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
        let owner_index = owner.and_then(|module| view.index_of_module(module));
        let module = owner.map_or("std", |module| {
            view.checked.world.module(module).name.as_str()
        });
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
                module: copy_prepaid_text(meter, module)?,
                file: file
                    .map(|file| copy_prepaid_text(meter, file))
                    .transpose()?,
                effect: copy_prepaid_text(meter, effect)?,
            };
            push_owner(request, &mut output, &mut capacity, row)?;
        }
    }
    crate::compiler_control::materialize::retire_collection(
        meter,
        pending.iter(),
        pending_capacity != 0,
        |budget, _| budget.work(1),
    )?;
    Ok(output)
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

fn nominal_eq(
    budget: &dyn Budget,
    left: &NominalAuthority,
    right: &NominalAuthority,
) -> Result<bool, CompilerError> {
    Ok(text_eq(budget, &left.module, &right.module)?
        && optional_text_eq(budget, left.file.as_deref(), right.file.as_deref())?
        && text_eq(budget, &left.effect, &right.effect)?)
}

fn copy_nominal(
    request: &CompilerRequest,
    row: &NominalAuthority,
) -> Result<NominalAuthority, CompilerError> {
    let meter = request.control();
    admit_aggregate_owner(meter)?;
    Ok(NominalAuthority {
        module: copy_prepaid_text(meter, &row.module)?,
        file: row
            .file
            .as_deref()
            .map(|file| copy_prepaid_text(meter, file))
            .transpose()?,
        effect: copy_prepaid_text(meter, &row.effect)?,
    })
}

fn push_value<T>(
    request: &CompilerRequest,
    output: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let meter = request.control();
    let needed = next_len(meter, output.len())?;
    admit_collection_growth(meter, *capacity, needed)?;
    reserve_vec(meter, output, capacity, needed)?;
    meter.admit_retirement(1)?;
    meter.work(1)?;
    output.push(value);
    Ok(())
}

fn optional_text_eq(
    budget: &dyn Budget,
    left: Option<&str>,
    right: Option<&str>,
) -> Result<bool, CompilerError> {
    match (left, right) {
        (Some(left), Some(right)) => text_eq(budget, left, right),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}
