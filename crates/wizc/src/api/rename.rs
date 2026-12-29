mod edits;
mod equivalence;
mod identities;
mod occurrences;
mod retirement;
mod unread;

pub(super) use retirement::retire_workspace_change;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::path::Path;
use std::sync::Arc;

use crate::api::Location;
use crate::api::projection::Projection;
use crate::api::retirement::charge_collection_retirement_walk;
use crate::api::retirement::retire_location;
use crate::check::effects::EffectId;
use crate::check::types::InterfaceId;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, copy_prepaid_text, finish_owned,
    format_prepaid_text, push_admitting_shell, retire_aggregate_owner, retire_collection,
    retire_owned_text, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole};
use crate::diagnostics::TextEdit;
use crate::naming::{NameClass, canonicalize_in, is_canonical_in};
use crate::project;
use wizir::ids::{ConstId, EnumId, FnId, ModuleId, StructId};
use wizir::span::Span;

use super::Session;
use edits::{
    ensure_bucket, import_replacement, insert_change, insert_replacement, take_replacement,
};
use identities::{follow_implicit_imports, identity_key, target_at};
use retirement::{
    push_owned_node, push_slot, retire_change_map, retire_edit_bucket_map, retire_file_renames,
    retire_occurrences, retire_selected_bucket,
};
use unread::Unread;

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
    pub(super) fn into_parts_with_request(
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
    /// An import's binding, by its module and item.
    ImportBinding(usize, u32),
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
    /// An interface, by the module and item of its declaration.
    Interface(usize, u32),
    /// A requirement together with every function that implements it.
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
    /// A written `as` binding, with the last path segment it would repeat and its span.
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
    pub fn references_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        include_declaration: bool,
    ) -> Result<Vec<Location>, RenameError> {
        let meter = request.control();
        self.require_complete_project(
            meter,
            "find references needs the complete project, including files that may contain reverse uses",
        )?;
        let index = self
            .index_of_with_request(request, file)?
            .ok_or_else(|| failure(meter, "unknown-file", file))?;
        let occurrences = self.semantic_occurrences(meter)?;
        let found = (|| -> Result<Vec<Location>, CompilerError> {
            let Some(identity) = target_at(meter, &occurrences.values, index, offset)? else {
                return Ok(Vec::new());
            };
            let imports = self.imported_reference_identities(meter, identity)?;
            let sites = selected_reference_sites(
                meter,
                &occurrences.values,
                identity,
                &imports,
                include_declaration,
            );
            let sites = finish_owned(meter, imports, sites, |meter, imports| {
                retire_collection(meter, imports.iter(), !imports.is_empty(), |_, _| Ok(()))
            })?;
            let located = self.reference_locations_with_request(request, &sites);
            finish_owned(meter, sites, located, |meter, sites| {
                retire_collection(meter, sites.iter(), !sites.is_empty(), |_, _| Ok(()))
            })
        })();
        finish_owned(meter, occurrences, found, retire_occurrences).map_err(RenameError::from)
    }

    fn imported_reference_identities(
        &self,
        meter: &dyn Budget,
        identity: Identity,
    ) -> Result<Vec<Identity>, CompilerError> {
        let mut imports = Vec::new();
        let mut capacity = 0;
        let gathered = (|| -> Result<(), CompilerError> {
            if matches!(identity, Identity::ImportBinding(..)) {
                return Ok(());
            }
            for (module_index, data) in self.modules.iter().enumerate() {
                meter.work(1)?;
                if data.is_standard() {
                    continue;
                }
                for (item_index, item) in data.lowered.module.written_items().iter().enumerate() {
                    meter.work(1)?;
                    let crate::ast::Item::Import(import) = item else {
                        continue;
                    };
                    let Some(binding) = import.bound_name() else {
                        continue;
                    };
                    if self.imported_item_identity(meter, module_index, import, &binding.text)?
                        == Some(identity)
                    {
                        let item_index =
                            u32::try_from(item_index).map_err(|_| meter.overflow_error())?;
                        push_slot(
                            meter,
                            &mut imports,
                            &mut capacity,
                            Identity::ImportBinding(module_index, item_index),
                        )?;
                    }
                }
            }
            if imports.len() > 1 {
                let length = u64_len(meter, imports.len())?;
                meter.sort(
                    length,
                    length
                        .checked_mul(IDENTITY_KEY_BYTES)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                imports.sort_unstable_by_key(|import| identity_key(*import));
            }
            meter.poll()
        })();
        match gathered {
            Ok(()) => Ok(imports),
            Err(error) => finish_owned(meter, imports, Err(error), |meter, imports| {
                retire_collection(meter, imports.iter(), capacity != 0, |_, _| Ok(()))
            }),
        }
    }

    fn reference_locations_with_request(
        &self,
        request: &CompilerRequest,
        sites: &[(usize, Span)],
    ) -> Result<Vec<Location>, CompilerError> {
        Projection::run(self, request, |projection| {
            let meter = request.control();
            let mut locations = Vec::new();
            let mut capacity = 0;
            let located = (|| -> Result<(), CompilerError> {
                for &(module, span) in sites {
                    meter.work(1)?;
                    let location = projection.locate(module, span)?;
                    push_admitting_shell(meter, &mut locations, &mut capacity, location)?;
                }
                meter.poll()
            })();
            match located {
                Ok(()) => Ok(locations),
                Err(error) => finish_owned(meter, locations, Err(error), |meter, locations| {
                    retire_collection(meter, locations.iter(), capacity != 0, retire_location)
                }),
            }
        })
    }

    pub fn rename(
        &self,
        file: &str,
        offset: u32,
        new_name: &str,
    ) -> Result<WorkspaceChange, RenameError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        publish_rename_result(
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
        self.require_complete_project(
            meter,
            "semantic rename needs the complete project, including files that may contain reverse uses",
        )?;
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
                copy_prepaid_text(meter, new_name)?,
            )?;
            self.materialize_change(
                request,
                Some(&role),
                &occurrences.values,
                changes,
                changes_capacity,
            )
        })();
        finish_owned(meter, occurrences, renamed, retire_occurrences)
    }

    /// The names declared at these offsets of a one-file program; the caller validates, since the rename may remove the program's errors.
    pub(crate) fn rename_declarations_with_request(
        &self,
        request: &CompilerRequest,
        renames: &[(u32, String)],
    ) -> Result<WorkspaceChange, RenameError> {
        request.poll()?;
        let meter = request.control();
        let occurrences = self.semantic_occurrences(meter)?;
        let renamed = (|| -> Result<WorkspaceChange, RenameError> {
            let mut changes = HashMap::new();
            let mut changes_capacity = 0;
            for (offset, new_name) in renames {
                let identity = target_at(meter, &occurrences.values, self.entry, *offset)?
                    .ok_or_else(|| {
                        failure(
                            meter,
                            "not-renamable",
                            "there is no renamable name at that position",
                        )
                    })?;
                insert_change(
                    meter,
                    &mut changes,
                    &mut changes_capacity,
                    identity,
                    copy_prepaid_text(meter, new_name)?,
                )?;
            }
            self.materialize_change(
                request,
                None,
                &occurrences.values,
                changes,
                changes_capacity,
            )
        })();
        finish_owned(meter, occurrences, renamed, retire_occurrences)
    }

    pub(super) fn canonical_name_change_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<WorkspaceChange, RenameError> {
        request.poll()?;
        let meter = request.control();
        self.require_complete_project(
            meter,
            "semantic rename needs the complete project, including files that may contain reverse uses",
        )?;
        let occurrences = self.semantic_occurrences(meter)?;
        let changed = (|| -> Result<WorkspaceChange, RenameError> {
            let mut changes = HashMap::new();
            let mut changes_capacity = 0;
            let unread = self.unread_names(meter, &occurrences.values)?;
            self.collect_canonical_declarations(
                meter,
                (&occurrences.values, &unread),
                &mut changes,
                &mut changes_capacity,
            )?;
            self.collect_canonical_modules(meter, &unread, &mut changes, &mut changes_capacity)?;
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
                Some(&role),
                &occurrences.values,
                changes,
                changes_capacity,
            )
        })();
        finish_owned(meter, occurrences, changed, retire_occurrences)
    }

    fn require_complete_project(
        &self,
        budget: &dyn Budget,
        message: &str,
    ) -> Result<(), RenameError> {
        budget.work(1)?;
        if self.complete_project {
            Ok(())
        } else {
            Err(failure(budget, "incomplete-project", message))
        }
    }

    fn materialize_change(
        &self,
        request: &CompilerRequest,
        role: Option<&AnalysisRole>,
        occurrences: &[Occurrence],
        mut changes: HashMap<Identity, String>,
        mut changes_capacity: u64,
    ) -> Result<WorkspaceChange, RenameError> {
        let meter = request.control();
        if let Err(error) =
            follow_implicit_imports(meter, occurrences, &mut changes, &mut changes_capacity)
        {
            return finish_owned(meter, changes, Err(error.into()), |budget, changes| {
                retire_change_map(budget, changes, changes_capacity)
            });
        }
        let mut ordered_changes = Vec::new();
        let mut ordered_changes_capacity = 0;
        let built = (|| -> Result<WorkspaceChange, RenameError> {
            order_changes(
                meter,
                &changes,
                &mut ordered_changes,
                &mut ordered_changes_capacity,
            )?;
            self.require_valid_new_names(meter, occurrences, &ordered_changes)?;
            if role.is_some() {
                self.require_read_names(request, occurrences, &ordered_changes)?;
            }
            self.prepare_change(request, role, occurrences, &changes, &ordered_changes)
        })();
        let built = finish_owned(meter, ordered_changes, built, |budget, ordered_changes| {
            retire_collection(
                budget,
                ordered_changes.iter(),
                ordered_changes_capacity != 0,
                |_, _| Ok(()),
            )
        });
        finish_owned(meter, changes, built, |budget, changes| {
            retire_change_map(budget, changes, changes_capacity)
        })
    }

    fn collect_canonical_declarations(
        &self,
        budget: &dyn Budget,
        (occurrences, unread): (&[Occurrence], &Unread<'_>),
        changes: &mut HashMap<Identity, String>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        for occurrence in occurrences {
            budget.work(1)?;
            if !occurrence.declaration || !self.modules[occurrence.module].in_root_package() {
                continue;
            }
            budget.lookup(IDENTITY_KEY_BYTES)?;
            if changes.contains_key(&occurrence.identity) {
                continue;
            }
            let Some((name, class)) = self.identity_name(budget, occurrence.identity)? else {
                continue;
            };
            insert_canonical(
                budget,
                unread,
                changes,
                capacity,
                occurrence.identity,
                (name, class),
            )?;
        }
        // A name another package declares, even one a root conformance implements, is that package's to rename.
        for occurrence in occurrences {
            budget.work(1)?;
            if !occurrence.declaration || self.modules[occurrence.module].in_root_package() {
                continue;
            }
            budget.lookup(IDENTITY_KEY_BYTES)?;
            if let Some(name) = changes.remove(&occurrence.identity) {
                retire_owned_text(budget, name)?;
            }
        }
        Ok(())
    }

    fn collect_canonical_modules(
        &self,
        budget: &dyn Budget,
        unread: &Unread<'_>,
        changes: &mut HashMap<Identity, String>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        for (index, module) in self.modules.iter().enumerate() {
            budget.work(1)?;
            if !module.in_root_package() {
                continue;
            }
            budget.work(u64_len(budget, module.path.len())?)?;
            let Some(stem) = Path::new(&module.path)
                .file_stem()
                .and_then(|stem| stem.to_str())
            else {
                continue;
            };
            insert_canonical(
                budget,
                unread,
                changes,
                capacity,
                Identity::Module(index),
                (stem, NameClass::Snake),
            )?;
        }
        Ok(())
    }

    fn require_valid_new_names(
        &self,
        budget: &dyn Budget,
        occurrences: &[Occurrence],
        ordered_changes: &[(&Identity, &String)],
    ) -> Result<(), RenameError> {
        for &(identity, new_name) in ordered_changes {
            budget.work(1)?;
            let (_, class) = self.identity_name(budget, *identity)?.ok_or_else(|| {
                failure(
                    budget,
                    "not-renamable",
                    "the selected name has no writable declaration",
                )
            })?;
            if let Some(message) = self.generated_name_refusal(budget, *identity)? {
                return Err(failure_owned(budget, "not-renamable", message));
            }
            if let Some(message) = self.derived_name_written(budget, occurrences, *identity)? {
                return Err(failure_owned(budget, "not-renamable", message));
            }
            let canonical = is_canonical_in(budget, new_name, class)?;
            budget.work(
                u64_len(budget, new_name.len())?
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?,
            )?;
            if !canonical || crate::syntax::token::keyword(new_name).is_some() {
                let message = format_prepaid_text(
                    budget,
                    format_args!(
                        "`{new_name}` is not a canonical, unreserved name for this declaration"
                    ),
                )?;
                return Err(failure_owned(budget, "invalid-rename", message));
            }
            self.require_writable(budget, occurrences, *identity)?;
        }
        Ok(())
    }

    fn require_read_names(
        &self,
        request: &CompilerRequest,
        occurrences: &[Occurrence],
        ordered_changes: &[(&Identity, &String)],
    ) -> Result<(), RenameError> {
        let meter = request.control();
        let unread = self.unread_names(meter, occurrences)?;
        let mut first: Option<(&str, usize, u32)> = None;
        for &(identity, new_name) in ordered_changes {
            meter.work(1)?;
            let Some((old, _)) = self.identity_name(meter, *identity)? else {
                continue;
            };
            if !text_eq(meter, old, new_name)?
                && let Some(found) = unread.first(meter, *identity, old, new_name)?
                && first.is_none_or(|known| (found.1, found.2) < (known.1, known.2))
            {
                first = Some(found);
            }
        }
        let Some((name, index, offset)) = first else {
            return Ok(());
        };
        let at = self
            .location_of_with_request(request, index, Span::new(offset, offset))?
            .start;
        let message = format_prepaid_text(
            meter,
            format_args!(
                "the program's errors leave what `{name}` means at {}:{}:{} unknown, so the rename could miss it or \
                 change it: fix them first",
                self.modules[index].path,
                at.line + 1,
                at.column + 1
            ),
        )?;
        Err(failure_owned(meter, "not-renamable", message))
    }

    fn require_writable(
        &self,
        budget: &dyn Budget,
        occurrences: &[Occurrence],
        identity: Identity,
    ) -> Result<(), RenameError> {
        let mut declared = match identity {
            Identity::Module(index) => self.modules[index].in_root_package(),
            _ => false,
        };
        for occurrence in occurrences {
            budget.work(1)?;
            if !occurrence.declaration || occurrence.identity != identity {
                continue;
            }
            if !self.modules[occurrence.module].in_root_package() {
                return Err(failure(
                    budget,
                    "not-renamable",
                    "the selected name has a declaration outside the writable package",
                ));
            }
            declared = true;
        }
        if declared {
            return Ok(());
        }
        Err(failure(
            budget,
            "not-renamable",
            "the selected name has no writable declaration",
        ))
    }

    fn prepare_change(
        &self,
        request: &CompilerRequest,
        role: Option<&AnalysisRole>,
        occurrences: &[Occurrence],
        changes: &HashMap<Identity, String>,
        ordered_changes: &[(&Identity, &String)],
    ) -> Result<WorkspaceChange, RenameError> {
        let meter = request.control();
        let mut selected = select_occurrences(meter, occurrences, changes)?;
        let mut by_module: HashMap<usize, Bucket<TextEdit>> = HashMap::new();
        let mut by_module_capacity = 0;
        let edits_prepared = prepare_edits(
            meter,
            &mut selected,
            occurrences,
            changes,
            &mut by_module,
            &mut by_module_capacity,
        );
        let edits_prepared = selected.finish(meter, edits_prepared);
        if let Err(error) = edits_prepared {
            return finish_owned(meter, by_module, Err(error), |budget, by_module| {
                retire_edit_bucket_map(budget, by_module, by_module_capacity)
            });
        }

        let mut renames = Vec::new();
        let mut renames_capacity = 0;
        let prepared = self
            .prepare_file_renames(
                request,
                ordered_changes,
                &mut renames,
                &mut renames_capacity,
            )
            .and_then(|()| self.require_sound_edits(meter, &by_module))
            .and_then(|()| {
                role.map_or(Ok(()), |role| {
                    self.validate_virtual(request, role, &by_module, &renames, changes)
                })
            });
        if let Err(error) = prepared {
            let result = finish_owned(meter, renames, Err(error), |budget, renames| {
                retire_file_renames(budget, renames, renames_capacity)
            });
            return finish_owned(meter, by_module, result, |budget, by_module| {
                retire_edit_bucket_map(budget, by_module, by_module_capacity)
            });
        }
        let edits = self.workspace_edits(meter, by_module, by_module_capacity)?;
        sort_file_renames(meter, &mut renames)?;
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(WorkspaceChange { edits, renames })
    }

    fn prepare_file_renames(
        &self,
        request: &CompilerRequest,
        ordered_changes: &[(&Identity, &String)],
        renames: &mut Vec<FileRename>,
        capacity: &mut u64,
    ) -> Result<(), RenameError> {
        let meter = request.control();
        for &(identity, new_name) in ordered_changes {
            meter.work(1)?;
            let Identity::Module(index) = identity else {
                continue;
            };
            if let Some(rename) = self.file_rename(request, *index, new_name)? {
                push_owned_node(meter, renames, capacity, rename)?;
            }
        }
        Ok(())
    }

    fn require_sound_edits(
        &self,
        budget: &dyn Budget,
        by_module: &HashMap<usize, Bucket<TextEdit>>,
    ) -> Result<(), RenameError> {
        for (&module, bucket) in by_module {
            budget.work(1)?;
            let module = &self.modules[module];
            let mut spans = Vec::new();
            let mut spans_capacity = 0;
            let checked = check_edit_spans(
                budget,
                &module.path,
                module.source.len(),
                &bucket.values,
                &mut spans,
                &mut spans_capacity,
            );
            finish_owned(budget, spans, checked, |budget, spans| {
                charge_collection_retirement_walk(budget, spans_capacity, spans.len())
            })?;
        }
        Ok(())
    }

    fn workspace_edits(
        &self,
        budget: &dyn Budget,
        by_module: HashMap<usize, Bucket<TextEdit>>,
        by_module_capacity: u64,
    ) -> Result<Vec<WorkspaceEdits>, CompilerError> {
        let mut ordered = Vec::new();
        let mut ordered_capacity = 0;
        charge_collection_retirement_walk(budget, by_module_capacity, by_module.len())?;
        for entry in by_module {
            push_slot(budget, &mut ordered, &mut ordered_capacity, entry)?;
        }
        budget.sort(
            u64_len(budget, ordered.len())?,
            u64_len(budget, ordered.len())?
                .checked_mul(MODULE_KEY_BYTES)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        ordered.sort_by_key(|(module, _)| *module);
        charge_collection_retirement_walk(budget, ordered_capacity, ordered.len())?;
        let mut edits = Vec::new();
        let mut edits_capacity = 0;
        for (module, bucket) in ordered {
            budget.work(1)?;
            let value = WorkspaceEdits {
                file: copy_prepaid_text(budget, &self.modules[module].path)?,
                revision: self.revisions[module],
                edits: bucket.values,
            };
            push_owned_node(budget, &mut edits, &mut edits_capacity, value)?;
        }
        Ok(edits)
    }

    fn file_rename(
        &self,
        request: &CompilerRequest,
        index: usize,
        new_name: &str,
    ) -> Result<Option<FileRename>, RenameError> {
        let meter = request.control();
        let old_file = &self.modules[index].path;
        let file_name = format_prepaid_text(meter, format_args!("{new_name}.wzi"))?;
        let new = project::replace_file_name_with_request(
            request,
            Path::new(old_file),
            file_name.as_ref(),
        );
        let new = finish_owned(meter, file_name, new, |budget, file_name| {
            retire_text(budget, file_name)
        })?;
        let prepared = self.file_rename_to(request, index, &new);
        finish_owned(meter, new, prepared, |budget, _| {
            project::charge_path_retirement_walk(request)?;
            budget.poll()
        })
    }

    fn file_rename_to(
        &self,
        request: &CompilerRequest,
        index: usize,
        new: &Path,
    ) -> Result<Option<FileRename>, RenameError> {
        let meter = request.control();
        let old_file = &self.modules[index].path;
        let new_file = project::path_text_with_request(request, new)?;
        if text_eq(meter, old_file, &new_file)? {
            retire_owned_text(meter, new_file)?;
            return Ok(None);
        }
        let same_destination = project::same_file_with_request(request, old_file, &new_file)?;
        let mut destination_exists = false;
        for (other, module) in self.modules.iter().enumerate() {
            meter.work(1)?;
            if other != index && project::same_file_with_request(request, &module.path, &new_file)?
            {
                destination_exists = true;
                break;
            }
        }
        if !same_destination {
            meter.work(1)?;
            meter.poll()?;
            let inspected = match self.inspect_destination(request, new) {
                Ok(inspected) => inspected,
                Err(error) => {
                    retire_owned_text(meter, new_file)?;
                    return Err(error.into());
                }
            };
            match inspected {
                Ok(()) => destination_exists = true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    let message = format_prepaid_text(
                        meter,
                        format_args!(
                            "cannot inspect rename destination {}: {}",
                            new.display(),
                            wizexec::io::io_reason(&error)
                        ),
                    )?;
                    let failure = failure_owned(meter, "rename-destination-unreadable", message);
                    retire_owned_text(meter, new_file)?;
                    return Err(failure);
                }
            }
            meter.poll()?;
        }
        if destination_exists {
            let message = format_prepaid_text(
                meter,
                format_args!(
                    "cannot rename {old_file} to {new_file} because the destination exists"
                ),
            )?;
            let failure = failure_owned(meter, "rename-destination-exists", message);
            retire_owned_text(meter, new_file)?;
            return Err(failure);
        }
        Ok(Some(FileRename {
            old_file: copy_prepaid_text(meter, old_file)?,
            new_file,
            revision: self.revisions[index],
        }))
    }
}

