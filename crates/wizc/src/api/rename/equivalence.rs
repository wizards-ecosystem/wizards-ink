use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::Path;

use crate::api::load::CandidateModule;
use crate::api::retirement::charge_collection_retirement_walk;
use crate::api::{ProgramView, Session};
use crate::check::PatRes;
use crate::check::types::Ty;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, copy_prepaid_text, finish_owned,
    format_prepaid_text, next_len, reserve_map, retire_collection, retire_owned_text, retire_text,
    text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::db::AnalysisRole;
use crate::diagnostics::{Severity, TextEdit};
use crate::project;
use wizir::ids::{ExprId, PatId};

use super::edits::apply_edits;
use super::retirement::push_slot;
use super::unread::sort;
use super::{
    Bucket, FileRename, IDENTITY_KEY_BYTES, Identity, MODULE_KEY_BYTES, RenameError, failure,
    failure_owned,
};

const SEMANTIC_KEY_BYTES: u64 = 4;

#[derive(Default)]
struct ErrorCounts {
    values: HashMap<&'static str, usize>,
    capacity: u64,
}

trait SemanticKey {
    fn semantic_key(&self) -> u32;
}

impl SemanticKey for ExprId {
    fn semantic_key(&self) -> u32 {
        self.0
    }
}

impl SemanticKey for PatId {
    fn semantic_key(&self) -> u32 {
        self.0
    }
}

impl SemanticKey for u32 {
    fn semantic_key(&self) -> u32 {
        *self
    }
}

impl Session {
    pub(super) fn validate_virtual(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
    ) -> Result<(), RenameError> {
        let meter = request.control();
        meter.nodes(1)?;
        let mut inputs = Vec::new();
        let mut capacity = 0;
        let collected = self.collect_virtual_inputs(
            request,
            edits,
            renames,
            changes,
            &mut inputs,
            &mut capacity,
        );
        let validated = (|| -> Result<(), RenameError> {
            collected?;
            let entry = virtual_project_entry(meter, &self.modules, &inputs)?.unwrap_or(self.entry);
            self.with_candidate(
                request,
                role,
                entry,
                |index, _| Ok(inputs[index].take()),
                |view| self.compare_candidate(meter, view),
            )
        })();
        finish_owned(meter, inputs, validated, |budget, inputs| {
            retire_collection(budget, inputs.iter(), capacity != 0, |budget, input| {
                if let Some(CandidateModule { name, path, source }) = input {
                    retire_text(budget, name)?;
                    retire_text(budget, path)?;
                    retire_text(budget, source)?;
                }
                Ok(())
            })
        })
    }

    fn collect_virtual_inputs(
        &self,
        request: &CompilerRequest,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
        inputs: &mut Vec<Option<CandidateModule>>,
        capacity: &mut u64,
    ) -> Result<(), RenameError> {
        let meter = request.control();
        for (index, module) in self.modules.iter().enumerate() {
            meter.lookup(MODULE_KEY_BYTES)?;
            meter.lookup(IDENTITY_KEY_BYTES)?;
            let name = changes
                .get(&Identity::Module(index))
                .map_or(module.name.as_str(), String::as_str);
            let path = renamed_path(request, &module.path, renames)?;
            let source_edits = edits.get(&index);
            let input = if source_edits.is_none()
                && text_eq(meter, name, &module.name)?
                && text_eq(meter, path, &module.path)?
            {
                None
            } else {
                let source = match source_edits {
                    Some(edits) => {
                        apply_edits(meter, &module.source, &edits.values)?.ok_or_else(|| {
                            failure(meter, "overlapping-renames", "the workspace edits overlap")
                        })?
                    }
                    None => copy_prepaid_text(meter, &module.source)?,
                };
                Some(CandidateModule {
                    name: copy_prepaid_text(meter, name)?,
                    path: copy_prepaid_text(meter, path)?,
                    source,
                })
            };
            push_slot(meter, inputs, capacity, input)?;
        }
        Ok(())
    }

