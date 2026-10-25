use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::Path;

use serde::Serialize;

use super::Session;
#[cfg(test)]
use super::copy_temporary_text;
use crate::ast::{self, ExprId, PatId, TypeId};
use crate::check::effects::EffectId;
use crate::check::types::{ConstId, EnumId, FnId, InterfaceId, ModuleId, StructId, Ty};
use crate::check::world::TypeDef;
use crate::check::{ArgSource, CallTarget, NameRes, PatRes};
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth,
    append_owned_text, copy_owned_text, finish_owned, format_owned_text, next_len, reserve_map,
    reserve_set, reserve_vec, retire_aggregate_owner, retire_collection, retire_owned_text,
    retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole};
use crate::diagnostics::{Severity, TextEdit};
use crate::naming::{NameClass, canonicalize_in, is_canonical_in};
use crate::project;
use crate::span::Span;

const IDENTITY_KEY_BYTES: u64 = 24;
const MODULE_KEY_BYTES: u64 = 8;
const SPAN_KEY_BYTES: u64 = 16;
#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceEdits {
    pub file: String,
    pub revision: u64,
    pub edits: Vec<TextEdit>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileRename {
    pub old_file: String,
    pub new_file: String,
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceChange {
    pub edits: Vec<WorkspaceEdits>,
    pub renames: Vec<FileRename>,
}

#[derive(Clone, Debug, Serialize)]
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

impl std::fmt::Display for RenameFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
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

impl std::fmt::Display for RenameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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
    fn new(meter: &dyn Budget, world: &crate::check::world::World) -> Result<Self, CompilerError> {
        admit_aggregate_owner(meter)?;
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
            let id = u32::try_from(id).map_err(|_| meter.overflow_error())?;
            index.insert(meter, (kind, module, span), id)?;
        }
        meter.poll()?;
        Ok(index)
    }

    fn insert(
        &mut self,
        meter: &dyn Budget,
        key: (DeclarationKind, ModuleId, Span),
        id: u32,
    ) -> Result<(), CompilerError> {
        const KEY_BYTES: u64 = 1 + MODULE_KEY_BYTES + SPAN_KEY_BYTES;
        meter.lookup(KEY_BYTES)?;
        if self.values.contains_key(&key) {
            return meter.poll();
        }
        let required = next_len(meter, self.values.len())?;
        admit_collection_growth(meter, self.capacity, required)?;
        meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        if u64_len(meter, required)? > self.capacity {
            meter.work(
                u64_len(meter, self.values.len())?
                    .checked_mul(KEY_BYTES)
                    .ok_or_else(|| meter.overflow_error())?,
            )?;
        }
        reserve_map(meter, &mut self.values, &mut self.capacity, required)?;
        meter.nodes(1)?;
        meter.lookup(KEY_BYTES)?;
        self.values.insert(key, id);
        meter.poll()
    }

    fn get(
        &self,
        meter: &dyn Budget,
        kind: DeclarationKind,
        module: ModuleId,
        span: Span,
    ) -> Result<Option<u32>, CompilerError> {
        meter.lookup(1 + MODULE_KEY_BYTES + SPAN_KEY_BYTES)?;
        let id = self.values.get(&(kind, module, span)).copied();
        meter.poll()?;
        Ok(id)
    }

    fn retire(&self, meter: &dyn Budget) -> Result<(), CompilerError> {
        retire_aggregate_owner(meter)?;
        charge_collection_retirement_walk(meter, self.capacity, self.values.len())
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

type SelectedKey = (usize, u32, u32);

struct SelectedBuckets<'a> {
    values: std::vec::IntoIter<(SelectedKey, Bucket<&'a Occurrence>)>,
    has_shell: bool,
}

impl<'a> SelectedBuckets<'a> {
    fn new(values: Vec<(SelectedKey, Bucket<&'a Occurrence>)>, capacity: u64) -> Self {
        Self {
            values: values.into_iter(),
            has_shell: capacity != 0,
        }
    }

    fn next(
        &mut self,
        meter: &dyn Budget,
    ) -> Result<Option<(SelectedKey, Bucket<&'a Occurrence>)>, CompilerError> {
        if self.values.as_slice().is_empty() {
            return Ok(None);
        }
        meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        let value = self
            .values
            .next()
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        meter.poll()?;
        Ok(Some(value))
    }

    fn finish<R, E>(self, meter: &dyn Budget, result: Result<R, E>) -> Result<R, E>
    where
        E: From<CompilerError>,
    {
        finish_owned(meter, self, result, |meter, selected| {
            retire_collection(
                meter,
                selected.values.as_slice().iter(),
                selected.has_shell,
                |meter, (_, bucket)| retire_selected_bucket(meter, bucket),
            )
        })
    }
}

fn retire_selected_bucket(
    meter: &dyn Budget,
    bucket: &Bucket<&Occurrence>,
) -> Result<(), CompilerError> {
    retire_collection(meter, bucket.values.iter(), bucket.capacity != 0, |_, _| {
        Ok(())
    })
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
            self.build_change(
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
                root: self.role.root.clone(),
                purpose: AnalysisPurpose::Speculation { selection },
            };
            self.build_change(
                request,
                &role,
                &occurrences.values,
                changes,
                changes_capacity,
            )
        })();
        finish_owned(meter, occurrences, changed, retire_occurrences)
    }

    fn require_complete_project(&self, meter: &dyn Budget) -> Result<(), RenameError> {
        meter.work(1)?;
        if self.complete_project {
            Ok(())
        } else {
            Err(failure(
                meter,
                "incomplete-project",
                "semantic rename needs the complete project, including files that may contain reverse uses",
            ))
        }
    }

    fn build_change(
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

    #[cfg(test)]
    fn collect_virtual_modules(
        &self,
        request: &CompilerRequest,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
        mut analyze: impl FnMut(
            &project::ModuleData,
            &str,
            &str,
            String,
        ) -> Result<project::ModuleData, CompilerError>,
    ) -> Result<Vec<project::ModuleData>, RenameError> {
        project::admit_module_data_collection_owner(request)?;
        let meter = request.control();
        let mut modules = Vec::new();
        let mut modules_capacity = 0;
        let collected = (|| -> Result<(), RenameError> {
            reserve_vec(
                meter,
                &mut modules,
                &mut modules_capacity,
                self.modules.len(),
            )?;
            for (index, module) in self.modules.iter().enumerate() {
                meter.work(1)?;
                meter.lookup(MODULE_KEY_BYTES)?;
                let source = match edits.get(&index) {
                    Some(edits) => {
                        apply_edits(meter, &module.source, &edits.values)?.ok_or_else(|| {
                            failure(meter, "overlapping-renames", "the workspace edits overlap")
                        })?
                    }
                    None => copy_temporary_text(meter, &module.source)?,
                };
                meter.lookup(IDENTITY_KEY_BYTES)?;
                let name = copy_owned_text(
                    meter,
                    changes
                        .get(&Identity::Module(index))
                        .map_or(module.name.as_str(), String::as_str),
                )?;
                let mut path = module.path.as_str();
                for rename in renames {
                    meter.work(1)?;
                    if same_path(request, &rename.old_file, &module.path)? {
                        path = &rename.new_file;
                        break;
                    }
                }
                project::admit_module_data_owner(request)?;
                let analyzed = analyze(module, &name, path, source);
                let analyzed = finish_owned(meter, name, analyzed, |meter, name| {
                    retire_text(meter, name)
                })?;
                crate::compiler_control::materialize::push_prepared(
                    meter,
                    &mut modules,
                    &mut modules_capacity,
                    analyzed,
                )?;
            }
            Ok(())
        })();
        if let Err(error) = collected {
            return finish_owned(meter, modules, Err(error), |_, modules| {
                project::charge_module_data_collection_retirement_walk(request, modules)
            });
        }
        Ok(modules)
    }

    fn validate_virtual(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
    ) -> Result<(), RenameError> {
        let meter = request.control();
        meter.nodes(1)?;
        {
            let mut inputs = Vec::new();
            let mut capacity = 0;
            let collected = (|| -> Result<(), RenameError> {
                for (index, module) in self.modules.iter().enumerate() {
                    meter.lookup(MODULE_KEY_BYTES)?;
                    meter.lookup(IDENTITY_KEY_BYTES)?;
                    let name = changes
                        .get(&Identity::Module(index))
                        .map_or(module.name.as_str(), String::as_str);
                    let mut path = module.path.as_str();
                    for rename in renames {
                        meter.work(1)?;
                        if same_path(request, &rename.old_file, &module.path)? {
                            path = &rename.new_file;
                            break;
                        }
                    }
                    let source_edits = edits.get(&index);
                    let input = if source_edits.is_none()
                        && text_eq(meter, name, &module.name)?
                        && text_eq(meter, path, &module.path)?
                    {
                        None
                    } else {
                        let source = match source_edits {
                            Some(edits) => apply_edits(meter, &module.source, &edits.values)?
                                .ok_or_else(|| {
                                    failure(
                                        meter,
                                        "overlapping-renames",
                                        "the workspace edits overlap",
                                    )
                                })?,
                            None => copy_owned_text(meter, &module.source)?,
                        };
                        Some((
                            copy_owned_text(meter, name)?,
                            copy_owned_text(meter, path)?,
                            source,
                        ))
                    };
                    push_slot(meter, &mut inputs, &mut capacity, input)?;
                }
                Ok(())
            })();
            let validated = (|| -> Result<(), RenameError> {
                collected?;
                let entry =
                    virtual_project_entry(meter, &self.modules, &inputs)?.unwrap_or(self.entry);
                self.with_candidate(request, role, entry, |index, _| Ok(inputs[index].take()), |view| -> Result<(), RenameError> {
                let checked = view.checked();
                let before = error_counts(meter, &self.checked)?;
                let after = error_counts(meter, checked)?;
                let compared = (|| -> Result<(), RenameError> {
                    let mut ordered_after = Vec::new();
                    let mut ordered_after_capacity = 0;
                    let mut code_bytes = 0u64;
                    for (&code, &count) in &after.values {
                        code_bytes = code_bytes
                            .checked_add(u64_len(meter, code.len())?)
                            .ok_or_else(|| meter.overflow_error())?;
                        push_slot(
                            meter,
                            &mut ordered_after,
                            &mut ordered_after_capacity,
                            (code, count),
                        )?;
                    }
                    meter.sort(u64_len(meter, ordered_after.len())?, code_bytes)?;
                    ordered_after.sort_by_key(|(code, _)| *code);
                    charge_collection_retirement_walk(
                        meter,
                        ordered_after_capacity,
                        ordered_after.len(),
                    )?;
                    for (code, count) in ordered_after {
                        meter.work(1)?;
                        meter.lookup(u64_len(meter, code.len())?)?;
                        if count > before.values.get(code).copied().unwrap_or(0) {
                            let mut found = None;
                            for (index, tables) in checked.module_tables.iter().enumerate() {
                                meter.work(1)?;
                                for diagnostic in &tables.diagnostics {
                                    meter.work(1)?;
                                    if text_eq(meter, diagnostic.code, code)? {
                                        found = Some((index, diagnostic));
                                        break;
                                    }
                                }
                                if found.is_some() {
                                    break;
                                }
                            }
                            let detail = if let Some((index, diagnostic)) = found {
                                format_owned_text(
                                    meter,
                                    format_args!(
                                        "{} at byte {} `{}`",
                                        diagnostic.message,
                                        diagnostic.span.start,
                                        diagnostic.span.text(&view.modules[index].source)
                                    ),
                                )?
                            } else {
                                copy_owned_text(
                                    meter,
                                    "the renamed program no longer resolves the same way",
                                )?
                            };
                            let message = format_owned_text(
                                meter,
                                format_args!(
                                    "the rename would introduce `{code}` ({detail}); the project was left unchanged"
                                ),
                            )?;
                            let failure = failure_owned(meter, "rename-collision", message);
                            retire_owned_text(meter, detail)?;
                            return Err(failure);
                        }
                    }
                    if !same_semantics(meter, &self.checked, checked)? {
                        return Err(failure(
                            meter,
                            "rename-collision",
                            "the rename would change what an existing reference means; the project was left unchanged",
                        ));
                    }
                    meter.poll()?;
                    Ok(())
                })();
                let compared = finish_owned(meter, after, compared, |meter, after| {
                    charge_collection_retirement_walk(meter, after.capacity, after.values.len())
                });
                finish_owned(meter, before, compared, |meter, before| {
                    charge_collection_retirement_walk(meter, before.capacity, before.values.len())
                })
                })
            })();
            finish_owned(meter, inputs, validated, |meter, inputs| {
                retire_collection(meter, inputs.iter(), capacity != 0, |meter, input| {
                    if let Some((name, path, source)) = input {
                        retire_text(meter, name)?;
                        retire_text(meter, path)?;
                        retire_text(meter, source)?;
                    }
                    Ok(())
                })
            })
        }
    }

    fn semantic_occurrences(&self, meter: &dyn Budget) -> Result<Occurrences, CompilerError> {
        meter.work(1)?;
        let mut out = Occurrences::default();
        let declarations = DeclarationIndex::new(meter, &self.checked.world)?;
        let collected = (|| {
            for index in 0..self.modules.len() {
                meter.work(1)?;
                if self.modules[index].is_standard() {
                    continue;
                }
                self.collect_module_occurrences(meter, index, &declarations, &mut out)?;
            }
            Ok::<(), CompilerError>(())
        })();
        finish_owned(meter, declarations, collected, |meter, declarations| {
            declarations.retire(meter)
        })?;
        let mut key_bytes = 0u64;
        for occurrence in &out.values {
            meter.work(1)?;
            key_bytes = key_bytes
                .checked_add(occurrence_key_bytes(meter, occurrence)?)
                .ok_or_else(|| meter.overflow_error())?;
        }
        meter.sort(u64_len(meter, out.values.len())?, key_bytes)?;
        out.values.sort_by(occurrence_cmp);
        meter.work(u64_len(meter, out.values.len())?)?;
        let mut duplicates = 0usize;
        for pair in out.values.windows(2) {
            if pair[0] == pair[1] {
                duplicates = duplicates
                    .checked_add(1)
                    .ok_or_else(|| meter.overflow_error())?;
                retire_role(meter, &pair[1].role)?;
            }
        }
        meter.work(
            u64_len(meter, duplicates)?
                .checked_mul(COLLECTION_ELEMENT_RETIREMENT_WORK)
                .ok_or_else(|| meter.overflow_error())?,
        )?;
        out.values.dedup();
        meter.poll()?;
        Ok(out)
    }

    fn collect_module_occurrences(
        &self,
        meter: &dyn Budget,
        index: usize,
        declarations: &DeclarationIndex,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module_id = module_id(meter, index)?;
        let module = &self.modules[index].lowered.module;
        let world = &self.checked.world;
        let tables = &self.checked.module_tables[index];

        for binding in &tables.bindings {
            meter.work(1)?;
            push(
                meter,
                out,
                Identity::Binding(index, binding.decl),
                index,
                binding.decl,
                Role::Token,
                true,
            )?;
        }

        // A bound or a conformance's interface names an interface, never a
        // type, so the type walk below leaves these to `collect_interface`.
        let mut interfaces = Vec::new();
        let mut interfaces_capacity = 0;
        let collected = (|| -> Result<(), CompilerError> {
            for item in module.written_items() {
                meter.work(1)?;
                match item {
                    ast::Item::Import(import) => {
                        if let Some(binding) = import.bound_name()
                            && let Some(last) = import.path.last()
                        {
                            let identity = Identity::ImportBinding(index, binding.span);
                            let segment = copy_owned_text(meter, &last.text)?;
                            let role = if import.binding.is_some() {
                                Role::Alias {
                                    segment,
                                    path: (last.span.start, last.span.end),
                                }
                            } else {
                                Role::ImplicitImport { segment }
                            };
                            push(meter, out, identity, index, binding.span, role, true)?;
                            if let [module, _] = import.path.as_slice()
                                && let Some(target) = self.project_module(meter, &module.text)?
                            {
                                push(
                                    meter,
                                    out,
                                    Identity::Module(target),
                                    index,
                                    module.span,
                                    Role::Token,
                                    false,
                                )?;
                            }
                            if let Some(definition) =
                                self.imported_type(meter, index, &binding.text)?
                                && let Some(segment) = import.path.last()
                            {
                                push(
                                    meter,
                                    out,
                                    type_identity(definition),
                                    index,
                                    segment.span,
                                    Role::Token,
                                    false,
                                )?;
                            } else if let Some(target) =
                                map_get(meter, &world.module(module_id).imports, &binding.text)?
                                && let Some(target) =
                                    module_index(meter, self.modules.len(), *target)?
                                && let Some(segment) = import.path.last()
                            {
                                push(
                                    meter,
                                    out,
                                    Identity::Module(target),
                                    index,
                                    segment.span,
                                    Role::Token,
                                    false,
                                )?;
                            } else if let Some(identity) = self.imported_interface(meter, import)?
                                && let Some(segment) = import.path.last()
                            {
                                push(
                                    meter,
                                    out,
                                    identity,
                                    index,
                                    segment.span,
                                    Role::Token,
                                    false,
                                )?;
                            }
                        }
                    }
                    ast::Item::Struct(def) => {
                        if let Some(id) = declarations.get(
                            meter,
                            DeclarationKind::Struct,
                            module_id,
                            def.name.span,
                        )? {
                            let id = StructId(id);
                            push(
                                meter,
                                out,
                                Identity::Struct(id),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                            for (field, declared) in def.fields.iter().enumerate() {
                                meter.work(1)?;
                                let field =
                                    u32::try_from(field).map_err(|_| meter.overflow_error())?;
                                push(
                                    meter,
                                    out,
                                    Identity::Field(id, field),
                                    index,
                                    declared.name.span,
                                    Role::Token,
                                    true,
                                )?;
                            }
                        }
                        self.collect_generic_declarations(meter, index, &def.generics, out)?;
                        self.collect_bounds(
                            meter,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                    }
                    ast::Item::Enum(def) => {
                        if let Some(id) = declarations.get(
                            meter,
                            DeclarationKind::Enum,
                            module_id,
                            def.name.span,
                        )? {
                            let id = EnumId(id);
                            push(
                                meter,
                                out,
                                Identity::Enum(id),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                            for (variant, declared) in def.variants.iter().enumerate() {
                                meter.work(1)?;
                                let variant =
                                    u32::try_from(variant).map_err(|_| meter.overflow_error())?;
                                push(
                                    meter,
                                    out,
                                    Identity::Variant(id, variant),
                                    index,
                                    declared.name.span,
                                    Role::Token,
                                    true,
                                )?;
                                for (field, label) in declared.labels.iter().enumerate() {
                                    meter.work(1)?;
                                    let field =
                                        u32::try_from(field).map_err(|_| meter.overflow_error())?;
                                    push(
                                        meter,
                                        out,
                                        Identity::VariantField(id, variant, field),
                                        index,
                                        label.span,
                                        Role::Token,
                                        true,
                                    )?;
                                }
                            }
                        }
                        self.collect_generic_declarations(meter, index, &def.generics, out)?;
                        self.collect_bounds(
                            meter,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                    }
                    ast::Item::Fn(def) => {
                        meter.lookup(8)?;
                        let id = world.fn_id(module_id, def.site);
                        push(
                            meter,
                            out,
                            self.function_identity(meter, id)?,
                            index,
                            def.name.span,
                            Role::Token,
                            true,
                        )?;
                        self.collect_generic_declarations(meter, index, &def.generics, out)?;
                        self.collect_bounds(
                            meter,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                        if let Some(uses) = &def.uses {
                            self.collect_uses(meter, index, uses, out)?;
                        }
                    }
                    ast::Item::Const(def) => {
                        if let Some(id) = declarations.get(
                            meter,
                            DeclarationKind::Constant,
                            module_id,
                            def.name.span,
                        )? {
                            let id = ConstId(id);
                            push(
                                meter,
                                out,
                                Identity::Constant(id),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                        }
                    }
                    ast::Item::Effect(def) => {
                        self.collect_effect_paths(meter, index, &def.path, true, out)?;
                    }
                    ast::Item::Test(_) => {}
                    ast::Item::Interface(def) => {
                        if !def.name.text.is_empty() {
                            push(
                                meter,
                                out,
                                Identity::Interface(index, def.name.span),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                        }
                        self.collect_generic_declarations(meter, index, &def.generics, out)?;
                        self.collect_bounds(
                            meter,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                        let declared = self.declared_interface(meter, module_id, def)?;
                        for requirement in &def.requirements {
                            meter.work(1)?;
                            if let Some(interface) = declared {
                                let info = world.interface_info(interface);
                                let mut found = None;
                                for (position, registered) in info.requirements.iter().enumerate() {
                                    meter.work(1)?;
                                    if registered.span == requirement.span {
                                        found = Some(position);
                                        break;
                                    }
                                }
                                if let Some(position) = found {
                                    push(
                                        meter,
                                        out,
                                        Identity::Requirement(
                                            interface,
                                            u32::try_from(position)
                                                .map_err(|_| meter.overflow_error())?,
                                        ),
                                        index,
                                        requirement.name.span,
                                        Role::Token,
                                        true,
                                    )?;
                                }
                            }
                            self.collect_generic_declarations(
                                meter,
                                index,
                                &requirement.generics,
                                out,
                            )?;
                            self.collect_bounds(
                                meter,
                                index,
                                &requirement.generics,
                                out,
                                (&mut interfaces, &mut interfaces_capacity),
                            )?;
                            if let Some(uses) = &requirement.uses {
                                self.collect_uses(meter, index, uses, out)?;
                            }
                        }
                    }
                    ast::Item::Conform(def) => {
                        self.collect_type_path(meter, index, &def.target, out)?;
                        self.collect_generic_declarations(meter, index, &def.generics, out)?;
                        self.collect_bounds(
                            meter,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                        push_slot(
                            meter,
                            &mut interfaces,
                            &mut interfaces_capacity,
                            def.interface,
                        )?;
                        self.collect_interface(meter, index, def.interface, out)?;
                    }
                }
            }

            if interfaces.len() > 1 {
                meter.sort(
                    u64_len(meter, interfaces.len())?,
                    u64_len(meter, interfaces.len())?
                        .checked_mul(4)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                interfaces.sort_unstable_by_key(|id| id.0);
            }
            // A derived codec is generated from its declaration, so it has no
            // reference of its own to rename.
            let mut next = 0;
            for ty in 0..module.types.len() {
                meter.work(1)?;
                let ty = TypeId(u32::try_from(ty).map_err(|_| meter.overflow_error())?);
                if interfaces.get(next) == Some(&ty) {
                    next += 1;
                    continue;
                }
                if module.is_derived_span(module.ty(ty).span) {
                    continue;
                }
                self.collect_type(meter, index, ty, out)?;
            }
            for pat in 0..module.pats.len() {
                meter.work(1)?;
                let pat = PatId(u32::try_from(pat).map_err(|_| meter.overflow_error())?);
                if module.is_derived_span(module.pat(pat).span) {
                    continue;
                }
                self.collect_pattern(meter, index, pat, out)?;
            }
            for expr in 0..module.exprs.len() {
                meter.work(1)?;
                let expr = ExprId(u32::try_from(expr).map_err(|_| meter.overflow_error())?);
                if module.is_derived_span(module.expr(expr).span) {
                    continue;
                }
                self.collect_expr(meter, index, expr, out)?;
            }
            meter.poll()
        })();
        finish_owned(meter, interfaces, collected, |meter, interfaces| {
            charge_collection_retirement_walk(meter, interfaces_capacity, interfaces.len())
        })
    }

    fn collect_generic_declarations(
        &self,
        meter: &dyn Budget,
        index: usize,
        generics: &[ast::GenericParam],
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for generic in generics {
            meter.work(1)?;
            push(
                meter,
                out,
                Identity::Generic(index, generic.name.span),
                index,
                generic.name.span,
                Role::Token,
                true,
            )?;
        }
        meter.poll()
    }

    fn collect_bounds(
        &self,
        meter: &dyn Budget,
        index: usize,
        generics: &[ast::GenericParam],
        out: &mut Occurrences,
        (interfaces, capacity): (&mut Vec<TypeId>, &mut u64),
    ) -> Result<(), CompilerError> {
        for generic in generics {
            for bound in &generic.bounds {
                meter.work(1)?;
                push_slot(meter, interfaces, capacity, *bound)?;
                self.collect_interface(meter, index, *bound, out)?;
            }
        }
        meter.poll()
    }

    /// A bound or a conformance's interface. A derived trait is not an
    /// interface even where an interface of that name is declared, because the
    /// checker reads it as the trait.
    fn collect_interface(
        &self,
        meter: &dyn Budget,
        index: usize,
        id: TypeId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        meter.work(1)?;
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            return meter.poll();
        };
        match segments.as_slice() {
            [name] if crate::check::traits::Trait::parse(&name.text).is_none() => {
                if let Some(identity) = self.local_interface(meter, index, &name.text)? {
                    push(meter, out, identity, index, name.span, Role::Token, false)?;
                } else if let Some(identity) =
                    self.imported_interface_binding(meter, index, &name.text)?
                {
                    push(meter, out, identity, index, name.span, Role::Token, false)?;
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(meter, index, &binding.text)? {
                    push(meter, out, import, index, binding.span, Role::Token, false)?;
                    if let Some(target) = self.import_target(meter, index, &binding.text)?
                        && let Some(target) = module_index(meter, self.modules.len(), target)?
                        && let Some(identity) = self.local_interface(meter, target, &name.text)?
                    {
                        push(meter, out, identity, index, name.span, Role::Token, false)?;
                    }
                }
            }
            _ => {}
        }
        meter.poll()
    }

    fn collect_type(
        &self,
        meter: &dyn Budget,
        index: usize,
        id: TypeId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        meter.work(1)?;
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            if let ast::TypeRefKind::Fn {
                uses: Some(uses), ..
            } = &module.ty(id).kind
            {
                self.collect_uses(meter, index, uses, out)?;
            }
            return meter.poll();
        };
        self.collect_type_path(meter, index, segments, out)
    }

    /// A type path, which a conformance's target is too.
    fn collect_type_path(
        &self,
        meter: &dyn Budget,
        index: usize,
        segments: &[ast::Name],
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        match segments {
            [name] => {
                if let Some(generic) =
                    self.generic_identity(meter, index, &name.text, name.span.start)?
                {
                    push(meter, out, generic, index, name.span, Role::Token, false)?;
                } else if let Some(identity) =
                    self.imported_type_identity(meter, index, &name.text)?
                {
                    push(meter, out, identity, index, name.span, Role::Token, false)?;
                } else if let Some(identity) = self.local_type_identity(meter, index, &name.text)? {
                    push(meter, out, identity, index, name.span, Role::Token, false)?;
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(meter, index, &binding.text)? {
                    push(meter, out, import, index, binding.span, Role::Token, false)?;
                    if let Some(target) = self.import_target(meter, index, &binding.text)?
                        && let Some(identity) =
                            self.module_type_identity(meter, target, &name.text)?
                    {
                        push(meter, out, identity, index, name.span, Role::Token, false)?;
                    }
                }
            }
            _ => {}
        }
        meter.poll()
    }

    fn collect_pattern(
        &self,
        meter: &dyn Budget,
        index: usize,
        id: PatId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        meter.work(1)?;
        let ast::PatKind::Path { segments, args } = &module.pat(id).kind else {
            return meter.poll();
        };
        meter.lookup(4)?;
        let Some(resolution) = tables.pat_res.get(&id) else {
            return meter.poll();
        };
        match resolution {
            PatRes::Binding(_) => {
                if let [name] = segments.as_slice()
                    && let Some(identity) =
                        self.binding_identity(meter, index, &name.text, name.span.start)?
                {
                    push(meter, out, identity, index, name.span, Role::Token, false)?;
                }
            }
            PatRes::Variant {
                enm,
                variant,
                fields,
            } => {
                let labels = self.checked.world.enum_info(*enm).variant_labels(*variant);
                if let Some(args) = args
                    && !labels.is_empty()
                {
                    self.collect_pattern_fields(
                        meter,
                        index,
                        (args, fields),
                        |field| {
                            labels.get(field as usize).map(|label| {
                                (
                                    Identity::VariantField(*enm, *variant, field),
                                    label.as_str(),
                                )
                            })
                        },
                        out,
                    )?;
                }
                if segments.len() == 3
                    && let Some(identity) = self.import_identity(meter, index, &segments[0].text)?
                {
                    push(
                        meter,
                        out,
                        identity,
                        index,
                        segments[0].span,
                        Role::Token,
                        false,
                    )?;
                }
                if segments.len() > 1 {
                    let qualifier = &segments[segments.len() - 2];
                    let identity = if segments.len() == 2 {
                        self.imported_type_identity_for(
                            meter,
                            index,
                            &qualifier.text,
                            TypeDef::Enum(*enm),
                        )?
                        .unwrap_or(Identity::Enum(*enm))
                    } else {
                        Identity::Enum(*enm)
                    };
                    push(
                        meter,
                        out,
                        identity,
                        index,
                        qualifier.span,
                        Role::Token,
                        false,
                    )?;
                }
                if let Some(name) = segments.last() {
                    push(
                        meter,
                        out,
                        Identity::Variant(*enm, *variant),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    )?;
                }
            }
            PatRes::Struct {
                id: structure,
                fields,
            } => {
                if let Some(name) = segments.last() {
                    if segments.len() == 2
                        && let Some(identity) =
                            self.import_identity(meter, index, &segments[0].text)?
                    {
                        push(
                            meter,
                            out,
                            identity,
                            index,
                            segments[0].span,
                            Role::Token,
                            false,
                        )?;
                    }
                    let identity = if segments.len() == 1 {
                        self.imported_type_identity_for(
                            meter,
                            index,
                            &name.text,
                            TypeDef::Struct(*structure),
                        )?
                        .unwrap_or(Identity::Struct(*structure))
                    } else {
                        Identity::Struct(*structure)
                    };
                    push(meter, out, identity, index, name.span, Role::Token, false)?;
                }
                if let Some(args) = args {
                    let names = &self.checked.world.struct_info(*structure).fields;
                    self.collect_pattern_fields(
                        meter,
                        index,
                        (args, fields),
                        |field| {
                            names.get(field as usize).map(|(name, _)| {
                                (Identity::Field(*structure, field), name.as_str())
                            })
                        },
                        out,
                    )?;
                }
            }
        }
        meter.poll()
    }

    /// `declared` names a destructured field's identity and declared name.
    fn collect_pattern_fields<'n>(
        &self,
        meter: &dyn Budget,
        index: usize,
        (args, fields): (&ast::PatArgs, &[(u32, PatId)]),
        declared: impl Fn(u32) -> Option<(Identity, &'n str)>,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        for (field, pattern) in fields {
            meter.work(1)?;
            let mut argument = None;
            for candidate in &args.args {
                meter.work(1)?;
                if candidate.pat == *pattern {
                    argument = Some(candidate);
                    break;
                }
            }
            let Some(argument) = argument else {
                continue;
            };
            meter.work(1)?;
            let Some((identity, field_name)) = declared(*field) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            if let Some(label) = &argument.label {
                push(meter, out, identity, index, label.span, Role::Token, false)?;
            } else if let ast::PatKind::Path {
                segments,
                args: None,
            } = &module.pat(*pattern).kind
                && let [explicit] = segments.as_slice()
            {
                let binding = self
                    .binding_identity(meter, index, &explicit.text, explicit.span.start)?
                    .unwrap_or(Identity::Binding(index, explicit.span));
                push(
                    meter,
                    out,
                    binding,
                    index,
                    explicit.span,
                    Role::ShorthandExplicit {
                        field: copy_owned_text(meter, field_name)?,
                    },
                    false,
                )?;
                push(
                    meter,
                    out,
                    identity,
                    index,
                    explicit.span,
                    Role::ShorthandField {
                        explicit: copy_owned_text(meter, &explicit.text)?,
                    },
                    false,
                )?;
            }
        }
        meter.poll()
    }

    fn collect_expr(
        &self,
        meter: &dyn Budget,
        index: usize,
        id: ExprId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        meter.work(1)?;
        let expr = module.expr(id);
        meter.lookup(4)?;
        if let Some(resolution) = tables.name_res.get(&id).copied()
            && let Some(mut identity) =
                self.name_identity(meter, index, resolution, expr.span.start)?
        {
            let span = terminal_name_span(expr).unwrap_or(expr.span);
            if let (NameRes::StructCtor(structure), ast::ExprKind::Name(name)) =
                (resolution, &expr.kind)
                && let Some(import) =
                    self.imported_type_identity_for(meter, index, name, TypeDef::Struct(structure))?
            {
                identity = import;
            }
            push(meter, out, identity, index, span, Role::Token, false)?;
            if let NameRes::Variant(enm, _) = resolution
                && let Some(span) = enum_qualifier_span(module, expr)
            {
                let identity = if enum_qualifier_is_bare(module, expr) {
                    self.imported_type_identity_for(
                        meter,
                        index,
                        span.text(&self.modules[index].source),
                        TypeDef::Enum(enm),
                    )?
                    .unwrap_or(Identity::Enum(enm))
                } else {
                    Identity::Enum(enm)
                };
                push(meter, out, identity, index, span, Role::Token, false)?;
            }
        }
        match &expr.kind {
            ast::ExprKind::Field { base, name, .. } => {
                meter.lookup(4)?;
                if let Some(field) = tables.field_res.get(&id).copied()
                    && let Some(structure) = self.receiver_struct(meter, index, *base)?
                {
                    push(
                        meter,
                        out,
                        Identity::Field(structure, field),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    )?;
                }
                self.collect_import_base(meter, index, *base, out)?;
            }
            ast::ExprKind::MethodCall {
                base, name, args, ..
            } => {
                meter.lookup(4)?;
                if let Some(call) = tables.call_res.get(&id) {
                    if let Some(identity) = self.target_identity(meter, call.target)? {
                        push(meter, out, identity, index, name.span, Role::Token, false)?;
                    }
                    if let CallTarget::Variant(enm, _) = call.target
                        && let Some(span) = terminal_name_span(module.expr(*base))
                    {
                        let identity = if matches!(module.expr(*base).kind, ast::ExprKind::Name(_))
                        {
                            self.imported_type_identity_for(
                                meter,
                                index,
                                span.text(&self.modules[index].source),
                                TypeDef::Enum(enm),
                            )?
                            .unwrap_or(Identity::Enum(enm))
                        } else {
                            Identity::Enum(enm)
                        };
                        push(meter, out, identity, index, span, Role::Token, false)?;
                    }
                    self.collect_call_arguments(meter, index, call.target, &call.args, args, out)?;
                }
                meter.lookup(4)?;
                if let Some(field) = tables.field_res.get(&id).copied()
                    && let Some(structure) = self.receiver_struct(meter, index, *base)?
                {
                    push(
                        meter,
                        out,
                        Identity::Field(structure, field),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    )?;
                }
                self.collect_import_base(meter, index, *base, out)?;
            }
            ast::ExprKind::Call { callee, args, .. } => {
                meter.lookup(4)?;
                if let Some(call) = tables.call_res.get(&id) {
                    let callee = module.expr(*callee);
                    if let Some(mut identity) = self.target_identity(meter, call.target)? {
                        let span = terminal_name_span(callee).unwrap_or(callee.span);
                        if let (CallTarget::StructCtor(structure), ast::ExprKind::Name(name)) =
                            (call.target, &callee.kind)
                            && let Some(import) = self.imported_type_identity_for(
                                meter,
                                index,
                                name,
                                TypeDef::Struct(structure),
                            )?
                        {
                            identity = import;
                        }
                        push(meter, out, identity, index, span, Role::Token, false)?;
                    }
                    if let CallTarget::Variant(enm, _) = call.target
                        && let Some(span) = enum_qualifier_span(module, callee)
                    {
                        let identity = if enum_qualifier_is_bare(module, callee) {
                            self.imported_type_identity_for(
                                meter,
                                index,
                                span.text(&self.modules[index].source),
                                TypeDef::Enum(enm),
                            )?
                            .unwrap_or(Identity::Enum(enm))
                        } else {
                            Identity::Enum(enm)
                        };
                        push(meter, out, identity, index, span, Role::Token, false)?;
                    }
                    self.collect_call_arguments(meter, index, call.target, &call.args, args, out)?;
                }
            }
            _ => {}
        }
        meter.poll()
    }

    fn collect_call_arguments(
        &self,
        meter: &dyn Budget,
        index: usize,
        target: CallTarget,
        sources: &[ArgSource],
        args: &[ast::Arg],
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for (parameter, source) in sources.iter().enumerate() {
            meter.work(1)?;
            let ArgSource::Given(argument) = source else {
                continue;
            };
            if matches!(target, CallTarget::StructUpdate(_)) && *argument == 0 {
                continue;
            }
            let Some(argument) = args.get(*argument as usize) else {
                continue;
            };
            match target {
                CallTarget::Fn(function) => {
                    if let Some(label) = &argument.label
                        && let Some(identity) =
                            self.parameter_identity(meter, function, parameter)?
                    {
                        push(meter, out, identity, index, label.span, Role::Token, false)?;
                    }
                }
                CallTarget::StructCtor(_)
                | CallTarget::StructUpdate(_)
                | CallTarget::Variant(_, _) => {
                    let field = u32::try_from(parameter).map_err(|_| meter.overflow_error())?;
                    let world = &self.checked.world;
                    let (field_identity, field_name) = match target {
                        CallTarget::StructCtor(structure) | CallTarget::StructUpdate(structure) => {
                            meter.work(1)?;
                            let Some((name, _)) =
                                world.struct_info(structure).fields.get(field as usize)
                            else {
                                return Err(meter.stop_error(CompilerError::Invalidated));
                            };
                            (Identity::Field(structure, field), name.as_str())
                        }
                        CallTarget::Variant(enm, variant) => {
                            let Some(label) = world
                                .enum_info(enm)
                                .variant_labels(variant)
                                .get(field as usize)
                            else {
                                continue;
                            };
                            (Identity::VariantField(enm, variant, field), label.as_str())
                        }
                        _ => unreachable!("matched a constructor"),
                    };
                    if let Some(label) = &argument.label {
                        push(
                            meter,
                            out,
                            field_identity,
                            index,
                            label.span,
                            Role::Token,
                            false,
                        )?;
                    } else if let ast::ExprKind::Name(explicit) =
                        &self.modules[index].lowered.module.expr(argument.value).kind
                    {
                        let span = self.modules[index].lowered.module.expr(argument.value).span;
                        meter.lookup(4)?;
                        if let Some(resolution) = self.checked.module_tables[index]
                            .name_res
                            .get(&argument.value)
                            .copied()
                            && let Some(identity) =
                                self.name_identity(meter, index, resolution, span.start)?
                        {
                            push(
                                meter,
                                out,
                                identity,
                                index,
                                span,
                                Role::ShorthandExplicit {
                                    field: copy_owned_text(meter, field_name)?,
                                },
                                false,
                            )?;
                            push(
                                meter,
                                out,
                                field_identity,
                                index,
                                span,
                                Role::ShorthandField {
                                    explicit: copy_owned_text(meter, explicit)?,
                                },
                                false,
                            )?;
                        }
                    }
                }
                CallTarget::Builtin(_) | CallTarget::Value | CallTarget::Requirement { .. } => {}
            }
        }
        meter.poll()
    }

    fn collect_import_base(
        &self,
        meter: &dyn Budget,
        index: usize,
        base: ExprId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        meter.work(1)?;
        let ast::ExprKind::Name(name) = &module.expr(base).kind else {
            return meter.poll();
        };
        meter.lookup(4)?;
        if self.checked.module_tables[index]
            .name_res
            .contains_key(&base)
        {
            return meter.poll();
        }
        if let Some(identity) = self.import_identity(meter, index, name)? {
            push(
                meter,
                out,
                identity,
                index,
                module.expr(base).span,
                Role::Token,
                false,
            )?;
        }
        meter.poll()
    }

    fn collect_uses(
        &self,
        meter: &dyn Budget,
        index: usize,
        uses: &ast::UsesClause,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for effect in &uses.effects {
            meter.work(1)?;
            self.collect_effect_paths(meter, index, &effect.segments, false, out)?;
        }
        meter.poll()
    }

    fn collect_effect_paths(
        &self,
        meter: &dyn Budget,
        index: usize,
        segments: &[ast::Name],
        declaration: bool,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = module_id(meter, index)?;
        if !declaration
            && let Some(first) = segments.first()
            && let Some(target) = self.import_target(meter, index, &first.text)?
        {
            if let Some(identity) = self.import_identity(meter, index, &first.text)? {
                push(meter, out, identity, index, first.span, Role::Token, false)?;
            }
            let standard = target.0 < crate::check::world::STD_MODULES as u32;
            let mut relative = String::new();
            let mut relative_capacity = 0;
            let collected = (|| {
                for end in 2..=segments.len() {
                    meter.work(1)?;
                    if !relative.is_empty() {
                        append_owned_text(meter, &mut relative, &mut relative_capacity, ".")?;
                    }
                    append_owned_text(
                        meter,
                        &mut relative,
                        &mut relative_capacity,
                        &segments[end - 1].text,
                    )?;
                    let id = if standard {
                        let path = format_owned_text(
                            meter,
                            format_args!("{}.{}", self.checked.world.module(target).name, relative),
                        )?;
                        let found = effect_lookup(meter, &self.checked.world.effects, None, &path);
                        finish_owned(meter, path, found, |meter, path| retire_text(meter, path))?
                    } else {
                        effect_lookup(meter, &self.checked.world.effects, Some(target), &relative)?
                    };
                    if let Some(id) = id {
                        push(
                            meter,
                            out,
                            Identity::Effect(id),
                            index,
                            segments[end - 1].span,
                            Role::Token,
                            false,
                        )?;
                    }
                }
                meter.poll()
            })();
            return finish_owned(meter, relative, collected, |meter, relative| {
                retire_text(meter, relative)
            });
        }

        let mut path = String::new();
        let mut path_capacity = 0;
        let collected = (|| {
            for (end, segment) in segments.iter().enumerate() {
                meter.work(1)?;
                if !path.is_empty() {
                    append_owned_text(meter, &mut path, &mut path_capacity, ".")?;
                }
                append_owned_text(meter, &mut path, &mut path_capacity, &segment.text)?;
                let id = if declaration {
                    effect_lookup(meter, &self.checked.world.effects, Some(module), &path)?
                } else {
                    resolve_effect(meter, &self.checked.world, module, &segments[..=end], &path)?
                };
                if let Some(id) = id {
                    push(
                        meter,
                        out,
                        Identity::Effect(id),
                        index,
                        segment.span,
                        Role::Token,
                        declaration,
                    )?;
                }
            }
            meter.poll()
        })();
        finish_owned(meter, path, collected, |meter, path| {
            retire_text(meter, path)
        })
    }

    fn identity_name<'a>(
        &'a self,
        meter: &dyn Budget,
        identity: Identity,
    ) -> Result<Option<(&'a str, NameClass)>, CompilerError> {
        let world = &self.checked.world;
        meter.work(1)?;
        let value = match identity {
            Identity::Module(index) => self
                .modules
                .get(index)
                .map(|module| (module.name.as_str(), NameClass::Snake)),
            Identity::ImportBinding(index, span) => Some((
                span.text(&self.modules[index].source),
                self.import_binding_class(meter, index, span)?,
            )),
            Identity::Function(id) => Some((world.fn_info(id).name.as_str(), NameClass::Snake)),
            Identity::Constant(id) => Some((world.const_info(id).name.as_str(), NameClass::Snake)),
            Identity::Struct(id) => {
                Some((world.struct_info(id).name.as_str(), NameClass::UpperCamel))
            }
            Identity::Enum(id) => Some((world.enum_info(id).name.as_str(), NameClass::UpperCamel)),
            Identity::Variant(id, variant) => world
                .enum_info(id)
                .variants
                .get(variant as usize)
                .map(|(name, _)| (name.as_str(), NameClass::UpperCamel)),
            Identity::Field(id, field) => world
                .struct_info(id)
                .fields
                .get(field as usize)
                .map(|(name, _)| (name.as_str(), NameClass::Snake)),
            Identity::VariantField(id, variant, field) => world
                .enum_info(id)
                .variant_labels(variant)
                .get(field as usize)
                .map(|name| (name.as_str(), NameClass::Snake)),
            Identity::Generic(index, span) => Some((
                span.text(&self.modules[index].source),
                NameClass::UpperCamel,
            )),
            Identity::Binding(index, span) => {
                Some((span.text(&self.modules[index].source), NameClass::Binder))
            }
            Identity::Interface(index, span) => Some((
                span.text(&self.modules[index].source),
                NameClass::UpperCamel,
            )),
            Identity::Requirement(interface, requirement) => world
                .interface_info(interface)
                .requirements
                .get(requirement as usize)
                .map(|requirement| (requirement.name.as_str(), NameClass::Snake)),
            Identity::Effect(id) => {
                let path = world.effects.path(id);
                meter.work(
                    u64_len(meter, path.len())?
                        .checked_add(1)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                path.rsplit('.').next().map(|name| (name, NameClass::Snake))
            }
        };
        meter.poll()?;
        Ok(value)
    }

    fn name_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        resolution: NameRes,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        meter.work(1)?;
        let identity = match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                let Some(expr) = self.rename_expr_at(meter, index, offset)? else {
                    return Ok(None);
                };
                let ast::ExprKind::Name(name) = &self.modules[index].lowered.module.expr(expr).kind
                else {
                    return Ok(None);
                };
                self.binding_identity(meter, index, name, offset)?
            }
            NameRes::Const(id) => Some(Identity::Constant(id)),
            NameRes::Fn(id) => Some(self.function_identity(meter, id)?),
            NameRes::Variant(id, variant) => Some(Identity::Variant(id, variant)),
            NameRes::StructCtor(id) => Some(Identity::Struct(id)),
            NameRes::Builtin(_) => None,
        };
        meter.poll()?;
        Ok(identity)
    }

    /// What a call names: an implementation is renamed with its requirement.
    fn target_identity(
        &self,
        meter: &dyn Budget,
        target: CallTarget,
    ) -> Result<Option<Identity>, CompilerError> {
        Ok(match target {
            CallTarget::Fn(id) => Some(self.function_identity(meter, id)?),
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => Some(Identity::Struct(id)),
            CallTarget::Variant(id, variant) => Some(Identity::Variant(id, variant)),
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => Some(Identity::Requirement(interface, requirement)),
            CallTarget::Builtin(_) | CallTarget::Value => None,
        })
    }

    /// A function, or the requirement it implements.
    fn function_identity(&self, meter: &dyn Budget, id: FnId) -> Result<Identity, CompilerError> {
        let world = &self.checked.world;
        meter.work(1)?;
        let Some(conformance) = world.fn_info(id).conformance else {
            return Ok(Identity::Function(id));
        };
        let info = world.conformance_info(conformance);
        let Some(interface) = info.interface else {
            return Ok(Identity::Function(id));
        };
        for (position, implementation) in info.implementations.iter().enumerate() {
            meter.work(1)?;
            if *implementation == Some(id) {
                let requirement = u32::try_from(position).map_err(|_| meter.overflow_error())?;
                return Ok(Identity::Requirement(interface, requirement));
            }
        }
        Ok(Identity::Function(id))
    }

    /// The registered interface an `interface` item of `module` declares.
    fn declared_interface(
        &self,
        meter: &dyn Budget,
        module: ModuleId,
        def: &ast::InterfaceDef,
    ) -> Result<Option<InterfaceId>, CompilerError> {
        let world = &self.checked.world;
        meter.lookup(u64_len(meter, def.name.text.len())?)?;
        Ok(world
            .module(module)
            .interfaces
            .get(&def.name.text)
            .copied()
            .filter(|id| {
                let info = world.interface_info(*id);
                info.module == module && info.span == def.span
            }))
    }

    fn binding_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        let name_len = u32::try_from(name.len()).map_err(|_| meter.overflow_error())?;
        let declaration = Span::new(
            offset,
            offset
                .checked_add(name_len)
                .ok_or_else(|| meter.overflow_error())?,
        );
        let mut best: Option<(Span, (u32, u32))> = None;
        for binding in &self.checked.module_tables[index].bindings {
            meter.work(1)?;
            if !text_eq(meter, &binding.name, name)?
                || binding.over.start > offset
                || offset > binding.over.end
                || binding.decl != declaration && binding.visible_from > offset
            {
                continue;
            }
            let key = (binding.over.len(), u32::MAX - binding.decl.start);
            if best.is_none_or(|(_, best_key)| key < best_key) {
                best = Some((binding.decl, key));
            }
        }
        meter.poll()?;
        Ok(best.map(|(span, _)| Identity::Binding(index, span)))
    }

    fn generic_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        let module = &self.modules[index].lowered.module;
        let contains = |span: Span| span.start <= offset && offset <= span.end;
        // A conformance's parameters are in scope in its functions, and an
        // interface's in its requirements: the innermost scope comes first.
        let mut scopes: [Option<(Span, &[ast::GenericParam])>; 2] = [None, None];
        for item in module.written_items() {
            meter.work(1)?;
            let candidate = match item {
                ast::Item::Struct(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Enum(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Fn(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Conform(def) if contains(def.span) => {
                    Some((def.span, &def.generics[..]))
                }
                ast::Item::Interface(def) if contains(def.span) => {
                    for requirement in &def.requirements {
                        meter.work(1)?;
                        if contains(requirement.span) {
                            nest(&mut scopes, (requirement.span, &requirement.generics));
                        }
                    }
                    Some((def.span, &def.generics[..]))
                }
                _ => None,
            };
            if let Some(scope) = candidate {
                nest(&mut scopes, scope);
            }
        }
        for (_, generics) in scopes.into_iter().flatten() {
            for generic in generics {
                meter.work(1)?;
                if text_eq(meter, &generic.name.text, name)? {
                    return Ok(Some(Identity::Generic(index, generic.name.span)));
                }
            }
        }
        meter.poll()?;
        Ok(None)
    }

    fn local_type_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        let definition = map_get(
            meter,
            &self.checked.world.module(module_id(meter, index)?).types,
            name,
        )?;
        Ok(definition.map(|definition| type_identity(*definition)))
    }

    fn module_type_identity(
        &self,
        meter: &dyn Budget,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        meter.lookup(u64_len(meter, name.len())?)?;
        let result = self
            .checked
            .world
            .declared_type(module, name)
            .map(type_identity);
        meter.poll()?;
        Ok(result)
    }

    fn import_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if text_eq(meter, &binding.text, name)? {
                return Ok(Some(Identity::ImportBinding(index, binding.span)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// Interfaces are not registered until their checker lands, so this
    /// reads the declaration.
    fn local_interface(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            if let ast::Item::Interface(def) = item
                && !def.name.text.is_empty()
                && text_eq(meter, &def.name.text, name)?
            {
                return Ok(Some(Identity::Interface(index, def.name.span)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// The project module a path's first segment names.
    fn project_module(
        &self,
        meter: &dyn Budget,
        name: &str,
    ) -> Result<Option<usize>, CompilerError> {
        for (index, data) in self.modules.iter().enumerate() {
            meter.work(1)?;
            if !data.is_standard() && text_eq(meter, &data.name, name)? {
                return Ok(Some(index));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// `import shapes.Describe`, where `shapes` declares the interface.
    fn imported_interface(
        &self,
        meter: &dyn Budget,
        import: &ast::Import,
    ) -> Result<Option<Identity>, CompilerError> {
        let [module, name] = import.path.as_slice() else {
            return Ok(None);
        };
        for (target, data) in self.modules.iter().enumerate() {
            meter.work(1)?;
            if !data.is_standard() && text_eq(meter, &data.name, &module.text)? {
                return self.local_interface(meter, target, &name.text);
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// The import binding a bound names when that import brings an interface in.
    fn imported_interface_binding(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if text_eq(meter, &binding.text, name)? {
                let imported = self.imported_interface(meter, import)?;
                return Ok(imported.map(|_| Identity::ImportBinding(index, binding.span)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    fn imported_type_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        if self.imported_type(meter, index, name)?.is_none() {
            return Ok(None);
        }
        self.import_identity(meter, index, name)
    }

    fn imported_type_identity_for(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
        expected: TypeDef,
    ) -> Result<Option<Identity>, CompilerError> {
        if self.imported_type(meter, index, name)? != Some(expected) {
            return Ok(None);
        }
        self.import_identity(meter, index, name)
    }

    fn imported_type(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let mut imported = false;
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if !text_eq(meter, &binding.text, name)? || import.path.len() < 2 {
                continue;
            }
            let Some(segment) = import.path.last() else {
                continue;
            };
            if is_canonical_in(meter, &segment.text, NameClass::UpperCamel)? {
                imported = true;
                break;
            }
        }
        if !imported {
            return Ok(None);
        }
        map_get(
            meter,
            &self.checked.world.module(module_id(meter, index)?).types,
            name,
        )
        .map(|definition| definition.copied())
    }

    fn import_binding_class(
        &self,
        meter: &dyn Budget,
        index: usize,
        span: Span,
    ) -> Result<NameClass, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            if !import
                .bound_name()
                .is_some_and(|binding| binding.span == span)
            {
                continue;
            }
            let Some(segment) = import.path.last() else {
                break;
            };
            return if is_canonical_in(meter, &segment.text, NameClass::UpperCamel)? {
                Ok(NameClass::UpperCamel)
            } else {
                Ok(NameClass::Snake)
            };
        }
        meter.poll()?;
        Ok(NameClass::Snake)
    }

    fn import_target(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<ModuleId>, CompilerError> {
        map_get(
            meter,
            &self.checked.world.module(module_id(meter, index)?).imports,
            name,
        )
        .map(|target| target.copied())
    }

    fn parameter_identity(
        &self,
        meter: &dyn Budget,
        function: FnId,
        parameter: usize,
    ) -> Result<Option<Identity>, CompilerError> {
        meter.work(1)?;
        let info = self.checked.world.fn_info(function);
        let Some(index) = module_index(meter, self.modules.len(), info.module)? else {
            return Ok(None);
        };
        let Some(param) = info.params.get(parameter) else {
            return Ok(None);
        };
        let pat = param.pattern;
        let ast::PatKind::Path {
            segments,
            args: None,
        } = &self.modules[index].lowered.module.pat(pat).kind
        else {
            return Ok(None);
        };
        let [name] = segments.as_slice() else {
            return Ok(None);
        };
        meter.poll()?;
        Ok(Some(Identity::Binding(index, name.span)))
    }

    fn receiver_struct(
        &self,
        meter: &dyn Budget,
        index: usize,
        expr: ExprId,
    ) -> Result<Option<StructId>, CompilerError> {
        meter.lookup(4)?;
        let Some(ty) = self.checked.module_tables[index].expr_tys.get(&expr) else {
            return Ok(None);
        };
        let result = match ty {
            Ty::Struct(id, _) => Some(*id),
            Ty::Enum(id, args) if *id == self.checked.world.option => {
                args.first().and_then(|ty| match ty {
                    Ty::Struct(id, _) => Some(*id),
                    _ => None,
                })
            }
            _ => None,
        };
        meter.poll()?;
        Ok(result)
    }

    fn rename_expr_at(
        &self,
        meter: &dyn Budget,
        index: usize,
        offset: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        let mut best = None;
        for (item, expr) in self.modules[index].lowered.module.exprs.iter().enumerate() {
            meter.work(1)?;
            let span = expr.span;
            if span.start > offset || span.end < offset || span.end == span.start {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                best = Some((ExprId(item), width));
            }
        }
        meter.poll()?;
        Ok(best.map(|(id, _)| id))
    }
}

fn target_at(
    meter: &dyn Budget,
    occurrences: &[Occurrence],
    module: usize,
    offset: u32,
) -> Result<Option<Identity>, CompilerError> {
    let mut best = None;
    for occurrence in occurrences {
        meter.work(1)?;
        if occurrence.module != module
            || occurrence.span.start > offset
            || offset > occurrence.span.end
        {
            continue;
        }
        let implicit = matches!(
            occurrence.role,
            Role::ShorthandField { .. } | Role::ImplicitImport { .. }
        );
        let key = (occurrence.span.len(), implicit, !occurrence.declaration);
        if best.is_none_or(|(_, best_key)| key < best_key) {
            best = Some((occurrence.identity, key));
        }
    }
    meter.poll()?;
    Ok(best.map(|(identity, _)| identity))
}

fn type_identity(definition: TypeDef) -> Identity {
    match definition {
        TypeDef::Struct(id) => Identity::Struct(id),
        TypeDef::Enum(id) => Identity::Enum(id),
    }
}

/// Keeps the narrowest enclosing scope first and the one around it second.
fn nest<'a>(
    scopes: &mut [Option<(Span, &'a [ast::GenericParam])>; 2],
    scope: (Span, &'a [ast::GenericParam]),
) {
    match scopes[0] {
        Some((inner, _)) if inner.len() <= scope.0.len() => {
            if scopes[1].is_none_or(|(outer, _)| scope.0.len() < outer.len()) {
                scopes[1] = Some(scope);
            }
        }
        _ => {
            scopes[1] = scopes[0];
            scopes[0] = Some(scope);
        }
    }
}

fn terminal_name_span(expr: &ast::Expr) -> Option<Span> {
    match &expr.kind {
        ast::ExprKind::Name(_) => Some(expr.span),
        ast::ExprKind::Field { name, .. } | ast::ExprKind::MethodCall { name, .. } => {
            Some(name.span)
        }
        _ => None,
    }
}

fn enum_qualifier_span(module: &ast::Module, expr: &ast::Expr) -> Option<Span> {
    let base = match &expr.kind {
        ast::ExprKind::Field { base, .. } | ast::ExprKind::MethodCall { base, .. } => *base,
        _ => return None,
    };
    terminal_name_span(module.expr(base))
}

fn enum_qualifier_is_bare(module: &ast::Module, expr: &ast::Expr) -> bool {
    let base = match &expr.kind {
        ast::ExprKind::Field { base, .. } | ast::ExprKind::MethodCall { base, .. } => *base,
        _ => return false,
    };
    matches!(module.expr(base).kind, ast::ExprKind::Name(_))
}

fn push(
    meter: &dyn Budget,
    out: &mut Occurrences,
    identity: Identity,
    module: usize,
    span: Span,
    role: Role,
    declaration: bool,
) -> Result<(), CompilerError> {
    push_node(
        meter,
        &mut out.values,
        &mut out.capacity,
        Occurrence {
            identity,
            module,
            span,
            role,
            declaration,
        },
    )
}

fn module_id(meter: &dyn Budget, index: usize) -> Result<ModuleId, CompilerError> {
    let index = index
        .checked_add(crate::check::world::STD_MODULES)
        .ok_or_else(|| meter.overflow_error())?;
    Ok(ModuleId(
        u32::try_from(index).map_err(|_| meter.overflow_error())?,
    ))
}

#[derive(Default)]
struct ErrorCounts {
    values: HashMap<&'static str, usize>,
    capacity: u64,
}

fn error_counts(
    meter: &dyn Budget,
    checked: &crate::check::Checked,
) -> Result<ErrorCounts, CompilerError> {
    let mut counts = ErrorCounts::default();
    for tables in &checked.module_tables {
        meter.work(1)?;
        for diagnostic in &tables.diagnostics {
            meter.work(1)?;
            if diagnostic.severity != Severity::Error {
                continue;
            }
            let key_bytes = u64_len(meter, diagnostic.code.len())?;
            meter.lookup(key_bytes)?;
            if !counts.values.contains_key(diagnostic.code) {
                let required = next_len(meter, counts.values.len())?;
                admit_collection_growth(meter, counts.capacity, required)?;
                meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                reserve_map(meter, &mut counts.values, &mut counts.capacity, required)?;
                meter.nodes(1)?;
                meter.work(1)?;
                counts.values.insert(diagnostic.code, 0);
            }
            meter.lookup(key_bytes)?;
            let count = counts
                .values
                .get_mut(diagnostic.code)
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            *count = count.checked_add(1).ok_or_else(|| meter.overflow_error())?;
        }
    }
    meter.poll()?;
    Ok(counts)
}

fn virtual_project_entry(
    meter: &dyn Budget,
    modules: &[project::ModuleData],
    inputs: &[Option<(String, String, String)>],
) -> Result<Option<usize>, CompilerError> {
    let mut candidates = Vec::new();
    let mut capacity = 0;
    let selected = (|| -> Result<Option<usize>, CompilerError> {
        let mut key_bytes = 0u64;
        for (index, module) in modules.iter().enumerate() {
            meter.work(1)?;
            if module.is_standard() {
                continue;
            }
            key_bytes = key_bytes
                .checked_add(u64_len(
                    meter,
                    inputs[index]
                        .as_ref()
                        .map_or(module.path.as_str(), |(_, path, _)| path)
                        .len(),
                )?)
                .ok_or_else(|| meter.overflow_error())?;
            push_slot(meter, &mut candidates, &mut capacity, index)?;
        }
        meter.sort(u64_len(meter, candidates.len())?, key_bytes)?;
        candidates.sort_by(|left, right| {
            let left = Path::new(
                inputs[*left]
                    .as_ref()
                    .map_or(modules[*left].path.as_str(), |(_, path, _)| path),
            );
            let right = Path::new(
                inputs[*right]
                    .as_ref()
                    .map_or(modules[*right].path.as_str(), |(_, path, _)| path),
            );
            project_dir_rank(left)
                .cmp(&project_dir_rank(right))
                .then_with(|| left.cmp(right))
        });
        for index in &candidates {
            meter.work(1)?;
            if text_eq(
                meter,
                inputs[*index]
                    .as_ref()
                    .map_or(modules[*index].name.as_str(), |(name, _, _)| name),
                "main",
            )? {
                return Ok(Some(*index));
            }
        }
        meter.poll()?;
        Ok(candidates.first().copied())
    })();
    finish_owned(meter, candidates, selected, |meter, candidates| {
        charge_collection_retirement_walk(meter, capacity, candidates.len())
    })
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

fn same_semantics(
    meter: &dyn Budget,
    before: &crate::check::Checked,
    after: &crate::check::Checked,
) -> Result<bool, CompilerError> {
    let errored = has_errors(meter, before)?;
    if !same_scalar(meter, before.entry, after.entry)?
        || !same_scalar(meter, before.main_fn(), after.main_fn())?
        || !same_scalar(meter, before.module_tables.len(), after.module_tables.len())?
        || !same_ty_slice(meter, &before.const_tys, &after.const_tys)?
        || !same_scalar(meter, before.world.structs.len(), after.world.structs.len())?
        || !same_scalar(meter, before.world.enums.len(), after.world.enums.len())?
        || !same_scalar(meter, before.world.fns.len(), after.world.fns.len())?
        || !same_scalar(meter, before.world.consts.len(), after.world.consts.len())?
        || !same_scalar(meter, before.world.tests.len(), after.world.tests.len())?
    {
        return Ok(false);
    }
    if !errored
        && (!same_effect_summaries(meter, &before.effects.fns, &after.effects.fns)?
            || !same_effect_summaries(meter, &before.effects.tests, &after.effects.tests)?)
    {
        return Ok(false);
    }
    for (before, after) in before.module_tables.iter().zip(&after.module_tables) {
        meter.work(1)?;
        if !same_map(
            meter,
            4,
            &before.name_res,
            &after.name_res,
            |meter, before, after| same_scalar(meter, before, after),
        )? || !same_calls(meter, &before.call_res, &after.call_res)?
            || !same_map(
                meter,
                4,
                &before.marked_names,
                &after.marked_names,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.call_type_args,
                &after.call_type_args,
                |meter, before, after| same_ty_slice(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.dictionaries,
                &after.dictionaries,
                |meter, before, after| same_iter(meter, before.iter(), after.iter()),
            )?
            || !same_map(
                meter,
                4,
                &before.field_res,
                &after.field_res,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_patterns(meter, &before.pat_res, &after.pat_res)?
            || !same_map(
                meter,
                4,
                &before.index_kind,
                &after.index_kind,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.iter_slots,
                &after.iter_slots,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.opt_flatten,
                &after.opt_flatten,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_set(meter, 4, &before.float_exprs, &after.float_exprs)?
            || !same_set(meter, 4, &before.hole_owed, &after.hole_owed)?
            || !same_map(meter, 4, &before.linear_exprs, &after.linear_exprs, same_ty)?
            || !same_map(meter, 4, &before.linear_pats, &after.linear_pats, same_ty)?
            || !same_map(
                meter,
                4,
                &before.fn_flows,
                &after.fn_flows,
                |meter, before, after| {
                    meter.work(before.work() as u64)?;
                    Ok(before == after)
                },
            )?
            || !same_map(meter, 4, &before.expr_tys, &after.expr_tys, same_ty)?
            || !same_map(meter, 4, &before.pat_tys, &after.pat_tys, same_ty)?
            || !same_bodies(meter, &before.bodies, &after.bodies, errored)?
            || !same_closures(meter, &before.closures, &after.closures)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.structs.iter().zip(&after.world.structs) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.generics, after.generics)?
            || !same_trait_bounds(meter, &before.bounds, &after.bounds)?
            || !same_fields(meter, &before.fields, &after.fields)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
            || !same_scalar(meter, before.is_opaque, after.is_opaque)?
            || !same_scalar(meter, before.is_resource, after.is_resource)?
            || !same_scalar(meter, before.close, after.close)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.enums.iter().zip(&after.world.enums) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.generics, after.generics)?
            || !same_trait_bounds(meter, &before.bounds, &after.bounds)?
            || !same_variants(meter, &before.variants, &after.variants)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
            || !same_scalar(meter, before.is_opaque, after.is_opaque)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.fns.iter().zip(&after.world.fns) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.site, after.site)?
            || !same_scalar(meter, before.generics, after.generics)?
            || !same_trait_bounds(meter, &before.bounds, &after.bounds)?
            || !same_params(meter, &before.params, &after.params)?
            || !same_ty(meter, &before.ret, &after.ret)?
            || !same_effect_set(meter, &before.declared_effects, &after.declared_effects)?
            || !same_iter(
                meter,
                before.effect_params.iter(),
                after.effect_params.iter(),
            )?
            || !same_scalar(meter, before.body, after.body)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.tests.iter().zip(&after.world.tests) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.body, after.body)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.consts.iter().zip(&after.world.consts) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_optional_ty(meter, before.annotation.as_ref(), after.annotation.as_ref())?
            || !same_scalar(meter, before.value, after.value)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
        {
            return Ok(false);
        }
    }
    meter.poll()?;
    Ok(true)
}

fn has_errors(meter: &dyn Budget, checked: &crate::check::Checked) -> Result<bool, CompilerError> {
    for tables in &checked.module_tables {
        meter.work(1)?;
        for diagnostic in &tables.diagnostics {
            meter.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(true);
            }
        }
    }
    meter.poll()?;
    Ok(false)
}

fn same_bodies(
    meter: &dyn Budget,
    before: &HashMap<ExprId, crate::check::BodyInfo>,
    after: &HashMap<ExprId, crate::check::BodyInfo>,
    errored: bool,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        let same_slots = if errored {
            if !same_scalar(meter, before.slots <= after.slots, true)?
                || before.slot_tys.len() > after.slot_tys.len()
            {
                false
            } else {
                same_ty_slice(
                    meter,
                    &before.slot_tys,
                    &after.slot_tys[..before.slot_tys.len()],
                )?
            }
        } else {
            same_scalar(meter, before.slots, after.slots)?
                && same_ty_slice(meter, &before.slot_tys, &after.slot_tys)?
        };
        Ok(same_slots && same_set(meter, 4, &before.cells, &after.cells)?)
    })
}

fn same_closures(
    meter: &dyn Budget,
    before: &HashMap<ExprId, crate::check::ClosureInfo>,
    after: &HashMap<ExprId, crate::check::ClosureInfo>,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        Ok(same_scalar(meter, before.escaping, after.escaping)?
            && same_iter(meter, before.captures.iter(), after.captures.iter())?
            && same_set(meter, 4, &before.capture_cells, &after.capture_cells)?)
    })
}

fn same_calls(
    meter: &dyn Budget,
    before: &HashMap<ExprId, crate::check::CallRes>,
    after: &HashMap<ExprId, crate::check::CallRes>,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        Ok(same_scalar(meter, before.target, after.target)?
            && same_iter(meter, before.args.iter(), after.args.iter())?
            && same_iter(
                meter,
                before.inout_sources.iter(),
                after.inout_sources.iter(),
            )?)
    })
}

fn same_patterns(
    meter: &dyn Budget,
    before: &HashMap<PatId, PatRes>,
    after: &HashMap<PatId, PatRes>,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        meter.work(1)?;
        match (before, after) {
            (PatRes::Binding(before), PatRes::Binding(after)) => same_scalar(meter, before, after),
            (
                PatRes::Variant {
                    enm: before_enum,
                    variant: before_variant,
                    fields: before_fields,
                },
                PatRes::Variant {
                    enm: after_enum,
                    variant: after_variant,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(meter, before_enum, after_enum)?
                && same_scalar(meter, before_variant, after_variant)?
                && same_iter(meter, before_fields.iter(), after_fields.iter())?),
            (
                PatRes::Struct {
                    id: before_id,
                    fields: before_fields,
                },
                PatRes::Struct {
                    id: after_id,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(meter, before_id, after_id)?
                && same_iter(meter, before_fields.iter(), after_fields.iter())?),
            _ => Ok(false),
        }
    })
}

fn same_fields(
    meter: &dyn Budget,
    before: &[(String, Ty)],
    after: &[(String, Ty)],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for ((_, before), (_, after)) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_ty(meter, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_variants(
    meter: &dyn Budget,
    before: &[(String, Vec<Ty>)],
    after: &[(String, Vec<Ty>)],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for ((_, before), (_, after)) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_ty_slice(meter, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_params(
    meter: &dyn Budget,
    before: &[crate::check::world::ParamSig],
    after: &[crate::check::world::ParamSig],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_scalar(meter, before.inout, after.inout)?
            || !same_scalar(meter, before.read, after.read)?
            || !same_ty(meter, &before.ty, &after.ty)?
            || !same_scalar(meter, before.default, after.default)?
            || !same_scalar(meter, before.nonescaping, after.nonescaping)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_trait_bounds(
    meter: &dyn Budget,
    before: &[crate::check::traits::TraitSet],
    after: &[crate::check::traits::TraitSet],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_iter(meter, before.iter(), after.iter())? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_effect_summaries(
    meter: &dyn Budget,
    before: &[crate::check::effect_check::FnEffects],
    after: &[crate::check::effect_check::FnEffects],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_effect_set(meter, &before.ground, &after.ground)?
            || !same_iter(meter, before.origins.iter(), after.origins.iter())?
            || !same_iter(meter, before.params.iter(), after.params.iter())?
            || !same_iter(
                meter,
                before.cleanup_params.iter(),
                after.cleanup_params.iter(),
            )?
            || !same_iter(meter, before.facets.iter(), after.facets.iter())?
            || !same_scalar(meter, before.unknown, after.unknown)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_effect_set(
    meter: &dyn Budget,
    before: &crate::check::effects::EffectSet,
    after: &crate::check::effects::EffectSet,
) -> Result<bool, CompilerError> {
    same_iter(meter, before.iter(), after.iter())
}

fn same_optional_ty(
    meter: &dyn Budget,
    before: Option<&Ty>,
    after: Option<&Ty>,
) -> Result<bool, CompilerError> {
    meter.work(1)?;
    match (before, after) {
        (Some(before), Some(after)) => same_ty(meter, before, after),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn same_ty_slice(meter: &dyn Budget, before: &[Ty], after: &[Ty]) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_ty(meter, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_ty(meter: &dyn Budget, before: &Ty, after: &Ty) -> Result<bool, CompilerError> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push_slot(meter, &mut pending, &mut capacity, (before, after))?;
    let compared = (|| -> Result<bool, CompilerError> {
        while !pending.is_empty() {
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            let (before, after) = pending
                .pop()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            meter.work(1)?;
            match (before, after) {
                (Ty::Fixed(before), Ty::Fixed(after)) if before == after => {}
                (Ty::Raw(before), Ty::Raw(after)) if before == after => {}
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Bytes, Ty::Bytes)
                | (Ty::Never, Ty::Never)
                | (Ty::Error, Ty::Error) => {}
                (Ty::Param(before), Ty::Param(after)) | (Ty::Var(before), Ty::Var(after)) => {
                    if !same_scalar(meter, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Tuple(before), Ty::Tuple(after)) => {
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Struct(before_id, before), Ty::Struct(after_id, after)) => {
                    if !same_scalar(meter, before_id, after_id)? {
                        return Ok(false);
                    }
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Enum(before_id, before), Ty::Enum(after_id, after)) => {
                    if !same_scalar(meter, before_id, after_id)? {
                        return Ok(false);
                    }
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Fn(before, before_ret, before_row), Ty::Fn(after, after_ret, after_row)) => {
                    meter.work(before_row.work() as u64)?;
                    if before_row != after_row {
                        return Ok(false);
                    }
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before_ret.as_ref(), after_ret.as_ref()),
                    )?;
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::List(before), Ty::List(after))
                | (Ty::Set(before), Ty::Set(after))
                | (Ty::Deque(before), Ty::Deque(after))
                | (Ty::Heap(before), Ty::Heap(after))
                | (Ty::Task(before), Ty::Task(after))
                | (Ty::Chan(before), Ty::Chan(after)) => {
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before.as_ref(), after.as_ref()),
                    )?;
                }
                (Ty::Map(before_key, before_value), Ty::Map(after_key, after_value)) => {
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before_value.as_ref(), after_value.as_ref()),
                    )?;
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before_key.as_ref(), after_key.as_ref()),
                    )?;
                }
                _ => return Ok(false),
            }
        }
        meter.poll()?;
        Ok(true)
    })();
    finish_owned(meter, pending, compared, |meter, pending| {
        charge_collection_retirement_walk(meter, capacity, pending.len())
    })
}

fn schedule_ty_pairs<'a>(
    meter: &dyn Budget,
    pending: &mut Vec<(&'a Ty, &'a Ty)>,
    capacity: &mut u64,
    before: &'a [Ty],
    after: &'a [Ty],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after).rev() {
        push_slot(meter, pending, capacity, (before, after))?;
    }
    Ok(true)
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

fn same_map<K: Eq + Hash + SemanticKey, V>(
    meter: &dyn Budget,
    key_bytes: u64,
    before: &HashMap<K, V>,
    after: &HashMap<K, V>,
    mut same_value: impl FnMut(&dyn Budget, &V, &V) -> Result<bool, CompilerError>,
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for entry in before {
        push_slot(meter, &mut ordered, &mut capacity, entry)?;
    }
    meter.sort(
        u64_len(meter, ordered.len())?,
        u64_len(meter, ordered.len())?
            .checked_mul(key_bytes)
            .ok_or_else(|| meter.overflow_error())?,
    )?;
    ordered.sort_by_key(|(key, _)| key.semantic_key());
    charge_collection_retirement_walk(meter, capacity, ordered.len())?;
    for (key, before) in ordered {
        meter.work(1)?;
        meter.lookup(key_bytes)?;
        let Some(after) = after.get(key) else {
            return Ok(false);
        };
        if !same_value(meter, before, after)? {
            return Ok(false);
        }
    }
    meter.poll()?;
    Ok(true)
}

fn same_set<T: Eq + Hash + SemanticKey>(
    meter: &dyn Budget,
    key_bytes: u64,
    before: &HashSet<T>,
    after: &HashSet<T>,
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for value in before {
        push_slot(meter, &mut ordered, &mut capacity, value)?;
    }
    meter.sort(
        u64_len(meter, ordered.len())?,
        u64_len(meter, ordered.len())?
            .checked_mul(key_bytes)
            .ok_or_else(|| meter.overflow_error())?,
    )?;
    ordered.sort_by_key(|value| value.semantic_key());
    charge_collection_retirement_walk(meter, capacity, ordered.len())?;
    for value in ordered {
        meter.work(1)?;
        meter.lookup(key_bytes)?;
        if !after.contains(value) {
            return Ok(false);
        }
    }
    meter.poll()?;
    Ok(true)
}

fn same_iter<T: PartialEq>(
    meter: &dyn Budget,
    mut before: impl Iterator<Item = T>,
    mut after: impl Iterator<Item = T>,
) -> Result<bool, CompilerError> {
    loop {
        meter.work(1)?;
        match (before.next(), after.next()) {
            (Some(before), Some(after)) if before == after => {}
            (None, None) => return Ok(true),
            _ => return Ok(false),
        }
    }
}

fn same_scalar<T: PartialEq>(
    meter: &dyn Budget,
    before: T,
    after: T,
) -> Result<bool, CompilerError> {
    meter.work(1)?;
    Ok(before == after)
}

fn apply_edits(
    meter: &dyn Budget,
    source: &str,
    edits: &[TextEdit],
) -> Result<Option<String>, CompilerError> {
    let mut output = String::new();
    let mut capacity = 0;
    let mut copied = 0usize;
    for edit in edits {
        meter.work(1)?;
        let start = edit.span.start as usize;
        let end = edit.span.end as usize;
        if start < copied
            || end > source.len()
            || start > end
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
        {
            retire_owned_text(meter, output)?;
            return Ok(None);
        }
        append_owned_text(meter, &mut output, &mut capacity, &source[copied..start])?;
        append_owned_text(meter, &mut output, &mut capacity, &edit.replacement)?;
        copied = end;
    }
    append_owned_text(meter, &mut output, &mut capacity, &source[copied..])?;
    meter.poll()?;
    Ok(Some(output))
}

fn effect_lookup(
    meter: &dyn Budget,
    effects: &crate::check::effects::Effects,
    owner: Option<ModuleId>,
    path: &str,
) -> Result<Option<EffectId>, CompilerError> {
    for id in effects.all() {
        meter.work(1)?;
        if effects.owner(id) == owner && text_eq(meter, effects.path(id), path)? {
            return Ok(Some(id));
        }
    }
    meter.poll()?;
    Ok(None)
}

fn resolve_effect(
    meter: &dyn Budget,
    world: &crate::check::world::World,
    module: ModuleId,
    segments: &[ast::Name],
    path: &str,
) -> Result<Option<EffectId>, CompilerError> {
    if let Some(local) = effect_lookup(meter, &world.effects, Some(module), path)? {
        return Ok(Some(local));
    }
    if let Some((binding, rest)) = segments.split_first()
        && !rest.is_empty()
        && let Some(target) = map_get(meter, &world.module(module).imports, &binding.text)?
    {
        let mut relative = String::new();
        let mut capacity = 0;
        let resolved = (|| {
            for segment in rest {
                meter.work(1)?;
                if !relative.is_empty() {
                    append_owned_text(meter, &mut relative, &mut capacity, ".")?;
                }
                append_owned_text(meter, &mut relative, &mut capacity, &segment.text)?;
            }
            if target.0 < crate::check::world::STD_MODULES as u32 {
                let standard = format_owned_text(
                    meter,
                    format_args!("{}.{}", world.module(*target).name, relative),
                )?;
                let found = effect_lookup(meter, &world.effects, None, &standard);
                finish_owned(meter, standard, found, |meter, standard| {
                    retire_text(meter, standard)
                })
            } else {
                effect_lookup(meter, &world.effects, Some(*target), &relative)
            }
        })();
        let resolved = finish_owned(meter, relative, resolved, |meter, relative| {
            retire_text(meter, relative)
        })?;
        if let Some(effect) = resolved {
            return Ok(Some(effect));
        }
    }
    effect_lookup(meter, &world.effects, None, path)
}

fn map_get<'a, V>(
    meter: &dyn Budget,
    values: &'a HashMap<String, V>,
    key: &str,
) -> Result<Option<&'a V>, CompilerError> {
    meter.lookup(u64_len(meter, key.len())?)?;
    let value = values.get(key);
    meter.poll()?;
    Ok(value)
}

/// A bare import binds its last segment, so renaming the module or type the
/// segment names renames the binding and every use of it too.
fn follow_implicit_imports(
    meter: &dyn Budget,
    occurrences: &[Occurrence],
    changes: &mut HashMap<Identity, String>,
    capacity: &mut u64,
) -> Result<(), CompilerError> {
    for binding in occurrences {
        meter.work(1)?;
        if !matches!(binding.role, Role::ImplicitImport { .. }) {
            continue;
        }
        meter.lookup(IDENTITY_KEY_BYTES)?;
        if changes.contains_key(&binding.identity) {
            continue;
        }
        for path in occurrences {
            meter.work(1)?;
            if path.role != Role::Token
                || path.module != binding.module
                || path.span != binding.span
            {
                continue;
            }
            meter.lookup(IDENTITY_KEY_BYTES)?;
            if let Some(name) = changes.get(&path.identity) {
                let name = copy_owned_text(meter, name)?;
                insert_change(meter, changes, capacity, binding.identity, name)?;
                break;
            }
        }
    }
    meter.poll()
}

/// The edit for an import's binding, when it is not the plain replacement:
/// a bare import gains `as` only when its binding and path part ways, and an
/// alias renamed to the segment it repeats is removed.
fn import_replacement(
    meter: &dyn Budget,
    bucket: &[&Occurrence],
    all: &[Occurrence],
    changes: &HashMap<Identity, String>,
    span: Span,
) -> Result<Option<(Span, String)>, CompilerError> {
    for occurrence in bucket {
        meter.work(1)?;
        match &occurrence.role {
            Role::ImplicitImport { segment } => {
                let mut path = segment.as_str();
                for other in bucket {
                    meter.work(1)?;
                    if other.role == Role::Token {
                        meter.lookup(IDENTITY_KEY_BYTES)?;
                        if let Some(name) = changes.get(&other.identity) {
                            path = name;
                        }
                    }
                }
                meter.lookup(IDENTITY_KEY_BYTES)?;
                let bound = changes
                    .get(&occurrence.identity)
                    .map_or(segment.as_str(), String::as_str);
                let replacement = if text_eq(meter, path, bound)? {
                    copy_owned_text(meter, path)?
                } else {
                    format_owned_text(meter, format_args!("{path} as {bound}"))?
                };
                return Ok(Some((span, replacement)));
            }
            Role::Alias { segment, path } => {
                meter.lookup(IDENTITY_KEY_BYTES)?;
                let Some(bound) = changes.get(&occurrence.identity) else {
                    return Ok(None);
                };
                if !text_eq(meter, bound, segment)? {
                    return Ok(None);
                }
                for other in all {
                    meter.work(1)?;
                    if other.module == occurrence.module
                        && other.span == Span::new(path.0, path.1)
                        && other.role == Role::Token
                    {
                        meter.lookup(IDENTITY_KEY_BYTES)?;
                        if changes.contains_key(&other.identity) {
                            return Ok(None);
                        }
                    }
                }
                let removed = copy_owned_text(meter, "")?;
                return Ok(Some((Span::new(path.1, span.end), removed)));
            }
            _ => {}
        }
    }
    meter.poll()?;
    Ok(None)
}

fn insert_change(
    meter: &dyn Budget,
    values: &mut HashMap<Identity, String>,
    capacity: &mut u64,
    key: Identity,
    value: String,
) -> Result<(), CompilerError> {
    meter.lookup(IDENTITY_KEY_BYTES)?;
    if values.contains_key(&key) {
        return retire_owned_text(meter, value);
    }
    let required = next_len(meter, values.len())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_map(meter, values, capacity, required)?;
    meter.nodes(1)?;
    meter.work(1)?;
    match values.entry(key) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(value);
        }
        std::collections::hash_map::Entry::Occupied(_) => {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
    }
    meter.poll()
}

fn ensure_bucket<K: Copy + Eq + Hash, V>(
    meter: &dyn Budget,
    values: &mut HashMap<K, Bucket<V>>,
    capacity: &mut u64,
    key: K,
    key_bytes: u64,
) -> Result<(), CompilerError> {
    meter.lookup(key_bytes)?;
    if values.contains_key(&key) {
        return Ok(());
    }
    let required = next_len(meter, values.len())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_map(meter, values, capacity, required)?;
    meter.nodes(1)?;
    meter.work(1)?;
    match values.entry(key) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(Bucket::default());
        }
        std::collections::hash_map::Entry::Occupied(_) => {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
    }
    meter.poll()
}

fn insert_replacement(
    meter: &dyn Budget,
    values: &mut HashSet<String>,
    capacity: &mut u64,
    value: String,
) -> Result<(), CompilerError> {
    meter.lookup(u64_len(meter, value.len())?)?;
    if values.contains(&value) {
        return retire_owned_text(meter, value);
    }
    let required = next_len(meter, values.len())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_set(meter, values, capacity, required)?;
    meter.nodes(1)?;
    meter.work(1)?;
    if !values.insert(value) {
        return Err(meter.stop_error(CompilerError::Invalidated));
    }
    meter.poll()
}

fn take_replacement(
    meter: &dyn Budget,
    values: HashSet<String>,
    capacity: u64,
) -> Result<String, RenameError> {
    if values.len() != 1 {
        let result = Err(failure(
            meter,
            "overlapping-renames",
            "two semantic renames require different text at the same token",
        ));
        return finish_owned(meter, values, result, |meter, values| {
            retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
                retire_text(meter, value)
            })
        });
    }
    retire_collection(meter, values.iter(), capacity != 0, |_, _| Ok(()))?;
    values
        .into_iter()
        .next()
        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated).into())
}

fn push_slot<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    let required = next_len(meter, values.len())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    meter.work(1)?;
    reserve_vec(meter, values, capacity, required)?;
    values.push(value);
    meter.poll()
}

fn push_node<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    meter.nodes(1)?;
    push_slot(meter, values, capacity, value)
}

fn charge_collection_retirement_walk(
    meter: &dyn Budget,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    retire_collection(meter, 0..length, capacity != 0, |_, _| Ok(()))
}

#[cfg(test)]
fn charge_bucket_map_retirement_walk<K, V>(
    meter: &dyn Budget,
    values: &HashMap<K, Bucket<V>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, values.values(), capacity != 0, |meter, bucket| {
        charge_collection_retirement_walk(meter, bucket.capacity, bucket.values.len())
    })
}

fn retire_role(meter: &dyn Budget, role: &Role) -> Result<(), CompilerError> {
    match role {
        Role::Token => Ok(()),
        Role::ShorthandExplicit { field } => retire_text(meter, field),
        Role::ShorthandField { explicit } => retire_text(meter, explicit),
        Role::ImplicitImport { segment } | Role::Alias { segment, .. } => {
            retire_text(meter, segment)
        }
    }
}

fn retire_occurrences(meter: &dyn Budget, occurrences: &Occurrences) -> Result<(), CompilerError> {
    retire_collection(
        meter,
        occurrences.values.iter(),
        occurrences.capacity != 0,
        |meter, occurrence| retire_role(meter, &occurrence.role),
    )
}

fn retire_change_map(
    meter: &dyn Budget,
    changes: &HashMap<Identity, String>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, changes.values(), capacity != 0, |meter, name| {
        retire_text(meter, name)
    })
}

fn retire_edit_bucket_map(
    meter: &dyn Budget,
    by_module: &HashMap<usize, Bucket<TextEdit>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, by_module.values(), capacity != 0, |meter, bucket| {
        retire_collection(
            meter,
            bucket.values.iter(),
            bucket.capacity != 0,
            |meter, edit| retire_text(meter, &edit.replacement),
        )
    })
}

fn retire_file_renames(
    meter: &dyn Budget,
    renames: &[FileRename],
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, renames.iter(), capacity != 0, |meter, rename| {
        retire_text(meter, &rename.old_file)?;
        retire_text(meter, &rename.new_file)
    })
}

pub(super) fn retire_workspace_change(
    meter: &dyn Budget,
    change: &WorkspaceChange,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_collection(
        meter,
        change.edits.iter(),
        !change.edits.is_empty(),
        |meter, file| {
            retire_text(meter, &file.file)?;
            retire_collection(
                meter,
                file.edits.iter(),
                !file.edits.is_empty(),
                |meter, edit| retire_text(meter, &edit.replacement),
            )
        },
    )?;
    retire_collection(
        meter,
        change.renames.iter(),
        !change.renames.is_empty(),
        |meter, rename| {
            retire_text(meter, &rename.old_file)?;
            retire_text(meter, &rename.new_file)
        },
    )
}

fn module_index(
    meter: &dyn Budget,
    modules: usize,
    id: ModuleId,
) -> Result<Option<usize>, CompilerError> {
    meter.work(1)?;
    let index = id.0 as usize;
    Ok(index
        .checked_sub(crate::check::world::STD_MODULES)
        .filter(|index| *index < modules))
}

fn occurrence_key_bytes(meter: &dyn Budget, occurrence: &Occurrence) -> Result<u64, CompilerError> {
    let role = match &occurrence.role {
        Role::Token => 1,
        Role::ShorthandExplicit { field } => u64_len(meter, field.len())?
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?,
        Role::ShorthandField { explicit } => u64_len(meter, explicit.len())?
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?,
        Role::ImplicitImport { segment } => u64_len(meter, segment.len())?
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?,
        Role::Alias { segment, .. } => u64_len(meter, segment.len())?
            .checked_add(9)
            .ok_or_else(|| meter.overflow_error())?,
    };
    IDENTITY_KEY_BYTES
        .checked_add(MODULE_KEY_BYTES)
        .and_then(|value| value.checked_add(SPAN_KEY_BYTES))
        .and_then(|value| value.checked_add(role))
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| meter.overflow_error())
}

