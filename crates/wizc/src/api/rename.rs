mod edits;
mod equivalence;
mod identities;
mod occurrences;
mod retirement;

pub(super) use retirement::retire_workspace_change;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::path::Path;
use std::sync::Arc;

use crate::check::effects::EffectId;
use crate::check::types::{ConstId, EnumId, FnId, InterfaceId, ModuleId, StructId};
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth,
    copy_owned_text, finish_owned, format_owned_text, next_len, reserve_map,
    retire_aggregate_owner, retire_collection, retire_owned_text, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole};
use crate::diagnostics::TextEdit;
use crate::naming::{NameClass, canonicalize_in, is_canonical_in};
use crate::project;
use crate::span::Span;

use super::Session;
use edits::{
    ensure_bucket, import_replacement, insert_change, insert_replacement, take_replacement,
};
use identities::{follow_implicit_imports, identity_key, target_at};
use retirement::{
    charge_collection_retirement_walk, push_node, push_slot, retire_change_map,
    retire_edit_bucket_map, retire_file_renames, retire_occurrences, retire_selected_bucket,
};

const IDENTITY_KEY_BYTES: u64 = 24;
const MODULE_KEY_BYTES: u64 = 8;
const SPAN_KEY_BYTES: u64 = 16;

type SelectedKey = (usize, u32, u32);