    fn compare_candidate(
        &self,
        budget: &dyn Budget,
        view: ProgramView<'_>,
    ) -> Result<(), RenameError> {
        let checked = view.checked();
        let before = error_counts(budget, &self.checked)?;
        let after = error_counts(budget, checked)?;
        let compared = (|| -> Result<(), RenameError> {
            require_no_new_errors(
                budget,
                &before,
                &after,
                ProgramView::new(&self.modules, &self.checked),
                view,
            )?;
            if !same_semantics(budget, &self.checked, checked)? {
                return Err(failure(
                    budget,
                    "rename-collision",
                    "the rename would change what an existing reference means; the project was left unchanged",
                ));
            }
            budget.poll()?;
            Ok(())
        })();
        let compared = finish_owned(budget, after, compared, |budget, after| {
            charge_collection_retirement_walk(budget, after.capacity, after.values.len())
        });
        finish_owned(budget, before, compared, |budget, before| {
            charge_collection_retirement_walk(budget, before.capacity, before.values.len())
        })
    }
}

pub(super) fn renamed_path<'paths>(
    request: &CompilerRequest,
    path: &'paths str,
    renames: &'paths [FileRename],
) -> Result<&'paths str, CompilerError> {
    for rename in renames {
        request.control().work(1)?;
        if project::same_file_with_request(request, &rename.old_file, path)? {
            return Ok(&rename.new_file);
        }
    }
    Ok(path)
}

fn virtual_project_entry(
    budget: &dyn Budget,
    modules: &[project::ModuleData],
    inputs: &[Option<CandidateModule>],
) -> Result<Option<usize>, CompilerError> {
    let mut candidates = Vec::new();
    let mut capacity = 0;
    let selected = (|| -> Result<Option<usize>, CompilerError> {
        let mut key_bytes = 0u64;
        for (index, module) in modules.iter().enumerate() {
            budget.work(1)?;
            if module.is_standard() {
                continue;
            }
            let path = inputs[index]
                .as_ref()
                .map_or(module.path.as_str(), |input| &input.path);
            let key = project::file_key_in(budget, path)?;
            key_bytes = key_bytes
                .checked_add(u64_len(budget, key.len())?)
                .ok_or_else(|| budget.overflow_error())?;
            let rank = project_dir_rank(Path::new(path));
            push_slot(budget, &mut candidates, &mut capacity, (rank, key, index))?;
        }
        budget.sort(u64_len(budget, candidates.len())?, key_bytes)?;
        candidates.sort_unstable();
        for (_, _, index) in &candidates {
            budget.work(1)?;
            if text_eq(
                budget,
                inputs[*index]
                    .as_ref()
                    .map_or(modules[*index].name.as_str(), |input| &input.name),
                "main",
            )? {
                return Ok(Some(*index));
            }
        }
        budget.poll()?;
        Ok(candidates.first().map(|(_, _, index)| *index))
    })();
    finish_owned(budget, candidates, selected, |budget, candidates| {
        for (_, key, _) in candidates {
            retire_text(budget, key)?;
        }
        charge_collection_retirement_walk(budget, capacity, candidates.len())
    })
}