fn occurrence_cmp(left: &Occurrence, right: &Occurrence) -> Ordering {
    identity_key(left.identity)
        .cmp(&identity_key(right.identity))
        .then_with(|| left.module.cmp(&right.module))
        .then_with(|| left.span.start.cmp(&right.span.start))
        .then_with(|| left.span.end.cmp(&right.span.end))
        .then_with(|| left.role.cmp(&right.role))
        .then_with(|| left.declaration.cmp(&right.declaration))
}

fn identity_key(identity: Identity) -> (u8, u64, u32, u32) {
    match identity {
        Identity::Module(index) => (0, index as u64, 0, 0),
        Identity::ImportBinding(index, span) => (1, index as u64, span.start, span.end),
        Identity::Function(id) => (2, u64::from(id.0), 0, 0),
        Identity::Constant(id) => (3, u64::from(id.0), 0, 0),
        Identity::Struct(id) => (4, u64::from(id.0), 0, 0),
        Identity::Enum(id) => (5, u64::from(id.0), 0, 0),
        Identity::Variant(id, variant) => (6, u64::from(id.0), variant, 0),
        Identity::Field(id, field) => (7, u64::from(id.0), field, 0),
        Identity::VariantField(id, variant, field) => (13, u64::from(id.0), variant, field),
        Identity::Generic(index, span) => (8, index as u64, span.start, span.end),
        Identity::Binding(index, span) => (9, index as u64, span.start, span.end),
        Identity::Effect(id) => (10, u64::from(id.0), 0, 0),
        Identity::Interface(index, span) => (11, index as u64, span.start, span.end),
        Identity::Requirement(interface, requirement) => {
            (12, u64::from(interface.0), requirement, 0)
        }
    }
}