#[derive(Clone, Debug, serde::Serialize)]
pub struct WorkspaceEdits {
    pub file: String,
    pub revision: u64,
    pub edits: Vec<TextEdit>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct FileRename {
    pub old_file: String,
    pub new_file: String,
    pub revision: u64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct WorkspaceChange {
    pub edits: Vec<WorkspaceEdits>,
    pub renames: Vec<FileRename>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RenameFailure {
    pub code: &'static str,
    pub message: String,
}

impl RenameFailure {
    #[doc(hidden)]
    pub fn into_parts_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(&'static str, String), CompilerError> {
        let Self { code, message } = self;
        retire_aggregate_owner(request.control())?;
        Ok((code, message))
    }
}

impl fmt::Display for RenameFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for RenameFailure {}

#[derive(Clone, Debug)]
pub enum RenameError {
    Rejected(RenameFailure),
    Compiler(CompilerError),
}

impl From<CompilerError> for RenameError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl fmt::Display for RenameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(error) => error.fmt(formatter),
            Self::Compiler(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for RenameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Rejected(error) => Some(error),
            Self::Compiler(error) => Some(error),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Identity {
    Module(usize),
    ImportBinding(usize, Span),
    Function(FnId),
    Constant(ConstId),
    Struct(StructId),
    Enum(EnumId),
    Variant(EnumId, u32),
    Field(StructId, u32),
    /// A labeled variant's payload field: enum, variant, field.
    VariantField(EnumId, u32, u32),
    Generic(usize, Span),
    Binding(usize, Span),
    Effect(EffectId),
    /// An interface, by the module and name span of its declaration.
    Interface(usize, Span),
    /// A requirement together with every function that implements it: one
    /// name, so they are renamed together.
    Requirement(InterfaceId, u32),
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Role {
    Token,
    ShorthandExplicit {
        field: String,
    },
    ShorthandField {
        explicit: String,
    },
    /// The binding of an import with no `as`: its path's last segment.
    ImplicitImport {
        segment: String,
    },
    /// A written `as` binding, with the last path segment it would repeat
    /// and that segment's span.
    Alias {
        segment: String,
        path: (u32, u32),
    },
}

#[derive(PartialEq, Eq, Debug)]
struct Occurrence {
    identity: Identity,
    module: usize,
    span: Span,
    role: Role,
    declaration: bool,
}

#[derive(Default)]
struct Occurrences {
    values: Vec<Occurrence>,
    capacity: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DeclarationKind {
    Struct,
    Enum,
    Constant,
}

struct DeclarationIndex {
    values: HashMap<(DeclarationKind, ModuleId, Span), u32>,
    capacity: u64,
}

impl DeclarationIndex {
    fn new(budget: &dyn Budget, world: &crate::check::world::World) -> Result<Self, CompilerError> {
        admit_aggregate_owner(budget)?;
        let mut index = Self {
            values: HashMap::new(),
            capacity: 0,
        };
        let declarations =
            world
                .structs
                .iter()
                .enumerate()
                .map(|(id, info)| (DeclarationKind::Struct, id, info.module, info.name_span))
                .chain(
                    world
                        .enums
                        .iter()
                        .enumerate()
                        .map(|(id, info)| (DeclarationKind::Enum, id, info.module, info.name_span)),
                )
                .chain(world.consts.iter().enumerate().map(|(id, info)| {
                    (DeclarationKind::Constant, id, info.module, info.name_span)
                }));
        for (kind, id, module, span) in declarations {
            let id = u32::try_from(id).map_err(|_| budget.overflow_error())?;
            index.insert(budget, (kind, module, span), id)?;
        }
        budget.poll()?;
        Ok(index)
    }

    fn insert(
        &mut self,
        budget: &dyn Budget,
        key: (DeclarationKind, ModuleId, Span),
        id: u32,
    ) -> Result<(), CompilerError> {
        const KEY_BYTES: u64 = 1 + MODULE_KEY_BYTES + SPAN_KEY_BYTES;
        budget.lookup(KEY_BYTES)?;
        if self.values.contains_key(&key) {
            return budget.poll();
        }
        let required = next_len(budget, self.values.len())?;
        admit_collection_growth(budget, self.capacity, required)?;
        budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        if u64_len(budget, required)? > self.capacity {
            budget.work(
                u64_len(budget, self.values.len())?
                    .checked_mul(KEY_BYTES)
                    .ok_or_else(|| budget.overflow_error())?,
            )?;
        }
        reserve_map(budget, &mut self.values, &mut self.capacity, required)?;
        budget.nodes(1)?;
        budget.lookup(KEY_BYTES)?;
        self.values.insert(key, id);
        budget.poll()
    }

    fn get(
        &self,
        budget: &dyn Budget,
        kind: DeclarationKind,
        module: ModuleId,
        span: Span,
    ) -> Result<Option<u32>, CompilerError> {
        budget.lookup(1 + MODULE_KEY_BYTES + SPAN_KEY_BYTES)?;
        let id = self.values.get(&(kind, module, span)).copied();
        budget.poll()?;
        Ok(id)
    }

    fn retire(&self, budget: &dyn Budget) -> Result<(), CompilerError> {
        retire_aggregate_owner(budget)?;
        charge_collection_retirement_walk(budget, self.capacity, self.values.len())
    }
}

struct Bucket<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> Default for Bucket<T> {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            capacity: 0,
        }
    }
}

struct SelectedBuckets<'values> {
    values: std::vec::IntoIter<(SelectedKey, Bucket<&'values Occurrence>)>,
    allocated: bool,
}

impl<'values> SelectedBuckets<'values> {
    fn new(values: Vec<(SelectedKey, Bucket<&'values Occurrence>)>, capacity: u64) -> Self {
        Self {
            values: values.into_iter(),
            allocated: capacity != 0,
        }
    }

    fn next(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<(SelectedKey, Bucket<&'values Occurrence>)>, CompilerError> {
        if self.values.as_slice().is_empty() {
            return Ok(None);
        }
        budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        let value = self
            .values
            .next()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.poll()?;
        Ok(Some(value))
    }

    fn finish<R, E>(self, budget: &dyn Budget, result: Result<R, E>) -> Result<R, E>
    where
        E: From<CompilerError>,
    {
        finish_owned(budget, self, result, |budget, selected| {
            retire_collection(
                budget,
                selected.values.as_slice().iter(),
                selected.allocated,
                |budget, (_, bucket)| retire_selected_bucket(budget, bucket),
            )
        })
    }
}

impl Session {
    pub fn rename(
        &self,
        file: &str,
        offset: u32,
        new_name: &str,
    ) -> Result<WorkspaceChange, RenameError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        publish_default_rename(
            &request,
            self.rename_with_request(&request, file, offset, new_name),
        )
    }

    pub fn rename_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        new_name: &str,
    ) -> Result<WorkspaceChange, RenameError> {
        request.poll()?;
        let meter = request.control();
        self.require_complete_project(meter)?;
        let index = self
            .index_of_with_request(request, file)?
            .ok_or_else(|| failure(meter, "unknown-file", file))?;
        let occurrences = self.semantic_occurrences(meter)?;
        let renamed = (|| -> Result<WorkspaceChange, RenameError> {
            let identity = target_at(meter, &occurrences.values, index, offset)?
                .or_else(|| (offset == 0).then_some(Identity::Module(index)))
                .ok_or_else(|| {
                    failure(
                        meter,
                        "not-renamable",
                        "there is no renamable name at that position",
                    )
                })?;
            let role = self.speculation_role_with_request(request, index, offset, new_name)?;
            let mut changes = HashMap::new();
            let mut changes_capacity = 0;
            insert_change(
                meter,
                &mut changes,
                &mut changes_capacity,
                identity,
                copy_owned_text(meter, new_name)?,
            )?;
            self.materialize_change(
                request,
                &role,
                &occurrences.values,
                changes,
                changes_capacity,
            )
        })();
        finish_owned(meter, occurrences, renamed, retire_occurrences)
    }

    pub fn canonical_name_change(&self) -> Result<WorkspaceChange, RenameError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        publish_default_rename(&request, self.canonical_name_change_with_request(&request))
    }

    pub fn canonical_name_change_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<WorkspaceChange, RenameError> {
        request.poll()?;
        let meter = request.control();
        self.require_complete_project(meter)?;
        let occurrences = self.semantic_occurrences(meter)?;
        let changed = (|| -> Result<WorkspaceChange, RenameError> {
            let mut changes = HashMap::new();
            let mut changes_capacity = 0;
            for occurrence in &occurrences.values {
                meter.work(1)?;
                if !occurrence.declaration {
                    continue;
                }
                meter.lookup(IDENTITY_KEY_BYTES)?;
                if changes.contains_key(&occurrence.identity) {
                    continue;
                }
                let Some((name, class)) = self.identity_name(meter, occurrence.identity)? else {
                    continue;
                };
                if !is_canonical_in(meter, name, class)?
                    && let Some(canonical) = canonicalize_in(meter, name, class)?
                {
                    insert_change(
                        meter,
                        &mut changes,
                        &mut changes_capacity,
                        occurrence.identity,
                        canonical,
                    )?;
                }
            }
            for (index, module) in self.modules.iter().enumerate() {
                meter.work(1)?;
                if module.is_standard() {
                    continue;
                }
                meter.work(u64_len(meter, module.path.len())?)?;
                let Some(stem) = Path::new(&module.path).file_stem().and_then(|s| s.to_str())
                else {
                    continue;
                };
                if !is_canonical_in(meter, stem, NameClass::Snake)?
                    && let Some(canonical) = canonicalize_in(meter, stem, NameClass::Snake)?
                {
                    insert_change(
                        meter,
                        &mut changes,
                        &mut changes_capacity,
                        Identity::Module(index),
                        canonical,
                    )?;
                }
            }
            if changes.is_empty() {
                admit_aggregate_owner(meter)?;
                meter.poll()?;
                return Ok(WorkspaceChange {
                    edits: Vec::new(),
                    renames: Vec::new(),
                });
            }
            let selection = request.copy_shared_text("canonical-name-change")?;
            let role = AnalysisRole {
                root: Arc::clone(&self.role.root),
                purpose: AnalysisPurpose::Speculation { selection },
            };
            self.materialize_change(
                request,
                &role,
                &occurrences.values,
                changes,
                changes_capacity,
            )
        })();
        finish_owned(meter, occurrences, changed, retire_occurrences)
    }

    fn require_complete_project(&self, budget: &dyn Budget) -> Result<(), RenameError> {
        budget.work(1)?;
        if self.complete_project {
            Ok(())
        } else {
            Err(failure(
                budget,
                "incomplete-project",
                "semantic rename needs the complete project, including files that may contain reverse uses",
            ))
        }
    }

    fn materialize_change(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        occurrences: &[Occurrence],
        mut changes: HashMap<Identity, String>,
        mut changes_capacity: u64,
    ) -> Result<WorkspaceChange, RenameError> {
        let meter = request.control();
        let all = occurrences;
        if let Err(error) =
            follow_implicit_imports(meter, occurrences, &mut changes, &mut changes_capacity)
        {
            return finish_owned(meter, changes, Err(error.into()), |meter, changes| {
                retire_change_map(meter, changes, changes_capacity)
            });
        }
        let mut ordered_changes = Vec::new();
        let mut ordered_changes_capacity = 0;
        let built = (|| -> Result<WorkspaceChange, RenameError> {
            for (identity, new_name) in &changes {
                push_slot(
                    meter,
                    &mut ordered_changes,
                    &mut ordered_changes_capacity,
                    (identity, new_name),
                )?;
            }
            meter.sort(
                u64_len(meter, ordered_changes.len())?,
                u64_len(meter, ordered_changes.len())?
                    .checked_mul(IDENTITY_KEY_BYTES)
                    .ok_or_else(|| meter.overflow_error())?,
            )?;
            ordered_changes.sort_by_key(|(identity, _)| identity_key(**identity));
            for &(identity, new_name) in &ordered_changes {
                meter.work(1)?;
                let (_, class) = self.identity_name(meter, *identity)?.ok_or_else(|| {
                    failure(
                        meter,
                        "not-renamable",
                        "the selected name has no writable declaration",
                    )
                })?;
                let canonical = is_canonical_in(meter, new_name, class)?;
                meter.work(
                    u64_len(meter, new_name.len())?
                        .checked_add(1)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                if !canonical || crate::syntax::token::keyword(new_name).is_some() {
                    let message = format_owned_text(
                        meter,
                        format_args!(
                            "`{new_name}` is not a canonical, unreserved name for this declaration"
                        ),
                    )?;
                    return Err(failure_owned(meter, "invalid-rename", message));
                }
            }

            let mut selected: HashMap<(usize, u32, u32), Bucket<&Occurrence>> = HashMap::new();
            let mut selected_capacity = 0;
            for occurrence in occurrences {
                meter.work(1)?;
                meter.lookup(IDENTITY_KEY_BYTES)?;
                if changes.contains_key(&occurrence.identity) {
                    let key = (
                        occurrence.module,
                        occurrence.span.start,
                        occurrence.span.end,
                    );
                    ensure_bucket(
                        meter,
                        &mut selected,
                        &mut selected_capacity,
                        key,
                        SPAN_KEY_BYTES,
                    )?;
                    meter.lookup(SPAN_KEY_BYTES)?;
                    let bucket = selected
                        .get_mut(&key)
                        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                    push_slot(meter, &mut bucket.values, &mut bucket.capacity, occurrence)?;
                }
            }

            let mut ordered_selected = Vec::new();
            let mut ordered_selected_capacity = 0;
            charge_collection_retirement_walk(meter, selected_capacity, selected.len())?;
            for entry in selected {
                push_slot(
                    meter,
                    &mut ordered_selected,
                    &mut ordered_selected_capacity,
                    entry,
                )?;
            }
            meter.sort(
                u64_len(meter, ordered_selected.len())?,
                u64_len(meter, ordered_selected.len())?
                    .checked_mul(SPAN_KEY_BYTES)
                    .ok_or_else(|| meter.overflow_error())?,
            )?;
            ordered_selected.sort_by_key(|(key, _)| *key);
            let mut ordered_selected =
                SelectedBuckets::new(ordered_selected, ordered_selected_capacity);

            let mut by_module: HashMap<usize, Bucket<TextEdit>> = HashMap::new();
            let mut by_module_capacity = 0;
            let edits_prepared = (|| -> Result<(), RenameError> {
                while let Some(((module, start, end), occurrences)) =
                    ordered_selected.next(meter)?
                {
                    meter.work(1)?;
                    let prepared = (|| -> Result<(), RenameError> {
                        if let Some((span, replacement)) = import_replacement(
                            meter,
                            &occurrences.values,
                            all,
                            &changes,
                            Span::new(start, end),
                        )? {
                            ensure_bucket(
                                meter,
                                &mut by_module,
                                &mut by_module_capacity,
                                module,
                                MODULE_KEY_BYTES,
                            )?;
                            meter.lookup(MODULE_KEY_BYTES)?;
                            let bucket = by_module
                                .get_mut(&module)
                                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                            let edit = TextEdit { span, replacement };
                            push_node(meter, &mut bucket.values, &mut bucket.capacity, edit)?;
                            return Ok(());
                        }
                        let mut has_shorthand = false;
                        for occurrence in &occurrences.values {
                            meter.work(1)?;
                            if occurrence.role != Role::Token {
                                has_shorthand = true;
                                break;
                            }
                        }
                        let mut replacements = HashSet::new();
                        let mut replacements_capacity = 0;
                        let mut renamed_explicit = None;
                        for occurrence in &occurrences.values {
                            meter.work(1)?;
                            let Role::ShorthandExplicit { .. } = &occurrence.role else {
                                continue;
                            };
                            meter.lookup(IDENTITY_KEY_BYTES)?;
                            renamed_explicit =
                                changes.get(&occurrence.identity).map(String::as_str);
                            break;
                        }
                        let mut renamed_field = None;
                        for occurrence in &occurrences.values {
                            meter.work(1)?;
                            let Role::ShorthandField { .. } = &occurrence.role else {
                                continue;
                            };
                            meter.lookup(IDENTITY_KEY_BYTES)?;
                            renamed_field = changes.get(&occurrence.identity).map(String::as_str);
                            break;
                        }
                        if let (Some(explicit), Some(field)) = (renamed_explicit, renamed_field) {
                            let replacement =
                                format_owned_text(meter, format_args!("{field}: {explicit}"))?;
                            insert_replacement(
                                meter,
                                &mut replacements,
                                &mut replacements_capacity,
                                replacement,
                            )?;
                        }
                        for occurrence in &occurrences.values {
                            meter.work(1)?;
                            if has_shorthand && occurrence.role == Role::Token {
                                continue;
                            }
                            if renamed_explicit.is_some() && renamed_field.is_some() {
                                continue;
                            }
                            meter.lookup(IDENTITY_KEY_BYTES)?;
                            let new_name = changes
                                .get(&occurrence.identity)
                                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                            let replacement = match &occurrence.role {
                                Role::Token | Role::Alias { .. } | Role::ImplicitImport { .. } => {
                                    copy_owned_text(meter, new_name)?
                                }
                                Role::ShorthandExplicit { field } => {
                                    format_owned_text(meter, format_args!("{field}: {new_name}"))?
                                }
                                Role::ShorthandField { explicit } => format_owned_text(
                                    meter,
                                    format_args!("{new_name}: {explicit}"),
                                )?,
                            };
                            insert_replacement(
                                meter,
                                &mut replacements,
                                &mut replacements_capacity,
                                replacement,
                            )?;
                        }
                        let replacement =
                            take_replacement(meter, replacements, replacements_capacity)?;
                        ensure_bucket(
                            meter,
                            &mut by_module,
                            &mut by_module_capacity,
                            module,
                            MODULE_KEY_BYTES,
                        )?;
                        meter.lookup(MODULE_KEY_BYTES)?;
                        let bucket = by_module
                            .get_mut(&module)
                            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                        let edit = TextEdit {
                            span: Span::new(start, end),
                            replacement,
                        };
                        push_node(meter, &mut bucket.values, &mut bucket.capacity, edit)?;
                        Ok(())
                    })();
                    finish_owned(meter, occurrences, prepared, retire_selected_bucket)?;
                }
                Ok(())
            })();
            let edits_prepared = ordered_selected.finish(meter, edits_prepared);
            if let Err(error) = edits_prepared {
                return finish_owned(meter, by_module, Err(error), |meter, by_module| {
                    retire_edit_bucket_map(meter, by_module, by_module_capacity)
                });
            }

            let mut renames = Vec::new();
            let mut renames_capacity = 0;
            let renames_prepared = (|| -> Result<(), RenameError> {
                for &(identity, new_name) in &ordered_changes {
                    meter.work(1)?;
                    let Identity::Module(index) = identity else {
                        continue;
                    };
                    let old_file = &self.modules[*index].path;
                    let file_name = format_owned_text(meter, format_args!("{new_name}.wzi"))?;
                    let new = project::replace_file_name_with_request(
                        request,
                        Path::new(old_file),
                        file_name.as_ref(),
                    );
                    let new = finish_owned(meter, file_name, new, |meter, file_name| {
                        retire_text(meter, file_name)
                    })?;
                    let prepared = (|| -> Result<Option<FileRename>, RenameError> {
                        let new_file = project::path_text_with_request(request, &new)?;
                        if text_eq(meter, old_file, &new_file)? {
                            retire_owned_text(meter, new_file)?;
                            return Ok(None);
                        }
                        let same_destination = same_path(request, old_file, &new_file)?;
                        let mut destination_exists = false;
                        for (other, module) in self.modules.iter().enumerate() {
                            meter.work(1)?;
                            if other != *index && same_path(request, &module.path, &new_file)? {
                                destination_exists = true;
                                break;
                            }
                        }
                        if !same_destination {
                            meter.work(1)?;
                            meter.poll()?;
                            match std::fs::symlink_metadata(&new) {
                                Ok(_) => destination_exists = true,
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                                Err(error) => {
                                    let message = format_owned_text(
                                        meter,
                                        format_args!(
                                            "cannot inspect rename destination {}: {error}",
                                            new.display()
                                        ),
                                    )?;
                                    let failure = failure_owned(
                                        meter,
                                        "rename-destination-unreadable",
                                        message,
                                    );
                                    retire_owned_text(meter, new_file)?;
                                    return Err(failure);
                                }
                            }
                            meter.poll()?;
                        }
                        if destination_exists {
                            let message = format_owned_text(
                                meter,
                                format_args!(
                                    "cannot rename {} to {} because the destination exists",
                                    old_file, new_file
                                ),
                            )?;
                            let failure =
                                failure_owned(meter, "rename-destination-exists", message);
                            retire_owned_text(meter, new_file)?;
                            return Err(failure);
                        }
                        Ok(Some(FileRename {
                            old_file: copy_owned_text(meter, old_file)?,
                            new_file,
                            revision: self.revisions[*index],
                        }))
                    })();
                    let prepared = finish_owned(meter, new, prepared, |meter, _| {
                        project::charge_path_retirement_walk(request)?;
                        meter.poll()
                    })?;
                    if let Some(rename) = prepared {
                        push_node(meter, &mut renames, &mut renames_capacity, rename)?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = renames_prepared {
                let result = finish_owned(meter, renames, Err(error), |meter, renames| {
                    retire_file_renames(meter, renames, renames_capacity)
                });
                return finish_owned(meter, by_module, result, |meter, by_module| {
                    retire_edit_bucket_map(meter, by_module, by_module_capacity)
                });
            }

            if let Err(error) = self.validate_virtual(request, role, &by_module, &renames, &changes)
            {
                let result = finish_owned(meter, renames, Err(error), |meter, renames| {
                    retire_file_renames(meter, renames, renames_capacity)
                });
                return finish_owned(meter, by_module, result, |meter, by_module| {
                    retire_edit_bucket_map(meter, by_module, by_module_capacity)
                });
            }

            let mut ordered = Vec::new();
            let mut ordered_capacity = 0;
            charge_collection_retirement_walk(meter, by_module_capacity, by_module.len())?;
            for entry in by_module {
                push_slot(meter, &mut ordered, &mut ordered_capacity, entry)?;
            }
            meter.sort(
                u64_len(meter, ordered.len())?,
                u64_len(meter, ordered.len())?
                    .checked_mul(MODULE_KEY_BYTES)
                    .ok_or_else(|| meter.overflow_error())?,
            )?;
            ordered.sort_by_key(|(module, _)| *module);
            charge_collection_retirement_walk(meter, ordered_capacity, ordered.len())?;
            let mut edits = Vec::new();
            let mut edits_capacity = 0;
            for (module, bucket) in ordered {
                meter.work(1)?;
                let value = WorkspaceEdits {
                    file: copy_owned_text(meter, &self.modules[module].path)?,
                    revision: self.revisions[module],
                    edits: bucket.values,
                };
                push_node(meter, &mut edits, &mut edits_capacity, value)?;
            }
            let mut rename_key_bytes = 0u64;
            for rename in &renames {
                meter.work(1)?;
                rename_key_bytes = rename_key_bytes
                    .checked_add(u64_len(meter, rename.old_file.len())?)
                    .ok_or_else(|| meter.overflow_error())?;
            }
            meter.sort(u64_len(meter, renames.len())?, rename_key_bytes)?;
            renames.sort_by(|left, right| left.old_file.cmp(&right.old_file));
            admit_aggregate_owner(meter)?;
            meter.poll()?;
            Ok(WorkspaceChange { edits, renames })
        })();
        let built = finish_owned(meter, ordered_changes, built, |meter, ordered_changes| {
            retire_collection(
                meter,
                ordered_changes.iter(),
                ordered_changes_capacity != 0,
                |_, _| Ok(()),
            )
        });
        finish_owned(meter, changes, built, |meter, changes| {
            retire_change_map(meter, changes, changes_capacity)
        })
    }
}

fn publish_default_rename<T>(
    request: &CompilerRequest,
    result: Result<T, RenameError>,
) -> Result<T, RenameError> {
    match result {
        Ok(value) => {
            request.try_publish()?;
            Ok(value)
        }
        Err(error @ RenameError::Rejected(_)) => {
            request.try_publish()?;
            Err(error)
        }
        Err(error @ RenameError::Compiler(_)) => Err(error),
    }
}

fn failure(budget: &dyn Budget, code: &'static str, message: &str) -> RenameError {
    match admit_aggregate_owner(budget).and_then(|()| copy_owned_text(budget, message)) {
        Ok(message) => RenameError::Rejected(RenameFailure { code, message }),
        Err(error) => RenameError::Compiler(error),
    }
}

fn failure_owned(budget: &dyn Budget, code: &'static str, message: String) -> RenameError {
    match admit_aggregate_owner(budget) {
        Ok(()) => RenameError::Rejected(RenameFailure { code, message }),
        Err(error) => RenameError::Compiler(error),
    }
}

fn same_path(request: &CompilerRequest, left: &str, right: &str) -> Result<bool, CompilerError> {
    project::same_file_with_request(request, left, right)
}

fn module_index(
    budget: &dyn Budget,
    modules: usize,
    id: ModuleId,
) -> Result<Option<usize>, CompilerError> {
    budget.work(1)?;
    let index = id.0 as usize;
    Ok(index
        .checked_sub(crate::check::world::STD_MODULES)
        .filter(|index| *index < modules))
}

#[cfg(test)]
mod tests;