fn error_counts(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
) -> Result<ErrorCounts, CompilerError> {
    let mut counts = ErrorCounts::default();
    for tables in &checked.module_tables {
        budget.work(1)?;
        for diagnostic in &tables.diagnostics {
            budget.work(1)?;
            if diagnostic.severity != Severity::Error {
                continue;
            }
            let key_bytes = u64_len(budget, diagnostic.code.len())?;
            budget.lookup(key_bytes)?;
            if !counts.values.contains_key(diagnostic.code) {
                let required = next_len(budget, counts.values.len())?;
                admit_collection_growth(budget, counts.capacity, required)?;
                budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                reserve_map(budget, &mut counts.values, &mut counts.capacity, required)?;
                budget.nodes(1)?;
                budget.work(1)?;
                counts.values.insert(diagnostic.code, 0);
            }
            budget.lookup(key_bytes)?;
            let count = counts
                .values
                .get_mut(diagnostic.code)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            *count = count
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    budget.poll()?;
    Ok(counts)
}

fn require_no_new_errors(
    budget: &dyn Budget,
    before: &ErrorCounts,
    after: &ErrorCounts,
    old: ProgramView<'_>,
    view: ProgramView<'_>,
) -> Result<(), RenameError> {
    let mut ordered_after = Vec::new();
    let mut ordered_after_capacity = 0;
    let mut code_bytes = 0u64;
    for (&code, &count) in &after.values {
        code_bytes = code_bytes
            .checked_add(u64_len(budget, code.len())?)
            .ok_or_else(|| budget.overflow_error())?;
        push_slot(
            budget,
            &mut ordered_after,
            &mut ordered_after_capacity,
            (code, count),
        )?;
    }
    budget.sort(u64_len(budget, ordered_after.len())?, code_bytes)?;
    ordered_after.sort_by_key(|(code, _)| *code);
    charge_collection_retirement_walk(budget, ordered_after_capacity, ordered_after.len())?;
    for (code, count) in ordered_after {
        budget.work(1)?;
        budget.lookup(u64_len(budget, code.len())?)?;
        if count > before.values.get(code).copied().unwrap_or(0) {
            return Err(collision_failure(budget, code, old, view)?);
        }
    }
    Ok(())
}

fn same_semantics(
    budget: &dyn Budget,
    before: &crate::check::Checked,
    after: &crate::check::Checked,
) -> Result<bool, CompilerError> {
    let errored = has_errors(budget, before)?;
    if !same_program_shape(budget, before, after)?
        || !errored
            && (!same_effect_summaries(budget, &before.effects.fns, &after.effects.fns)?
                || !same_effect_summaries(budget, &before.effects.tests, &after.effects.tests)?)
        || !same_module_tables(budget, before, after, errored)?
        || !same_structs(budget, &before.world.structs, &after.world.structs)?
        || !same_enums(budget, &before.world.enums, &after.world.enums)?
        || !same_fns(budget, &before.world.fns, &after.world.fns)?
        || !same_tests(budget, &before.world.tests, &after.world.tests)?
        || !same_consts(budget, &before.world.consts, &after.world.consts)?
    {
        return Ok(false);
    }
    budget.poll()?;
    Ok(true)
}

fn project_dir_rank(path: &Path) -> u8 {
    match path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
    {
        Some("src") => 0,
        Some("tests") => 1,
        _ => 2,
    }
}

/// The line of each of a module's errors with this code and its place among the diagnostics, in line order. A rename
/// never moves code to another line.
fn error_lines(
    budget: &dyn Budget,
    view: ProgramView<'_>,
    index: usize,
    code: &str,
) -> Result<Vec<(usize, usize)>, CompilerError> {
    let mut found = Vec::new();
    let mut capacity = 0;
    let diagnostics = &view.checked().module_tables[index].diagnostics;
    for (slot, diagnostic) in diagnostics.iter().enumerate() {
        budget.work(1)?;
        if diagnostic.severity == Severity::Error && text_eq(budget, diagnostic.code, code)? {
            let start = diagnostic.span.start as usize;
            push_slot(budget, &mut found, &mut capacity, (start, slot))?;
        }
    }
    charge_collection_retirement_walk(budget, capacity, found.len())?;
    sort(budget, &mut found)?;
    let (mut line, mut at) = (0, 0);
    for (start, _) in &mut found {
        let passed = &view.modules[index].source[at..*start];
        budget.work(u64_len(budget, passed.len())?)?;
        line += passed.matches('\n').count();
        at = *start;
        *start = line;
    }
    Ok(found)
}

fn collision_failure(
    budget: &dyn Budget,
    code: &str,
    before: ProgramView<'_>,
    view: ProgramView<'_>,
) -> Result<RenameError, CompilerError> {
    let mut introduced = None;
    for index in 0..view.modules.len() {
        let known = error_lines(budget, before, index, code)?;
        let mut known = known.iter().map(|(line, _)| *line).peekable();
        for (line, slot) in error_lines(budget, view, index, code)? {
            budget.work(1)?;
            while known.next_if(|old| *old < line).is_some() {}
            if known.next_if_eq(&line).is_none() {
                introduced = Some((index, slot));
                break;
            }
        }
        if introduced.is_some() {
            break;
        }
    }
    let detail = if let Some((index, slot)) = introduced {
        let diagnostic = &view.checked().module_tables[index].diagnostics[slot];
        format_prepaid_text(
            budget,
            format_args!(
                "{} at byte {} `{}`",
                diagnostic.message,
                diagnostic.span.start,
                diagnostic.span.text(&view.modules[index].source)
            ),
        )?
    } else {
        copy_prepaid_text(
            budget,
            "the renamed program no longer resolves the same way",
        )?
    };
    let message = format_prepaid_text(
        budget,
        format_args!(
            "the rename would introduce `{code}` ({detail}); the project was left unchanged"
        ),
    )?;
    let failure = failure_owned(budget, "rename-collision", message);
    retire_owned_text(budget, detail)?;
    Ok(failure)
}

fn has_errors(budget: &dyn Budget, checked: &crate::check::Checked) -> Result<bool, CompilerError> {
    for tables in &checked.module_tables {
        budget.work(1)?;
        for diagnostic in &tables.diagnostics {
            budget.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(true);
            }
        }
    }
    budget.poll()?;
    Ok(false)
}

fn same_program_shape(
    budget: &dyn Budget,
    before: &crate::check::Checked,
    after: &crate::check::Checked,
) -> Result<bool, CompilerError> {
    Ok(same_scalar(budget, before.main_fn(), after.main_fn())?
        && same_scalar(
            budget,
            before.module_tables.len(),
            after.module_tables.len(),
        )?
        && same_ty_slice(budget, &before.const_tys, &after.const_tys)?
        && same_scalar(
            budget,
            before.world.structs.len(),
            after.world.structs.len(),
        )?
        && same_scalar(budget, before.world.enums.len(), after.world.enums.len())?
        && same_scalar(budget, before.world.fns.len(), after.world.fns.len())?
        && same_scalar(budget, before.world.consts.len(), after.world.consts.len())?
        && same_scalar(budget, before.world.tests.len(), after.world.tests.len())?)
}

fn same_effect_summaries(
    budget: &dyn Budget,
    before: &[crate::check::effects::FnEffects],
    after: &[crate::check::effects::FnEffects],
) -> Result<bool, CompilerError> {
    same_slice(budget, before, after, |budget, before, after| {
        Ok(same_effect_set(budget, &before.ground, &after.ground)?
            && same_iter(budget, before.origins.iter(), after.origins.iter())?
            && same_iter(budget, before.params.iter(), after.params.iter())?
            && same_iter(
                budget,
                before.cleanup_params.iter(),
                after.cleanup_params.iter(),
            )?
            && same_iter(budget, before.facets.iter(), after.facets.iter())?
            && same_scalar(budget, before.unknown, after.unknown)?)
    })
}

fn same_module_tables(
    budget: &dyn Budget,
    before: &crate::check::Checked,
    after: &crate::check::Checked,
    errored: bool,
) -> Result<bool, CompilerError> {
    same_zipped(
        budget,
        &before.module_tables,
        &after.module_tables,
        |budget, before, after| same_tables(budget, before, after, errored),
    )
}

fn same_structs(
    budget: &dyn Budget,
    before: &[crate::check::world::StructInfo],
    after: &[crate::check::world::StructInfo],
) -> Result<bool, CompilerError> {
    same_zipped(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.module, after.module)?
            && same_scalar(budget, before.generics, after.generics)?
            && same_trait_bounds(budget, &before.bounds, &after.bounds)?
            && same_fields(budget, &before.fields, &after.fields)?
            && same_scalar(budget, before.public, after.public)?
            && same_scalar(budget, before.opaque, after.opaque)?
            && same_scalar(budget, before.resource, after.resource)?
            && same_scalar(budget, before.close, after.close)?)
    })
}