#[cfg(not(target_family = "wasm"))]
impl Session {
    fn inspect_destination(
        &self,
        request: &CompilerRequest,
        new: &Path,
    ) -> Result<std::io::Result<()>, CompilerError> {
        match &self.confined {
            Some(confined) => confined.inspect_nofollow_with_request(request, new),
            None => Ok(std::fs::symlink_metadata(new).map(|_| ())),
        }
    }
}

#[cfg(target_family = "wasm")]
impl Session {
    #[expect(
        clippy::unused_self,
        clippy::unnecessary_wraps,
        reason = "the signature a confined session needs"
    )]
    fn inspect_destination(
        &self,
        _request: &CompilerRequest,
        new: &Path,
    ) -> Result<std::io::Result<()>, CompilerError> {
        Ok(std::fs::symlink_metadata(new).map(|_| ()))
    }
}

fn publish_rename_result<T>(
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
    match admit_aggregate_owner(budget).and_then(|()| copy_prepaid_text(budget, message)) {
        Ok(message) => RenameError::Rejected(RenameFailure { code, message }),
        Err(error) => RenameError::Compiler(error),
    }
}

fn selected_reference_sites(
    meter: &dyn Budget,
    occurrences: &[Occurrence],
    identity: Identity,
    imports: &[Identity],
    include_declaration: bool,
) -> Result<Vec<(usize, Span)>, CompilerError> {
    let mut sites = Vec::new();
    let mut capacity = 0;
    let selected = (|| -> Result<(), CompilerError> {
        for occurrence in occurrences {
            meter.work(1)?;
            let direct = occurrence.identity == identity;
            let imported = if direct || imports.is_empty() {
                false
            } else {
                meter.lookup(IDENTITY_KEY_BYTES)?;
                imports
                    .binary_search_by_key(&identity_key(occurrence.identity), |candidate| {
                        identity_key(*candidate)
                    })
                    .is_ok()
            };
            if !(direct || imported) || (direct && !include_declaration && occurrence.declaration) {
                continue;
            }
            push_slot(
                meter,
                &mut sites,
                &mut capacity,
                (occurrence.module, occurrence.span),
            )?;
        }
        if sites.len() > 1 {
            let length = u64_len(meter, sites.len())?;
            let key_bytes = length
                .checked_mul(SPAN_KEY_BYTES + MODULE_KEY_BYTES)
                .ok_or_else(|| meter.overflow_error())?;
            meter.sort(length, key_bytes)?;
            sites.sort_unstable_by_key(|(module, span)| (*module, span.start, span.end));
            sites.dedup();
        }
        meter.poll()
    })();
    match selected {
        Ok(()) => Ok(sites),
        Err(error) => finish_owned(meter, sites, Err(error), |meter, sites| {
            retire_collection(meter, sites.iter(), capacity != 0, |_, _| Ok(()))
        }),
    }
}