fn same_path(request: &CompilerRequest, left: &str, right: &str) -> Result<bool, CompilerError> {
    project::same_file_with_request(request, left, right)
}

fn failure(meter: &dyn Budget, code: &'static str, message: &str) -> RenameError {
    match admit_aggregate_owner(meter).and_then(|()| copy_owned_text(meter, message)) {
        Ok(message) => RenameError::Rejected(RenameFailure { code, message }),
        Err(error) => RenameError::Compiler(error),
    }
}

fn failure_owned(meter: &dyn Budget, code: &'static str, message: String) -> RenameError {
    match admit_aggregate_owner(meter) {
        Ok(()) => RenameError::Rejected(RenameFailure { code, message }),
        Err(error) => RenameError::Compiler(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::api::RetireWithRequest;
    use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

    fn virtual_session() -> Session {
        let modules = vec![
            project::analyze_source("a", "a.wzi", "fn a() {}\n".into()).unwrap(),
            project::analyze_source("b", "b.wzi", "fn b() {}\n".into()).unwrap(),
            project::analyze_source("c", "c.wzi", "fn c() {}\n".into()).unwrap(),
        ];
        Session::from_modules(modules, 0).unwrap()
    }

    fn complete_virtual_session() -> Session {
        let mut session = virtual_session();
        session.complete_project = true;
        session
    }

    fn exact_limits(
        usage: crate::compiler_control::CompilerUsage,
    ) -> crate::compiler_control::CompilerLimits {
        crate::compiler_control::CompilerLimits {
            source_bytes: usage.operation_source_bytes,
            operation_source_bytes: usage.operation_source_bytes,
            modules: usage.modules,
            import_edges: usage.import_edges,
            program_targets: usage.program_targets,
            work: usage.work,
            storage: usage.storage,
            diagnostics: usage.diagnostics,
            answer_bytes: usage.answer_bytes,
        }
    }

    #[test]
    fn api_rename_rejection_has_exact_construction_and_retirement_boundaries() {
        let session = complete_virtual_session();
        let reject = |request: &CompilerRequest| {
            session
                .rename_with_request(request, "a.wzi", 3, "fn")
                .expect_err("a keyword is not a valid replacement name")
        };
        let rejected = |error| match error {
            RenameError::Rejected(failure) => failure,
            RenameError::Compiler(error) => panic!("unexpected compiler refusal: {error}"),
        };

        let measured = CompilerRequest::new(CompilerProfile::default());
        let failure = rejected(reject(&measured));
        assert_eq!(failure.code, "invalid-rename");
        let construction = measured.usage();
        failure.retire_with_request(&measured).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + 2);
        assert_eq!(complete.storage, construction.storage);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_limits(complete).validate().unwrap());
        let failure = rejected(reject(&exact));
        assert_eq!(exact.usage(), construction);
        failure.retire_with_request(&exact).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            exact_limits(CompilerUsage {
                work: complete.work - 1,
                ..complete
            })
            .validate()
            .unwrap(),
        );
        let failure = rejected(reject(&one_under));
        assert_eq!(one_under.usage(), construction);
        let error = failure.retire_with_request(&one_under).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let no_owner_storage = CompilerRequest::new(
            exact_limits(CompilerUsage {
                storage: construction.storage - 1,
                ..complete
            })
            .validate()
            .unwrap(),
        );
        let RenameError::Compiler(error) = reject(&no_owner_storage) else {
            panic!("rename rejection was published without its complete ownership budget")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(no_owner_storage.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let failure = rejected(reject(&cancelled));
        let before = cancelled.usage();
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            failure.retire_with_request(&cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    fn cancel_second_virtual_analysis(
        request: &CompilerRequest,
        session: &Session,
        calls: &std::cell::Cell<usize>,
        second_entry_work: &std::cell::Cell<u64>,
    ) -> Result<Vec<project::ModuleData>, RenameError> {
        let db = crate::RootDatabase::default();
        session.collect_virtual_modules(
            request,
            &HashMap::new(),
            &[],
            &HashMap::new(),
            |module, name, path, source| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    second_entry_work.set(request.usage().work);
                    assert!(request.cancel_handle().cancel());
                    return Err(request.poll().unwrap_err());
                }
                project::reanalyze_source(request, &db, &session.role, module, name, path, source)
            },
        )
    }

    fn construct_and_discard_nested_rename_owners(
        request: &CompilerRequest,
    ) -> Result<(), CompilerError> {
        let mut by_module = HashMap::new();
        let mut by_module_capacity = 0;
        ensure_bucket(
            request.control(),
            &mut by_module,
            &mut by_module_capacity,
            0,
            MODULE_KEY_BYTES,
        )?;
        let replacement = copy_owned_text(request.control(), "replacement")?;
        let edit = TextEdit {
            span: Span::new(0, 1),
            replacement,
        };
        let bucket = by_module
            .get_mut(&0)
            .ok_or_else(|| request.control().stop_error(CompilerError::Invalidated))?;
        push_node(
            request.control(),
            &mut bucket.values,
            &mut bucket.capacity,
            edit,
        )?;
        finish_owned(
            request.control(),
            by_module,
            Ok::<(), CompilerError>(()),
            |meter, by_module| retire_edit_bucket_map(meter, by_module, by_module_capacity),
        )?;

        let mut renames = Vec::new();
        let mut renames_capacity = 0;
        let rename = FileRename {
            old_file: copy_owned_text(request.control(), "old.wzi")?,
            new_file: copy_owned_text(request.control(), "new.wzi")?,
            revision: 0,
        };
        push_node(
            request.control(),
            &mut renames,
            &mut renames_capacity,
            rename,
        )?;
        finish_owned(
            request.control(),
            renames,
            Ok::<(), CompilerError>(()),
            |meter, renames| retire_file_renames(meter, renames, renames_capacity),
        )
    }

    #[test]
    fn module_identity_overflow_is_a_sticky_refusal() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let index = usize::try_from(u32::MAX).expect("u32 fits usize");
        let error = module_id(request.control(), index).unwrap_err();

        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(request.poll(), Err(error.clone()));
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn nonempty_change_map_has_a_hard_pinned_owner_bill() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 33,
                storage: 100,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut changes = HashMap::new();
        let mut capacity = 0;
        let name = copy_owned_text(request.control(), "x").unwrap();
        insert_change(
            request.control(),
            &mut changes,
            &mut capacity,
            Identity::Module(0),
            name,
        )
        .unwrap();
        finish_owned(
            request.control(),
            changes,
            Ok::<(), CompilerError>(()),
            |meter, changes| retire_change_map(meter, changes, capacity),
        )
        .unwrap();

        assert_eq!(
            request.usage(),
            CompilerUsage {
                work: 33,
                storage: 100,
                ..CompilerUsage::default()
            }
        );
        request.try_publish().unwrap();
    }

    #[test]
    fn duplicate_change_retires_the_rejected_text_owner() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 61,
                storage: 104,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut changes = HashMap::new();
        let mut capacity = 0;
        for _ in 0..2 {
            let name = copy_owned_text(request.control(), "x").unwrap();
            insert_change(
                request.control(),
                &mut changes,
                &mut capacity,
                Identity::Module(0),
                name,
            )
            .unwrap();
        }
        assert_eq!(changes.len(), 1);
        finish_owned(
            request.control(),
            changes,
            Ok::<(), CompilerError>(()),
            |meter, changes| retire_change_map(meter, changes, capacity),
        )
        .unwrap();

        assert_eq!(
            request.usage(),
            CompilerUsage {
                work: 61,
                storage: 104,
                ..CompilerUsage::default()
            }
        );
        request.try_publish().unwrap();
    }

    #[test]
    fn nonempty_replacement_set_has_a_hard_pinned_owner_bill() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 10,
                storage: 100,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut values = HashSet::new();
        let mut capacity = 0;
        let value = copy_owned_text(request.control(), "x").unwrap();
        insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
        finish_owned(
            request.control(),
            values,
            Ok::<(), CompilerError>(()),
            |meter, values| {
                retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
                    retire_text(meter, value)
                })
            },
        )
        .unwrap();

        assert_eq!(
            request.usage(),
            CompilerUsage {
                work: 10,
                storage: 100,
                ..CompilerUsage::default()
            }
        );
        request.try_publish().unwrap();
    }

    #[test]
    fn occurrence_collection_retires_its_nonempty_role_owner() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 12,
                storage: 101,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut occurrences = Occurrences::default();
        let field = copy_owned_text(request.control(), "field").unwrap();
        push(
            request.control(),
            &mut occurrences,
            Identity::Module(0),
            0,
            Span::new(0, 1),
            Role::ShorthandExplicit { field },
            false,
        )
        .unwrap();
        finish_owned(
            request.control(),
            occurrences,
            Ok::<(), CompilerError>(()),
            retire_occurrences,
        )
        .unwrap();

        assert_eq!(
            request.usage(),
            CompilerUsage {
                work: 12,
                storage: 101,
                ..CompilerUsage::default()
            }
        );
        request.try_publish().unwrap();
    }

    #[test]
    fn nested_edit_and_file_rename_owners_replay_exactly_when_discarded() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        construct_and_discard_nested_rename_owners(&measured).unwrap();
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        construct_and_discard_nested_rename_owners(&exact).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
    }

    #[test]
    fn text_owner_admission_refuses_before_materialization() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 0,
                storage: 4,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = copy_owned_text(request.control(), "x").unwrap_err();

        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(request.usage(), CompilerUsage::default());
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn duplicate_replacement_retires_the_rejected_text_owner() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 15,
                storage: 104,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut values = HashSet::new();
        let mut capacity = 0;
        for _ in 0..2 {
            let value = copy_owned_text(request.control(), "x").unwrap();
            insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
        }
        assert_eq!(values.len(), 1);
        finish_owned(
            request.control(),
            values,
            Ok::<(), CompilerError>(()),
            |meter, values| {
                retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
                    retire_text(meter, value)
                })
            },
        )
        .unwrap();

        assert_eq!(
            request.usage(),
            CompilerUsage {
                work: 15,
                storage: 104,
                ..CompilerUsage::default()
            }
        );
        request.try_publish().unwrap();
    }

    #[test]
    fn sole_replacement_transfers_its_text_owner() {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 9,
                storage: 100,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut values = HashSet::new();
        let mut capacity = 0;
        let value = copy_owned_text(request.control(), "x").unwrap();
        insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
        let value = take_replacement(request.control(), values, capacity).unwrap();

        assert_eq!(value, "x");
        assert_eq!(
            request.usage(),
            CompilerUsage {
                work: 9,
                storage: 100,
                ..CompilerUsage::default()
            }
        );
        request.try_publish().unwrap();
    }

    #[test]
    fn rejected_replacement_set_retires_every_text_owner() {
        const MESSAGE: &str = "two semantic renames require different text at the same token";

        let request = CompilerRequest::new(CompilerProfile::default());
        let mut values = HashSet::new();
        let mut capacity = 0;
        for value in ["x", "y"] {
            let value = copy_owned_text(request.control(), value).unwrap();
            insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
        }
        let before = request.usage();
        let error = take_replacement(request.control(), values, capacity).unwrap_err();
        let after = request.usage();

        assert!(matches!(
            error,
            RenameError::Rejected(RenameFailure {
                code: "overlapping-renames",
                ..
            })
        ));
        let expected_work = MESSAGE.len() as u64
            + crate::compiler_control::materialize::AGGREGATE_RETIREMENT_WORK
            + crate::compiler_control::materialize::TEXT_RETIREMENT_WORK
            + crate::compiler_control::materialize::COLLECTION_SHELL_RETIREMENT_WORK
            + 2 * (COLLECTION_ELEMENT_RETIREMENT_WORK
                + crate::compiler_control::materialize::TEXT_RETIREMENT_WORK);
        assert_eq!(after.work - before.work, expected_work);
        request.try_publish().unwrap();
    }

    #[test]
    fn early_replacement_rejection_retires_current_and_unvisited_buckets() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let occurrences = [
            Occurrence {
                identity: Identity::Module(0),
                module: 0,
                span: Span::new(0, 1),
                role: Role::Token,
                declaration: false,
            },
            Occurrence {
                identity: Identity::Module(1),
                module: 1,
                span: Span::new(0, 1),
                role: Role::Token,
                declaration: false,
            },
            Occurrence {
                identity: Identity::Module(2),
                module: 2,
                span: Span::new(0, 1),
                role: Role::Token,
                declaration: false,
            },
        ];
        let mut selected = Vec::new();
        let mut selected_capacity = 0;
        for (index, occurrence) in occurrences.iter().enumerate() {
            let mut bucket = Bucket::default();
            push_slot(
                request.control(),
                &mut bucket.values,
                &mut bucket.capacity,
                occurrence,
            )
            .unwrap();
            push_slot(
                request.control(),
                &mut selected,
                &mut selected_capacity,
                ((index, 0, 1), bucket),
            )
            .unwrap();
        }
        let mut selected = SelectedBuckets::new(selected, selected_capacity);
        let (_, current) = selected.next(request.control()).unwrap().unwrap();
        assert_eq!(selected.values.len(), 2);

        let mut replacements = HashSet::new();
        let mut replacements_capacity = 0;
        for replacement in ["x", "y"] {
            let replacement = copy_owned_text(request.control(), replacement).unwrap();
            insert_replacement(
                request.control(),
                &mut replacements,
                &mut replacements_capacity,
                replacement,
            )
            .unwrap();
        }
        let rejection =
            take_replacement(request.control(), replacements, replacements_capacity).unwrap_err();
        let before_cleanup = request.usage();
        let rejection = finish_owned(
            request.control(),
            current,
            Err::<(), _>(rejection),
            retire_selected_bucket,
        );
        let rejection = selected.finish(request.control(), rejection).unwrap_err();
        let after_cleanup = request.usage();

        assert!(matches!(
            rejection,
            RenameError::Rejected(RenameFailure {
                code: "overlapping-renames",
                ..
            })
        ));
        assert_eq!(after_cleanup.work - before_cleanup.work, 9);
        assert_eq!(after_cleanup.storage, before_cleanup.storage);
        request.try_publish().unwrap();
    }

    #[derive(Clone, Copy, Debug)]
    enum InsertionStop {
        Error,
        Cancel,
        Panic,
    }

    struct InsertionBudget {
        control: CompilerControl,
        stop: InsertionStop,
        target: usize,
        polls: Cell<usize>,
    }

    impl Budget for InsertionBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            if poll == self.target {
                match self.stop {
                    InsertionStop::Error => {
                        return Err(self.control.stop_error(CompilerError::Invalidated));
                    }
                    InsertionStop::Cancel => {
                        assert!(self.control.cancel_handle().cancel());
                    }
                    InsertionStop::Panic => panic!("injected rename insertion panic"),
                }
            }
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    #[test]
    fn text_owners_cover_every_insertion_exit_after_construction() {
        for (target, before_insert, expected) in
            [(2, true, (2, 4)), (2, false, (6, 36)), (3, false, (7, 100))]
        {
            for stop in [
                InsertionStop::Error,
                InsertionStop::Cancel,
                InsertionStop::Panic,
            ] {
                let budget = InsertionBudget {
                    control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
                    stop,
                    target,
                    polls: Cell::new(0),
                };
                let run = || -> Result<(), CompilerError> {
                    let mut values = HashSet::new();
                    let mut capacity = 0;
                    let value = copy_owned_text(&budget, "x")?;
                    if before_insert {
                        budget.poll()?;
                    }
                    insert_replacement(&budget, &mut values, &mut capacity, value)
                };
                match stop {
                    InsertionStop::Error => {
                        assert_eq!(run(), Err(CompilerError::Invalidated));
                    }
                    InsertionStop::Cancel => {
                        assert_eq!(run(), Err(CompilerError::Cancelled));
                    }
                    InsertionStop::Panic => {
                        assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
                    }
                }
                assert_eq!(
                    budget.control.usage(),
                    CompilerUsage {
                        work: expected.0,
                        storage: expected.1,
                        ..CompilerUsage::default()
                    }
                );
            }
        }
    }

    #[test]
    fn scalar_vec_shell_and_elements_have_exact_and_abnormal_boundaries() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut values = Vec::new();
        let mut capacity = 0;
        push_slot(measured.control(), &mut values, &mut capacity, 7u32).unwrap();
        let construction = measured.usage();
        charge_collection_retirement_walk(measured.control(), capacity, values.len()).unwrap();
        let usage = measured.usage();
        drop(values);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        let mut values = Vec::new();
        let mut capacity = 0;
        push_slot(exact.control(), &mut values, &mut capacity, 7u32).unwrap();
        charge_collection_retirement_walk(exact.control(), capacity, values.len()).unwrap();
        assert_eq!(exact.usage(), usage);
        drop(values);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: construction.work - 1,
                ..exact_limits(construction)
            }
            .validate()
            .unwrap(),
        );
        let mut values = Vec::new();
        let mut capacity = 0;
        let error = push_slot(one_under.control(), &mut values, &mut capacity, 7u32).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(values.is_empty());
        assert_eq!(capacity, 0);
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let mut values = Vec::new();
        let mut capacity = 0;
        push_slot(cancelled.control(), &mut values, &mut capacity, 7u32).unwrap();
        assert!(cancelled.cancel_handle().cancel());
        drop(values);
        assert_eq!(cancelled.usage(), construction);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn bucket_map_owns_both_collection_layers_before_nested_allocation() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
        let mut capacity = 0;
        ensure_bucket(measured.control(), &mut values, &mut capacity, 7, 4).unwrap();
        let bucket = values.get_mut(&7).unwrap();
        push_slot(
            measured.control(),
            &mut bucket.values,
            &mut bucket.capacity,
            11,
        )
        .unwrap();
        let construction = measured.usage();
        charge_bucket_map_retirement_walk(measured.control(), &values, capacity).unwrap();
        let usage = measured.usage();
        drop(values);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
        let mut capacity = 0;
        ensure_bucket(exact.control(), &mut values, &mut capacity, 7, 4).unwrap();
        let bucket = values.get_mut(&7).unwrap();
        push_slot(
            exact.control(),
            &mut bucket.values,
            &mut bucket.capacity,
            11,
        )
        .unwrap();
        charge_bucket_map_retirement_walk(exact.control(), &values, capacity).unwrap();
        assert_eq!(exact.usage(), usage);
        drop(values);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: construction.work - 1,
                ..exact_limits(construction)
            }
            .validate()
            .unwrap(),
        );
        let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
        let mut capacity = 0;
        ensure_bucket(one_under.control(), &mut values, &mut capacity, 7, 4).unwrap();
        let bucket = values.get_mut(&7).unwrap();
        let error = push_slot(
            one_under.control(),
            &mut bucket.values,
            &mut bucket.capacity,
            11,
        )
        .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(values.len(), 1);
        assert!(values[&7].values.is_empty());
        assert_eq!(values[&7].capacity, 0);
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
        let mut capacity = 0;
        ensure_bucket(cancelled.control(), &mut values, &mut capacity, 7, 4).unwrap();
        let bucket = values.get_mut(&7).unwrap();
        push_slot(
            cancelled.control(),
            &mut bucket.values,
            &mut bucket.capacity,
            11,
        )
        .unwrap();
        assert!(cancelled.cancel_handle().cancel());
        drop(values);
        assert_eq!(cancelled.usage(), construction);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn scalar_set_shell_and_members_have_exact_and_abnormal_boundaries() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut values = HashSet::new();
        let mut capacity = 0;
        insert_replacement(
            measured.control(),
            &mut values,
            &mut capacity,
            String::new(),
        )
        .unwrap();
        let construction = measured.usage();
        charge_collection_retirement_walk(measured.control(), capacity, values.len()).unwrap();
        let usage = measured.usage();
        drop(values);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        let mut values = HashSet::new();
        let mut capacity = 0;
        insert_replacement(exact.control(), &mut values, &mut capacity, String::new()).unwrap();
        charge_collection_retirement_walk(exact.control(), capacity, values.len()).unwrap();
        assert_eq!(exact.usage(), usage);
        drop(values);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: construction.work - 1,
                ..exact_limits(construction)
            }
            .validate()
            .unwrap(),
        );
        let mut values = HashSet::new();
        let mut capacity = 0;
        let error = insert_replacement(
            one_under.control(),
            &mut values,
            &mut capacity,
            String::new(),
        )
        .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(values.is_empty());
        assert!(capacity > 0);
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let mut values = HashSet::new();
        let mut capacity = 0;
        insert_replacement(
            cancelled.control(),
            &mut values,
            &mut capacity,
            String::new(),
        )
        .unwrap();
        assert!(cancelled.cancel_handle().cancel());
        drop(values);
        assert_eq!(cancelled.usage(), construction);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn nonempty_rename_replays_at_its_exact_measured_limits() {
        let session = complete_virtual_session();
        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = session
            .rename_with_request(&measured, "a.wzi", 3, "renamed")
            .unwrap();
        let usage = measured.usage();
        measured.try_publish().unwrap();

        assert_eq!(expected.edits.len(), 1);
        assert_eq!(expected.edits[0].file, "a.wzi");
        assert_eq!(expected.edits[0].edits.len(), 1);
        assert_eq!(expected.edits[0].edits[0].replacement, "renamed");
        assert!(expected.renames.is_empty());

        let session = complete_virtual_session();
        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        let replayed = session
            .rename_with_request(&exact, "a.wzi", 3, "renamed")
            .unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        assert_eq!(replayed.edits.len(), expected.edits.len());
        assert_eq!(replayed.edits[0].file, expected.edits[0].file);
        assert_eq!(replayed.edits[0].edits, expected.edits[0].edits);
        assert_eq!(replayed.renames.len(), expected.renames.len());
    }

    #[test]
    fn virtual_validation_has_an_exact_success_bill() {
        let session = virtual_session();
        let measured = CompilerRequest::new(CompilerProfile::default());
        session
            .validate_virtual(
                &measured,
                &session.role,
                &HashMap::new(),
                &[],
                &HashMap::new(),
            )
            .unwrap();
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let session = virtual_session();
        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        session
            .validate_virtual(&exact, &session.role, &HashMap::new(), &[], &HashMap::new())
            .unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
    }

    #[test]
    fn virtual_module_owners_precede_partial_reanalysis_cancellation() {
        let session = virtual_session();
        let measured = CompilerRequest::new(CompilerProfile::default());
        let calls = std::cell::Cell::new(0);
        let boundary = std::cell::Cell::new(0);
        assert!(matches!(
            cancel_second_virtual_analysis(&measured, &session, &calls, &boundary),
            Err(RenameError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(calls.get(), 2);
        let usage = measured.usage();
        let boundary = boundary.get();
        assert_eq!(usage.work, boundary);
        assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        let calls = std::cell::Cell::new(0);
        let exact_boundary = std::cell::Cell::new(0);
        assert!(matches!(
            cancel_second_virtual_analysis(&exact, &session, &calls, &exact_boundary),
            Err(RenameError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(calls.get(), 2);
        assert_eq!(exact_boundary.get(), boundary);
        assert_eq!(exact.usage(), usage);
        assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: boundary - 1,
                ..exact_limits(usage)
            }
            .validate()
            .unwrap(),
        );
        let calls = std::cell::Cell::new(0);
        let refused_boundary = std::cell::Cell::new(0);
        let error =
            match cancel_second_virtual_analysis(&one_under, &session, &calls, &refused_boundary) {
                Ok(_) => panic!("second virtual module did not require its retirement permit"),
                Err(RenameError::Compiler(error)) => error,
                Err(RenameError::Rejected(error)) => panic!("unexpected rename rejection: {error}"),
            };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(calls.get(), 1);
        assert_eq!(refused_boundary.get(), 0);
        assert_eq!(
            one_under.usage().work,
            boundary - project::MODULE_DATA_RETIREMENT_WORK
        );
        assert_eq!(one_under.try_publish(), Err(error));
    }

    fn session_of(modules: &[(&str, &str)]) -> Session {
        let modules = modules
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), (*source).into()).unwrap()
            })
            .collect();
        let mut session = Session::from_modules(modules, 0).unwrap();
        session.complete_project = true;
        session
    }

    #[test]
    fn declaration_index_preserves_recovery_and_duplicate_identities() {
        let source = "struct Token { value: Int }\nstruct Token { other: Int }\nenum Choice { First }\nenum Choice { Second }\nlet token = 1\nlet token = 2\nstruct { value: Int }\nenum { Missing }\nlet = 3\n";
        let session = session_of(&[("left", source), ("right", source)]);
        let request = CompilerRequest::new(CompilerProfile::default());
        let meter = request.control();
        let world = &session.checked.world;
        let declarations = DeclarationIndex::new(meter, world).unwrap();
        let mut recovered = 0;
        let mut rejected = 0;
        for (index, module) in session.modules.iter().enumerate() {
            if module.is_standard() {
                continue;
            }
            let module_id = module_id(meter, index).unwrap();
            for item in module.ast().written_items() {
                let (kind, name, expected) = match item {
                    ast::Item::Struct(def) => (
                        DeclarationKind::Struct,
                        &def.name,
                        world.structs.iter().position(|info| {
                            info.module == module_id && info.name_span == def.name.span
                        }),
                    ),
                    ast::Item::Enum(def) => (
                        DeclarationKind::Enum,
                        &def.name,
                        world.enums.iter().position(|info| {
                            info.module == module_id && info.name_span == def.name.span
                        }),
                    ),
                    ast::Item::Const(def) => (
                        DeclarationKind::Constant,
                        &def.name,
                        world.consts.iter().position(|info| {
                            info.module == module_id && info.name_span == def.name.span
                        }),
                    ),
                    _ => continue,
                };
                let actual = declarations.get(meter, kind, module_id, name.span).unwrap();
                assert_eq!(actual, expected.map(|id| u32::try_from(id).unwrap()));
                recovered += usize::from(name.text.is_empty() && actual.is_some());
                rejected += usize::from(!name.text.is_empty() && actual.is_none());
                assert_eq!(
                    declarations
                        .get(meter, kind, ModuleId(u32::MAX), name.span)
                        .unwrap(),
                    None
                );
            }
        }
        assert!(recovered >= 6, "recovered declarations: {recovered}");
        assert!(rejected >= 6, "rejected duplicates: {rejected}");
        declarations.retire(meter).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn declaration_index_uses_full_keys_and_constant_lookup_work() {
        let session = session_of(&[("main", "struct Token { value: Int }\n")]);
        let request = CompilerRequest::new(CompilerProfile::default());
        let meter = request.control();
        let mut declarations = DeclarationIndex::new(meter, &session.checked.world).unwrap();
        let key = (DeclarationKind::Struct, ModuleId(10_000), Span::new(5, 10));
        declarations.insert(meter, key, 7).unwrap();
        declarations.insert(meter, key, 8).unwrap();
        let before = meter.usage();
        assert_eq!(
            declarations.get(meter, key.0, key.1, key.2).unwrap(),
            Some(7)
        );
        let lookup_work = meter.usage().work - before.work;
        for offset in 0..1000 {
            declarations
                .insert(
                    meter,
                    (
                        DeclarationKind::Enum,
                        ModuleId(10_000),
                        Span::new(5, 10 + offset),
                    ),
                    offset,
                )
                .unwrap();
        }
        let before = meter.usage();
        assert_eq!(
            declarations.get(meter, key.0, key.1, key.2).unwrap(),
            Some(7)
        );
        assert_eq!(meter.usage().work - before.work, lookup_work);
        assert_eq!(
            declarations
                .get(meter, DeclarationKind::Enum, key.1, key.2)
                .unwrap(),
            Some(0)
        );
        assert_eq!(
            declarations
                .get(meter, key.0, key.1, Span::new(5, 11))
                .unwrap(),
            None
        );
        declarations.retire(meter).unwrap();
        request.try_publish().unwrap();
    }

    struct DeclarationBoundary {
        control: CompilerControl,
        calls: Cell<usize>,
        stop: Option<(usize, InsertionStop)>,
    }

    impl DeclarationBoundary {
        fn step(&self) -> Result<(), CompilerError> {
            let call = self.calls.get() + 1;
            self.calls.set(call);
            if let Some((at, stop)) = self.stop
                && call == at
            {
                match stop {
                    InsertionStop::Error => {
                        return Err(self.control.stop_error(CompilerError::Invalidated));
                    }
                    InsertionStop::Cancel => {
                        self.control.cancel_handle().cancel();
                    }
                    InsertionStop::Panic => panic!("declaration index boundary"),
                }
            }
            self.control.poll()
        }
    }

    impl Budget for DeclarationBoundary {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.step()?;
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.step()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    #[test]
    fn declaration_index_owns_partial_construction_and_retirement_on_every_exit() {
        let session = session_of(&[(
            "main",
            "struct Token { value: Int }\nenum Choice { First }\nlet token = 1\n",
        )]);
        let world = &session.checked.world;
        let run = |meter: &dyn Budget| {
            let declarations = DeclarationIndex::new(meter, world)?;
            let queried = declarations.get(
                meter,
                DeclarationKind::Struct,
                ModuleId(u32::MAX),
                Span::new(0, 0),
            );
            finish_owned(meter, declarations, queried, |meter, declarations| {
                declarations.retire(meter)
            })
        };
        let measured = DeclarationBoundary {
            control: CompilerControl::new(CompilerProfile::default()),
            calls: Cell::new(0),
            stop: None,
        };
        assert_eq!(run(&measured).unwrap(), None);
        let usage = measured.control.usage();
        for (work, storage, succeeds) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let meter = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            assert_eq!(run(&meter).is_ok(), succeeds);
        }
        for at in 1..=measured.calls.get() {
            for stop in [
                InsertionStop::Error,
                InsertionStop::Cancel,
                InsertionStop::Panic,
            ] {
                let meter = DeclarationBoundary {
                    control: CompilerControl::new(CompilerProfile::default()),
                    calls: Cell::new(0),
                    stop: Some((at, stop)),
                };
                let result = catch_unwind(AssertUnwindSafe(|| run(&meter)));
                if matches!(stop, InsertionStop::Panic) {
                    assert!(result.is_err(), "at {at}");
                } else {
                    assert!(result.unwrap().is_err(), "at {at}");
                    let usage = meter.control.usage();
                    assert!(meter.control.charge_work(1).is_err());
                    assert_eq!(meter.control.usage(), usage);
                }
            }
        }
        assert_eq!(
            session.modules[0].source,
            "struct Token { value: Int }\nenum Choice { First }\nlet token = 1\n"
        );
    }

    /// Every file after the rename, in session order.
    fn renamed(session: &Session, file: &str, needle: &str, new_name: &str) -> Vec<String> {
        let index = session
            .modules
            .iter()
            .position(|module| module.path == file)
            .unwrap();
        let offset = session.modules[index].source.find(needle).unwrap() as u32;
        let change = session.rename(file, offset, new_name).unwrap();
        session
            .modules
            .iter()
            .filter(|module| !module.is_standard())
            .map(|module| {
                let mut source = module.source.clone();
                let mut edits: Vec<_> = change
                    .edits
                    .iter()
                    .filter(|edits| edits.file == module.path)
                    .flat_map(|edits| edits.edits.iter())
                    .collect();
                edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
                for edit in edits {
                    source.replace_range(
                        edit.span.start as usize..edit.span.end as usize,
                        &edit.replacement,
                    );
                }
                source
            })
            .collect()
    }

    /// An interface is renamed where it is declared, bounded on and conformed
    /// to; a derived trait beside it is not.
    #[test]
    fn an_interface_renames_with_its_bounds_and_conformances() {
        let session = session_of(&[(
            "main",
            "interface Describe {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n\nconform Point to Describe {\n    fn describe(point: Point) -> String {\n        \"point\"\n    }\n}\n\nfn show<T: Describe + Show>(value: T) -> String {\n    \"{value}\"\n}\n",
        )]);
        assert_eq!(
            renamed(&session, "main.wzi", "Describe", "Describes"),
            [
                "interface Describes {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n\nconform Point to Describes {\n    fn describe(point: Point) -> String {\n        \"point\"\n    }\n}\n\nfn show<T: Describes + Show>(value: T) -> String {\n    \"{value}\"\n}\n"
            ]
        );
    }

    /// Another module reaches the interface through the path of an import
    /// and a qualified bound. A written binding is a separate name; a bare
    /// import's binding is its last segment, so it follows the rename.
    #[test]
    fn an_interface_renames_across_the_modules_that_import_it() {
        let shapes = "pub interface Describe {\n    fn describe(value: Self) -> String\n}\n";
        let renamed_shapes =
            "pub interface Describes {\n    fn describe(value: Self) -> String\n}\n";
        let session = session_of(&[
            (
                "main",
                "import shapes\nimport shapes.Describe as Describing\n\nfn first<T: Describing>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describe>(value: T) -> T {\n    value\n}\n",
            ),
            ("shapes", shapes),
        ]);
        assert_eq!(
            renamed(&session, "shapes.wzi", "Describe", "Describes"),
            [
                "import shapes\nimport shapes.Describes as Describing\n\nfn first<T: Describing>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describes>(value: T) -> T {\n    value\n}\n",
                renamed_shapes,
            ]
        );
        let session = session_of(&[
            (
                "main",
                "import shapes\nimport shapes.Describe\n\nfn first<T: Describe>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describe>(value: T) -> T {\n    value\n}\n",
            ),
            ("shapes", shapes),
        ]);
        assert_eq!(
            renamed(&session, "shapes.wzi", "Describe", "Describes"),
            [
                "import shapes\nimport shapes.Describes\n\nfn first<T: Describes>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describes>(value: T) -> T {\n    value\n}\n",
                renamed_shapes,
            ]
        );
    }

    /// A conformance's parameter is in scope in its functions.
    #[test]
    fn a_conformance_parameter_renames_with_its_uses_in_the_block() {
        let session = session_of(&[(
            "main",
            "struct Pair<T> {\n    first: T\n}\n\nconform Pair<T: Show> to Describe {\n    fn describe(pair: Pair<T>) -> String {\n        \"pair\"\n    }\n}\n",
        )]);
        assert_eq!(
            renamed(&session, "main.wzi", "T: Show", "Item"),
            [
                "struct Pair<T> {\n    first: T\n}\n\nconform Pair<Item: Show> to Describe {\n    fn describe(pair: Pair<Item>) -> String {\n        \"pair\"\n    }\n}\n"
            ]
        );
    }

    /// A bound names a trait, so a type that shares the trait's name is
    /// renamed everywhere but there.
    #[test]
    fn a_type_named_like_a_derived_trait_leaves_bounds_alone() {
        let session = session_of(&[(
            "main",
            "struct Show {\n    x: Int\n}\n\nfn shown<T: Show>(value: T) -> T {\n    value\n}\n\nfn make() -> Show {\n    Show(x: 1)\n}\n",
        )]);
        assert_eq!(
            renamed(&session, "main.wzi", "Show", "Shown"),
            [
                "struct Shown {\n    x: Int\n}\n\nfn shown<T: Show>(value: T) -> T {\n    value\n}\n\nfn make() -> Shown {\n    Shown(x: 1)\n}\n"
            ]
        );
    }

    const REQUIREMENT: &str = "interface Describe {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n\nstruct Label {\n    text: String\n}\n\nconform Point to Describe {\n    fn describe(point: Point) -> String {\n        \"point\"\n    }\n}\n\nconform Label to Describe {\n    fn describe(label: Label) -> String {\n        label.text\n    }\n}\n\nfn twice<T: Describe>(value: T) -> String {\n    value.describe()\n}\n\nfn show() -> String {\n    let label = Label(text: \"a\")\n    \"{Point(x: 1).describe()} {describe(label)}\"\n}\n";

    /// A requirement and the functions that implement it are one name, renamed
    /// together with every call that reaches them, from any of them.
    #[test]
    fn a_requirement_renames_with_its_implementations_and_their_calls() {
        let session = session_of(&[("main", REQUIREMENT)]);
        let expected = REQUIREMENT.replace("describe(", "render(");
        assert_eq!(expected.matches("render(").count(), 6);
        for needle in [
            "describe(value: Self",
            "describe(label: Label",
            "describe(label)",
        ] {
            assert_eq!(
                renamed(&session, "main.wzi", needle, "render"),
                std::slice::from_ref(&expected),
                "from {needle}"
            );
        }
    }

    /// An interface and a type share a module's names, so a rename that
    /// would make them clash is refused in either direction.
    #[test]
    fn an_interface_and_a_type_never_rename_into_one_name() {
        let session = session_of(&[(
            "main",
            "interface Describe {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n",
        )]);
        let index = session
            .modules
            .iter()
            .position(|module| module.path == "main.wzi")
            .unwrap();
        for (needle, new_name) in [("Describe", "Point"), ("Point", "Describe")] {
            let offset = session.modules[index].source.find(needle).unwrap() as u32;
            let Err(RenameError::Rejected(failure)) = session.rename("main.wzi", offset, new_name)
            else {
                panic!("renaming `{needle}` to `{new_name}` is refused");
            };
            assert_eq!(failure.code, "rename-collision");
            assert!(
                failure.message.contains("`duplicate-name`"),
                "{}",
                failure.message
            );
        }
    }
}