fn same_enums(
    budget: &dyn Budget,
    before: &[crate::check::world::EnumInfo],
    after: &[crate::check::world::EnumInfo],
) -> Result<bool, CompilerError> {
    same_zipped(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.module, after.module)?
            && same_scalar(budget, before.generics, after.generics)?
            && same_trait_bounds(budget, &before.bounds, &after.bounds)?
            && same_variants(budget, &before.variants, &after.variants)?
            && same_scalar(budget, before.public, after.public)?
            && same_scalar(budget, before.opaque, after.opaque)?)
    })
}

fn same_fns(
    budget: &dyn Budget,
    before: &[crate::check::world::FnInfo],
    after: &[crate::check::world::FnInfo],
) -> Result<bool, CompilerError> {
    same_zipped(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.module, after.module)?
            && same_scalar(budget, before.generics, after.generics)?
            && same_trait_bounds(budget, &before.bounds, &after.bounds)?
            && same_params(budget, &before.params, &after.params)?
            && same_ty(budget, &before.return_type, &after.return_type)?
            && same_effect_set(budget, &before.declared_effects, &after.declared_effects)?
            && same_iter(
                budget,
                before.effect_params.iter(),
                after.effect_params.iter(),
            )?
            && same_scalar(budget, before.body, after.body)?
            && same_scalar(budget, before.public, after.public)?)
    })
}