fn check_edit_spans(
    budget: &dyn Budget,
    file: &str,
    source_length: usize,
    edits: &[TextEdit],
    spans: &mut Vec<Span>,
    capacity: &mut u64,
) -> Result<(), RenameError> {
    for (index, edit) in edits.iter().enumerate() {
        budget.work(1)?;
        let span = edit.span;
        let fault = if span.end < span.start {
            "has a reversed byte span"
        } else if span.start as usize > source_length {
            "starts outside the source"
        } else if span.end as usize > source_length {
            "ends outside the source"
        } else {
            push_slot(budget, spans, capacity, span)?;
            continue;
        };
        let message = format_prepaid_text(
            budget,
            format_args!("rename edit {index} for `{file}` {fault}"),
        )?;
        return Err(failure_owned(budget, "invalid-rename-edits", message));
    }
    let count = u64_len(budget, spans.len())?;
    budget.sort(
        count,
        count
            .checked_mul(SPAN_KEY_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    spans.sort_by_key(|span| (span.start, span.end));
    for pair in spans.windows(2) {
        budget.work(1)?;
        let (previous, span) = (pair[0], pair[1]);
        let overlap = span.start < previous.end && previous.start < span.end
            || span.start == span.end
                && previous.start == previous.end
                && span.start == previous.start;
        if overlap {
            let message = format_prepaid_text(
                budget,
                format_args!(
                    "rename edits for `{file}` overlap at byte span {}..{}",
                    span.start, span.end
                ),
            )?;
            return Err(failure_owned(budget, "invalid-rename-edits", message));
        }
    }
    Ok(())
}

fn order_changes<'changes>(
    budget: &dyn Budget,
    changes: &'changes HashMap<Identity, String>,
    ordered: &mut Vec<(&'changes Identity, &'changes String)>,
    capacity: &mut u64,
) -> Result<(), CompilerError> {
    for (identity, new_name) in changes {
        push_slot(budget, ordered, capacity, (identity, new_name))?;
    }
    budget.sort(
        u64_len(budget, ordered.len())?,
        u64_len(budget, ordered.len())?
            .checked_mul(IDENTITY_KEY_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    ordered.sort_by_key(|(identity, _)| identity_key(**identity));
    Ok(())
}

/// A rename the program's errors leave uncertain is left out, and its name keeps its diagnostic.
fn insert_canonical(
    budget: &dyn Budget,
    unread: &Unread<'_>,
    changes: &mut HashMap<Identity, String>,
    capacity: &mut u64,
    identity: Identity,
    (name, class): (&str, NameClass),
) -> Result<(), CompilerError> {
    if !is_canonical_in(budget, name, class)?
        && let Some(canonical) = canonicalize_in(budget, name, class)?
    {
        if unread.first(budget, identity, name, &canonical)?.is_some() {
            retire_owned_text(budget, canonical)?;
        } else {
            insert_change(budget, changes, capacity, identity, canonical)?;
        }
    }
    Ok(())
}

fn failure_owned(budget: &dyn Budget, code: &'static str, message: String) -> RenameError {
    match admit_aggregate_owner(budget) {
        Ok(()) => RenameError::Rejected(RenameFailure { code, message }),
        Err(error) => RenameError::Compiler(error),
    }
}

fn select_occurrences<'values>(
    budget: &dyn Budget,
    occurrences: &'values [Occurrence],
    changes: &HashMap<Identity, String>,
) -> Result<SelectedBuckets<'values>, CompilerError> {
    let mut selected: HashMap<SelectedKey, Bucket<&Occurrence>> = HashMap::new();
    let mut selected_capacity = 0;
    for occurrence in occurrences {
        budget.work(1)?;
        budget.lookup(IDENTITY_KEY_BYTES)?;
        if changes.contains_key(&occurrence.identity) {
            let key = (
                occurrence.module,
                occurrence.span.start,
                occurrence.span.end,
            );
            ensure_bucket(
                budget,
                &mut selected,
                &mut selected_capacity,
                key,
                SPAN_KEY_BYTES,
            )?;
            budget.lookup(SPAN_KEY_BYTES)?;
            let bucket = selected
                .get_mut(&key)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            push_slot(budget, &mut bucket.values, &mut bucket.capacity, occurrence)?;
        }
    }

    let mut ordered_selected = Vec::new();
    let mut ordered_selected_capacity = 0;
    charge_collection_retirement_walk(budget, selected_capacity, selected.len())?;
    for entry in selected {
        push_slot(
            budget,
            &mut ordered_selected,
            &mut ordered_selected_capacity,
            entry,
        )?;
    }
    budget.sort(
        u64_len(budget, ordered_selected.len())?,
        u64_len(budget, ordered_selected.len())?
            .checked_mul(SPAN_KEY_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    ordered_selected.sort_by_key(|(key, _)| *key);
    Ok(SelectedBuckets::new(
        ordered_selected,
        ordered_selected_capacity,
    ))
}

fn prepare_edits(
    budget: &dyn Budget,
    selected: &mut SelectedBuckets<'_>,
    all: &[Occurrence],
    changes: &HashMap<Identity, String>,
    by_module: &mut HashMap<usize, Bucket<TextEdit>>,
    by_module_capacity: &mut u64,
) -> Result<(), RenameError> {
    while let Some(((module, start, end), bucket)) = selected.next(budget)? {
        budget.work(1)?;
        let prepared = (|| -> Result<(), RenameError> {
            let token = Span::new(start, end);
            let edit = match import_replacement(budget, &bucket.values, all, changes, token)? {
                Some((span, replacement)) => TextEdit { span, replacement },
                None => TextEdit {
                    span: token,
                    replacement: token_replacement(budget, &bucket.values, changes)?,
                },
            };
            push_module_edit(budget, by_module, by_module_capacity, module, edit)?;
            Ok(())
        })();
        finish_owned(budget, bucket, prepared, retire_selected_bucket)?;
    }
    Ok(())
}

fn sort_file_renames(budget: &dyn Budget, renames: &mut [FileRename]) -> Result<(), CompilerError> {
    let mut rename_key_bytes = 0u64;
    for rename in renames.iter() {
        budget.work(1)?;
        rename_key_bytes = rename_key_bytes
            .checked_add(u64_len(budget, rename.old_file.len())?)
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.sort(u64_len(budget, renames.len())?, rename_key_bytes)?;
    renames.sort_by(|left, right| left.old_file.cmp(&right.old_file));
    Ok(())
}

fn token_replacement(
    budget: &dyn Budget,
    occurrences: &[&Occurrence],
    changes: &HashMap<Identity, String>,
) -> Result<String, RenameError> {
    let mut has_shorthand = false;
    for occurrence in occurrences {
        budget.work(1)?;
        if occurrence.role != Role::Token {
            has_shorthand = true;
            break;
        }
    }
    let mut replacements = HashSet::new();
    let mut replacements_capacity = 0;
    let renamed_explicit = renamed_shorthand(budget, occurrences, changes, |role| {
        matches!(role, Role::ShorthandExplicit { .. })
    })?;
    let renamed_field = renamed_shorthand(budget, occurrences, changes, |role| {
        matches!(role, Role::ShorthandField { .. })
    })?;
    if let (Some(explicit), Some(field)) = (renamed_explicit, renamed_field) {
        let replacement = format_prepaid_text(budget, format_args!("{field}: {explicit}"))?;
        insert_replacement(
            budget,
            &mut replacements,
            &mut replacements_capacity,
            replacement,
        )?;
    }
    for occurrence in occurrences {
        budget.work(1)?;
        if has_shorthand && occurrence.role == Role::Token {
            continue;
        }
        if renamed_explicit.is_some() && renamed_field.is_some() {
            continue;
        }
        budget.lookup(IDENTITY_KEY_BYTES)?;
        let new_name = changes
            .get(&occurrence.identity)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let replacement = match &occurrence.role {
            Role::Token | Role::Alias { .. } | Role::ImplicitImport { .. } => {
                copy_prepaid_text(budget, new_name)?
            }
            Role::ShorthandExplicit { field } => {
                format_prepaid_text(budget, format_args!("{field}: {new_name}"))?
            }
            Role::ShorthandField { explicit } => {
                format_prepaid_text(budget, format_args!("{new_name}: {explicit}"))?
            }
        };
        insert_replacement(
            budget,
            &mut replacements,
            &mut replacements_capacity,
            replacement,
        )?;
    }
    take_replacement(budget, replacements, replacements_capacity)
}

fn push_module_edit(
    budget: &dyn Budget,
    by_module: &mut HashMap<usize, Bucket<TextEdit>>,
    capacity: &mut u64,
    module: usize,
    edit: TextEdit,
) -> Result<(), CompilerError> {
    ensure_bucket(budget, by_module, capacity, module, MODULE_KEY_BYTES)?;
    budget.lookup(MODULE_KEY_BYTES)?;
    let bucket = by_module
        .get_mut(&module)
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
    push_owned_node(budget, &mut bucket.values, &mut bucket.capacity, edit)
}

fn renamed_shorthand<'changes>(
    budget: &dyn Budget,
    occurrences: &[&Occurrence],
    changes: &'changes HashMap<Identity, String>,
    is_side: impl Fn(&Role) -> bool,
) -> Result<Option<&'changes str>, CompilerError> {
    for occurrence in occurrences {
        budget.work(1)?;
        if !is_side(&occurrence.role) {
            continue;
        }
        budget.lookup(IDENTITY_KEY_BYTES)?;
        return Ok(changes.get(&occurrence.identity).map(String::as_str));
    }
    Ok(None)
}

fn module_index(
    budget: &dyn Budget,
    session: &Session,
    id: ModuleId,
) -> Result<Option<usize>, CompilerError> {
    budget.work(1)?;
    Ok(session.index_of_module(id))
}