fn same_tests(
    budget: &dyn Budget,
    before: &[crate::check::world::TestInfo],
    after: &[crate::check::world::TestInfo],
) -> Result<bool, CompilerError> {
    same_zipped(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.module, after.module)?
            && same_scalar(budget, before.body, after.body)?)
    })
}

fn same_consts(
    budget: &dyn Budget,
    before: &[crate::check::world::ConstInfo],
    after: &[crate::check::world::ConstInfo],
) -> Result<bool, CompilerError> {
    same_zipped(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.module, after.module)?
            && same_optional_ty(
                budget,
                before.annotation.as_ref(),
                after.annotation.as_ref(),
            )?
            && same_scalar(budget, before.value, after.value)?
            && same_scalar(budget, before.public, after.public)?)
    })
}

fn same_scalar<T: Copy + PartialEq>(
    budget: &dyn Budget,
    before: T,
    after: T,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    Ok(before == after)
}

fn same_ty_slice(budget: &dyn Budget, before: &[Ty], after: &[Ty]) -> Result<bool, CompilerError> {
    same_slice(budget, before, after, same_ty)
}

fn same_slice<T>(
    budget: &dyn Budget,
    before: &[T],
    after: &[T],
    same_item: impl FnMut(&dyn Budget, &T, &T) -> Result<bool, CompilerError>,
) -> Result<bool, CompilerError> {
    Ok(same_scalar(budget, before.len(), after.len())?
        && same_zipped(budget, before, after, same_item)?)
}

fn same_effect_set(
    budget: &dyn Budget,
    before: &crate::check::effects::EffectSet,
    after: &crate::check::effects::EffectSet,
) -> Result<bool, CompilerError> {
    same_iter(budget, before.iter(), after.iter())
}

fn same_iter<T: PartialEq>(
    budget: &dyn Budget,
    mut before: impl Iterator<Item = T>,
    mut after: impl Iterator<Item = T>,
) -> Result<bool, CompilerError> {
    loop {
        budget.work(1)?;
        match (before.next(), after.next()) {
            (Some(before), Some(after)) if before == after => {}
            (None, None) => return Ok(true),
            _ => return Ok(false),
        }
    }
}

fn same_zipped<T>(
    budget: &dyn Budget,
    before: &[T],
    after: &[T],
    mut same_item: impl FnMut(&dyn Budget, &T, &T) -> Result<bool, CompilerError>,
) -> Result<bool, CompilerError> {
    for (before, after) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_item(budget, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_tables(
    budget: &dyn Budget,
    before: &crate::check::ModuleTables,
    after: &crate::check::ModuleTables,
    errored: bool,
) -> Result<bool, CompilerError> {
    Ok(
        same_scalar_map(budget, &before.name_resolutions, &after.name_resolutions)?
            && same_calls(budget, &before.call_resolutions, &after.call_resolutions)?
            && same_scalar_map(budget, &before.marked_names, &after.marked_names)?
            && same_map(
                budget,
                &before.call_type_args,
                &after.call_type_args,
                |budget, before, after| same_ty_slice(budget, before, after),
            )?
            && same_map(
                budget,
                &before.dictionaries,
                &after.dictionaries,
                |budget, before, after| same_iter(budget, before.iter(), after.iter()),
            )?
            && same_scalar_map(budget, &before.field_resolutions, &after.field_resolutions)?
            && same_patterns(
                budget,
                &before.pattern_resolutions,
                &after.pattern_resolutions,
            )?
            && same_scalar_map(budget, &before.index_kind, &after.index_kind)?
            && same_scalar_map(budget, &before.iter_slots, &after.iter_slots)?
            && same_scalar_map(budget, &before.opt_flatten, &after.opt_flatten)?
            && same_set(budget, &before.float_exprs, &after.float_exprs)?
            && same_set(budget, &before.hole_owed, &after.hole_owed)?
            && same_map(budget, &before.linear_exprs, &after.linear_exprs, same_ty)?
            && same_map(budget, &before.linear_pats, &after.linear_pats, same_ty)?
            && same_map(
                budget,
                &before.fn_flows,
                &after.fn_flows,
                |budget, before, after| {
                    budget.work(before.work() as u64)?;
                    Ok(before == after)
                },
            )?
            && same_map(budget, &before.expr_tys, &after.expr_tys, same_ty)?
            && same_map(budget, &before.pat_tys, &after.pat_tys, same_ty)?
            && same_bodies(budget, &before.bodies, &after.bodies, errored)?
            && same_closures(budget, &before.closures, &after.closures)?,
    )
}

fn same_trait_bounds(
    budget: &dyn Budget,
    before: &[crate::check::traits::TraitSet],
    after: &[crate::check::traits::TraitSet],
) -> Result<bool, CompilerError> {
    same_slice(budget, before, after, |budget, before, after| {
        same_iter(budget, before.iter(), after.iter())
    })
}

fn same_fields(
    budget: &dyn Budget,
    before: &[(String, Ty)],
    after: &[(String, Ty)],
) -> Result<bool, CompilerError> {
    same_slice(budget, before, after, |budget, (_, before), (_, after)| {
        same_ty(budget, before, after)
    })
}

fn same_variants(
    budget: &dyn Budget,
    before: &[(String, Vec<Ty>)],
    after: &[(String, Vec<Ty>)],
) -> Result<bool, CompilerError> {
    same_slice(budget, before, after, |budget, (_, before), (_, after)| {
        same_ty_slice(budget, before, after)
    })
}

fn same_params(
    budget: &dyn Budget,
    before: &[crate::check::world::ParamSig],
    after: &[crate::check::world::ParamSig],
) -> Result<bool, CompilerError> {
    same_slice(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.inout, after.inout)?
            && same_scalar(budget, before.read, after.read)?
            && same_scalar(budget, before.transfer, after.transfer)?
            && same_ty(budget, &before.ty, &after.ty)?
            && same_scalar(budget, before.default, after.default)?
            && same_scalar(budget, before.nonescaping, after.nonescaping)?)
    })
}

fn same_ty(budget: &dyn Budget, before: &Ty, after: &Ty) -> Result<bool, CompilerError> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push_slot(budget, &mut pending, &mut capacity, (before, after))?;
    let compared = (|| -> Result<bool, CompilerError> {
        while !pending.is_empty() {
            budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            let (before, after) = pending
                .pop()
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            budget.work(1)?;
            if !same_ty_head(budget, &mut pending, &mut capacity, before, after)? {
                return Ok(false);
            }
        }
        budget.poll()?;
        Ok(true)
    })();
    finish_owned(budget, pending, compared, |budget, pending| {
        charge_collection_retirement_walk(budget, capacity, pending.len())
    })
}

fn same_optional_ty(
    budget: &dyn Budget,
    before: Option<&Ty>,
    after: Option<&Ty>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    match (before, after) {
        (Some(before), Some(after)) => same_ty(budget, before, after),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn same_scalar_map<K: Eq + Hash + SemanticKey, V: PartialEq>(
    budget: &dyn Budget,
    before: &HashMap<K, V>,
    after: &HashMap<K, V>,
) -> Result<bool, CompilerError> {
    same_map(budget, before, after, |budget, before, after| {
        same_scalar(budget, before, after)
    })
}

fn same_calls(
    budget: &dyn Budget,
    before: &HashMap<ExprId, crate::check::CallRes>,
    after: &HashMap<ExprId, crate::check::CallRes>,
) -> Result<bool, CompilerError> {
    same_map(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.target, after.target)?
            && same_iter(budget, before.args.iter(), after.args.iter())?
            && same_iter(
                budget,
                before.inout_sources.iter(),
                after.inout_sources.iter(),
            )?)
    })
}

fn same_map<K: Eq + Hash + SemanticKey, V>(
    budget: &dyn Budget,
    before: &HashMap<K, V>,
    after: &HashMap<K, V>,
    mut same_value: impl FnMut(&dyn Budget, &V, &V) -> Result<bool, CompilerError>,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for entry in before {
        push_slot(budget, &mut ordered, &mut capacity, entry)?;
    }
    budget.sort(
        u64_len(budget, ordered.len())?,
        u64_len(budget, ordered.len())?
            .checked_mul(SEMANTIC_KEY_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    ordered.sort_by_key(|(key, _)| key.semantic_key());
    charge_collection_retirement_walk(budget, capacity, ordered.len())?;
    for (key, before) in ordered {
        budget.work(1)?;
        budget.lookup(SEMANTIC_KEY_BYTES)?;
        let Some(after) = after.get(key) else {
            return Ok(false);
        };
        if !same_value(budget, before, after)? {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn same_patterns(
    budget: &dyn Budget,
    before: &HashMap<PatId, PatRes>,
    after: &HashMap<PatId, PatRes>,
) -> Result<bool, CompilerError> {
    same_map(budget, before, after, |budget, before, after| {
        budget.work(1)?;
        match (before, after) {
            (PatRes::Binding(before), PatRes::Binding(after)) => same_scalar(budget, before, after),
            (
                PatRes::Variant {
                    enumeration: before_enum,
                    variant: before_variant,
                    fields: before_fields,
                },
                PatRes::Variant {
                    enumeration: after_enum,
                    variant: after_variant,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(budget, before_enum, after_enum)?
                && same_scalar(budget, before_variant, after_variant)?
                && same_iter(budget, before_fields.iter(), after_fields.iter())?),
            (
                PatRes::Struct {
                    id: before_id,
                    fields: before_fields,
                },
                PatRes::Struct {
                    id: after_id,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(budget, before_id, after_id)?
                && same_iter(budget, before_fields.iter(), after_fields.iter())?),
            _ => Ok(false),
        }
    })
}

fn same_set<T: Eq + Hash + SemanticKey>(
    budget: &dyn Budget,
    before: &HashSet<T>,
    after: &HashSet<T>,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for value in before {
        push_slot(budget, &mut ordered, &mut capacity, value)?;
    }
    budget.sort(
        u64_len(budget, ordered.len())?,
        u64_len(budget, ordered.len())?
            .checked_mul(SEMANTIC_KEY_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    ordered.sort_by_key(|value| value.semantic_key());
    charge_collection_retirement_walk(budget, capacity, ordered.len())?;
    for value in ordered {
        budget.work(1)?;
        budget.lookup(SEMANTIC_KEY_BYTES)?;
        if !after.contains(value) {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn same_bodies(
    budget: &dyn Budget,
    before: &HashMap<ExprId, crate::check::BodyInfo>,
    after: &HashMap<ExprId, crate::check::BodyInfo>,
    errored: bool,
) -> Result<bool, CompilerError> {
    same_map(budget, before, after, |budget, before, after| {
        let same_slots = if errored {
            if !same_scalar(budget, before.slots <= after.slots, true)?
                || before.slot_tys.len() > after.slot_tys.len()
            {
                false
            } else {
                same_ty_slice(
                    budget,
                    &before.slot_tys,
                    &after.slot_tys[..before.slot_tys.len()],
                )?
            }
        } else {
            same_scalar(budget, before.slots, after.slots)?
                && same_ty_slice(budget, &before.slot_tys, &after.slot_tys)?
        };
        Ok(same_slots && same_set(budget, &before.cells, &after.cells)?)
    })
}

fn same_closures(
    budget: &dyn Budget,
    before: &HashMap<ExprId, crate::check::ClosureInfo>,
    after: &HashMap<ExprId, crate::check::ClosureInfo>,
) -> Result<bool, CompilerError> {
    same_map(budget, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.escaping, after.escaping)?
            && same_iter(budget, before.captures.iter(), after.captures.iter())?
            && same_set(budget, &before.capture_cells, &after.capture_cells)?)
    })
}

fn same_ty_head<'ty>(
    budget: &dyn Budget,
    pending: &mut Vec<(&'ty Ty, &'ty Ty)>,
    capacity: &mut u64,
    before: &'ty Ty,
    after: &'ty Ty,
) -> Result<bool, CompilerError> {
    match (before, after) {
        (Ty::Fixed(before), Ty::Fixed(after)) if before == after => Ok(true),
        (Ty::Raw(before), Ty::Raw(after)) if before == after => Ok(true),
        (Ty::Int, Ty::Int)
        | (Ty::Float, Ty::Float)
        | (Ty::Bool, Ty::Bool)
        | (Ty::Str, Ty::Str)
        | (Ty::Bytes, Ty::Bytes)
        | (Ty::Never, Ty::Never)
        | (Ty::Error, Ty::Error) => Ok(true),
        (Ty::Param(before), Ty::Param(after)) | (Ty::Var(before), Ty::Var(after)) => {
            same_scalar(budget, before, after)
        }
        (Ty::Tuple(before), Ty::Tuple(after)) => {
            schedule_ty_pairs(budget, pending, capacity, before, after)
        }
        (Ty::Struct(before_id, before), Ty::Struct(after_id, after)) => {
            Ok(same_scalar(budget, before_id, after_id)?
                && schedule_ty_pairs(budget, pending, capacity, before, after)?)
        }
        (Ty::Enum(before_id, before), Ty::Enum(after_id, after)) => {
            Ok(same_scalar(budget, before_id, after_id)?
                && schedule_ty_pairs(budget, pending, capacity, before, after)?)
        }
        (
            Ty::Fn(before, before_return_type, before_row),
            Ty::Fn(after, after_return_type, after_row),
        ) => {
            budget.work(before_row.work() as u64)?;
            if before_row != after_row {
                return Ok(false);
            }
            push_slot(
                budget,
                pending,
                capacity,
                (before_return_type.as_ref(), after_return_type.as_ref()),
            )?;
            schedule_ty_pairs(budget, pending, capacity, before, after)
        }
        (Ty::List(before), Ty::List(after))
        | (Ty::Set(before), Ty::Set(after))
        | (Ty::Deque(before), Ty::Deque(after))
        | (Ty::Heap(before), Ty::Heap(after))
        | (Ty::Task(before), Ty::Task(after))
        | (Ty::Chan(before), Ty::Chan(after)) => {
            push_slot(budget, pending, capacity, (before.as_ref(), after.as_ref()))?;
            Ok(true)
        }
        (Ty::Map(before_key, before_value), Ty::Map(after_key, after_value)) => {
            push_slot(
                budget,
                pending,
                capacity,
                (before_value.as_ref(), after_value.as_ref()),
            )?;
            push_slot(
                budget,
                pending,
                capacity,
                (before_key.as_ref(), after_key.as_ref()),
            )?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn schedule_ty_pairs<'pending>(
    budget: &dyn Budget,
    pending: &mut Vec<(&'pending Ty, &'pending Ty)>,
    capacity: &mut u64,
    before: &'pending [Ty],
    after: &'pending [Ty],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after).rev() {
        push_slot(budget, pending, capacity, (before, after))?;
    }
    Ok(true)
}
