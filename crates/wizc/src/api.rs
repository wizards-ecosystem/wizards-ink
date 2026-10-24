//! The compiler as a queryable service.
//!
//! Traditional compilers serve one client: a human running a batch build.
//! Wizzy assumes five (human, IDE, CI, static analyzer, and agent) and the
//! batch and persistent-tooling paths are thin frontends over the queries here
//! ([docs/design/compiler-architecture.md]). Nothing in this module derives a
//! fact of its own: it reads what the checker already knew, which is the rule
//! that keeps the CLI, the LSP, and the MCP server from drifting apart.

#[cfg(test)]
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use crate::RootDatabase;
use crate::ast::{self, ExprId};
#[doc(hidden)]
pub use crate::check::RetainedSemanticOwners;
use crate::check::traits::TraitSet;
use crate::check::types::{EnumId, FnId, ModuleId, StructId, Ty};
use crate::check::world::{ReceiverUse, TypeDef, ValueDef};
use crate::check::{
    CallTarget, CaptureSource, Checked, IndexKind, NameRes, PatRes, index_projection_in,
};
#[cfg(test)]
use crate::compiler_control::CompilerUsage;
use crate::compiler_control::materialize::{
    Budget, OwnedText, admit_aggregate_owner, finish_owned, format_owned_text,
    retire_aggregate_owner, retire_owned_text, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
pub use crate::db::ArenaCounts;
use crate::db::{AnalysisPurpose, AnalysisRole};
use crate::db::{ModuleFile, Program, QueryCounts, SourceFile, Versions};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};
use crate::span::Span;
use crate::syntax::token::TokenKind;

mod authority_transition;
mod diagnostics;
mod edit;
mod fix;
mod load;
mod positions;
mod prefix;
mod projection;
mod rename;
mod retirement;
mod sarif;
mod view;

pub use authority_transition::{
    AuthorityChange, AuthorityDelta, AuthorityTransition, CeilingChange, CeilingDelta,
    NominalAuthority, OriginDelta, PositionDelta, PublicCompatibility, TextDelta,
    TransitionDeclaration, TransitionOutcome, TransitionOverall, TransitionProfile,
    TransitionSnapshot, TransitionSource, TransitionSourcePair,
};
pub use diagnostics::workspace_diagnostics_with_request;
pub use edit::PreparedSessionEdit;
pub use fix::MachineFixSource;
pub use positions::SourcePositions;
pub use prefix::{PrefixArgument, PrefixScope, PrefixSource, PrefixTypability, PrefixVerdict};
pub use view::ProgramView;

pub use rename::{FileRename, RenameError, RenameFailure, WorkspaceChange, WorkspaceEdits};
#[doc(hidden)]
pub use retirement::RetireWithRequest;

/// One open program: its sources, and everything the checker learned.
pub struct Session {
    pub modules: Vec<ModuleData>,
    pub checked: Arc<Checked>,
    pub entry: usize,
    db: RootDatabase,
    module_files: Vec<ModuleFile>,
    indices: positions::ProgramIndices,
    versions: Versions,
    revisions: Vec<u64>,
    complete_project: bool,
    role: AnalysisRole,
}

/// Application-owned session counts exposed to retention measurements: the
/// module inputs, trait tables, database arenas and semantic owners reachable
/// from its active and spare versions. Shared payloads count per owned occurrence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct RetainedCounts {
    pub module_inputs: usize,
    pub trait_tables: usize,
    pub arenas: ArenaCounts,
    pub semantic: RetainedSemanticOwners,
}

/// Source-shaped input retained by a session's active and spare versions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct RetainedInputUsage {
    pub module_occurrences: u64,
    pub text_bytes: u64,
}

/// A point in a file, as an editor thinks of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct At {
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Serialize)]
pub struct Location {
    pub file: String,
    pub span: Span,
    pub start: At,
    pub end: At,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct FileDiagnostic {
    pub file: String,
    pub start: At,
    pub end: At,
    #[serde(flatten)]
    pub diagnostic: Diagnostic,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    Binding,
    Parameter,
    Function,
    Constant,
    Struct,
    Enum,
    Variant,
    Builtin,
    Module,
}

#[derive(Clone, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub ty: Option<String>,
    /// Whether it can be assigned: a `var`, or an `inout` parameter.
    pub assignable: bool,
    /// Authority required by the established candidate admission rule.
    pub required: Vec<String>,
    pub callable: Option<CallableFacts>,
    pub declared_at: Option<Location>,
}

/// What the compiler knows about one position.
#[derive(Clone, Serialize)]
pub struct Hover {
    pub what: String,
    pub ty: Option<String>,
    pub callable: Option<CallableFacts>,
    /// The `///` lines above whatever this is.
    pub docs: String,
    pub span: Option<Location>,
}

#[derive(Clone, Serialize)]
pub struct FnEffects {
    pub module: String,
    pub function: String,
    #[serde(rename = "pub")]
    pub is_pub: bool,
    /// Authority inferred from the current body.
    pub inferred: Vec<String>,
    /// The written authority ceiling, when the source has one.
    pub declared: Option<Vec<String>>,
    /// Derived behavior facts, separate from authority syntax.
    pub behavior: Vec<String>,
    /// Whether unresolved code makes the behavior summary incomplete.
    pub unknown: bool,
    /// Nominal authority origins with their provenance.
    pub origins: Vec<CaptureOrigin>,
    /// What its signature claims, when that is *more* than it does.
    ///
    /// A `pub` clause is a promise about what a function may ever do, so
    /// reserving headroom is deliberate and legal
    /// ([ADR-0034](../../../docs/decisions/0034-effect-versioning.md)). It is
    /// reported here rather than as a diagnostic, because it is not a mistake,
    /// but a reader still has to be able to see it.
    pub reserved: Vec<String>,
    /// Parameters this function forwards its callers' effects through.
    pub forwards: Vec<String>,
    /// Type parameters whose structural cleanup this function may run.
    pub cleanup_forwards: Vec<String>,
}

/// Checked callable facts; incomplete inference is a known lower bound.
#[derive(Clone, Serialize)]
pub struct CallableFacts {
    pub inferred: Vec<String>,
    pub declared: Option<Vec<String>>,
    pub behavior: Vec<String>,
    pub unknown: bool,
    pub origins: Vec<CaptureOrigin>,
    pub reserved: Vec<String>,
    pub forwards: Vec<String>,
    pub cleanup_forwards: Vec<String>,
    /// For a value of function type, what its type's row says a call may
    /// exercise, which depends on where the type is written; absent for a
    /// declared function, whose clause says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct CaptureOrigin {
    pub module: String,
    pub effect: String,
    pub provenance: String,
}

/// One way to fill a hole, ranked.
#[derive(Clone, Serialize)]
pub struct Fit {
    /// What to write.
    pub text: String,
    /// `exact` when it already has the type, `refine` when calling it does.
    pub kind: &'static str,
    pub ty: String,
    pub required: Vec<String>,
    pub callable: Option<CallableFacts>,
}

/// What is written into a program to ask it what belongs at a position.
const HOLE: &str = "???";

struct MemberAccess {
    receiver_start: u32,
    receiver_end: u32,
    operator: Span,
    optional: bool,
    qualifier: Option<MemberQualifier>,
}

struct MemberQualifier {
    module: Option<String>,
    module_at: u32,
    name: String,
    at: u32,
}

struct MapPlaceProjection {
    ty: Ty,
    direct: bool,
    mutable: bool,
}

/// Every struct a type mentions, outermost first.
#[cfg(test)]
fn referenced_types(ty: &Ty) -> Vec<crate::check::types::StructId> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Struct(id, args) => {
                if seen.insert(id.0) {
                    out.push(*id);
                }
                pending.extend(args.iter().rev());
            }
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => pending.push(inner),
            Ty::Map(key, value) => {
                pending.push(value);
                pending.push(key);
            }
            Ty::Tuple(items) | Ty::Enum(_, items) => {
                pending.extend(items.iter().rev());
            }
            Ty::Fn(params, ret, _) => {
                pending.push(ret);
                pending.extend(params.iter().rev());
            }
            Ty::Error
            | Ty::Never
            | Ty::Int
            | Ty::Float
            | Ty::Fixed(_)
            | Ty::Raw(_)
            | Ty::Bool
            | Ty::Str
            | Ty::Bytes
            | Ty::Param(_)
            | Ty::Var(_) => {}
        }
    }
    out
}

/// Whether a rendered type says anything.
///
/// `{error}` is the checker's sentinel for a type it could not work out, and
/// a bare `_` is a hole that nothing pinned down. Neither is an answer about
/// a position. A type with an unknown *part*, like `fn(Int) -> _`, is.
fn settled(ty: &str) -> bool {
    ty != "_" && !ty.contains("{error}")
}

/// Everything that bears on one gap in a program.
///
/// The point is *semantic* locality rather than lexical: what a reader needs
/// to fill this hole is the declaration of the type that belongs there and the
/// signatures of what could fill it, not whatever happens to be written
/// nearby. Assembling that is a compiler question, so it is a compiler query
/// ([ADR-0029](../../../docs/decisions/0029-marked-core.md); ChatLSP, OOPSLA 2024
/// measured it beating plain retrieval).
#[derive(Clone, Serialize)]
pub struct HoleContext {
    #[serde(flatten)]
    pub hole: HoleAt,
    /// The signature this hole is being written inside.
    pub enclosing: Option<Definition>,
    /// The declarations that bear on it: the expected type's own, the types
    /// that type is built from, and everything `fits` names.
    pub related: Vec<Definition>,
    /// The source revision every fact here was computed against.
    pub revision: u64,
    pub authority: AuthorityInScope,
    pub cleanup: CleanupInScope,
    pub ownership: OwnershipInScope,
    pub suspension: SuspensionAt,
}

/// Whether a position fact is complete. An unknown fact keeps what is known
/// and names the reason it stops there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FactState {
    Known,
    Unknown,
}

/// Capture provenance of the authority the enclosing function or test exercises.
#[derive(Clone, Serialize)]
pub struct AuthorityInScope {
    pub state: FactState,
    pub reason: Option<&'static str>,
    pub origins: Vec<CaptureOrigin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BindingOwnership {
    Live,
    PartiallyMoved,
    Moved,
    MaybeMoved,
    /// Borrowed through `inout`: the caller keeps ownership.
    Borrowed,
}

/// A linear binding in scope, as the linear checker holds it at the position.
#[derive(Clone, Serialize)]
pub struct OwnedBinding {
    pub name: String,
    pub ty: String,
    pub ownership: BindingOwnership,
    pub declared_at: Location,
}

#[derive(Clone, Serialize)]
pub struct OwnershipInScope {
    pub state: FactState,
    pub reason: Option<&'static str>,
    pub bindings: Vec<OwnedBinding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CleanupKind {
    /// Scope exit calls the resource's `close`.
    Close,
    /// Scope exit cleans the value's remaining linear parts.
    Structural,
    /// Moved on some paths: scope exit cleans it only where it is still owned.
    Conditional,
}

/// What scope exit must clean for one binding in scope.
#[derive(Clone, Serialize)]
pub struct CleanupObligation {
    pub name: String,
    pub ty: String,
    pub cleanup: CleanupKind,
}

#[derive(Clone, Serialize)]
pub struct CleanupInScope {
    pub state: FactState,
    pub reason: Option<&'static str>,
    pub obligations: Vec<CleanupObligation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SuspensionState {
    Admissible,
    Unknown,
}

/// Whether code written at the position may suspend.
#[derive(Clone, Serialize)]
pub struct SuspensionAt {
    pub state: SuspensionState,
    pub reason: &'static str,
}

/// One declaration, as a reader of the hole would need to see it.
#[derive(Clone, Serialize)]
pub struct Definition {
    /// `struct User`, `fn quiet`, `enum Shape`.
    pub what: String,
    /// The shape, rendered the way a signature is.
    pub signature: String,
    /// The `///` lines above it.
    pub docs: String,
    pub at: Option<Location>,
}

/// Everything the compiler can say about a `???`.
#[derive(Clone, Serialize)]
pub struct HoleAt {
    pub at: Location,
    pub expected: String,
    /// What a function written here may do: the enclosing `uses` clause.
    pub allowed_effects: Vec<String>,
    pub in_scope: Vec<Symbol>,
    /// Ranked: what already has the type first, then what would after a call.
    pub fits: Vec<Fit>,
}

impl HoleAt {
    #[doc(hidden)]
    pub fn into_fits_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<Vec<Fit>, CompilerError> {
        retirement::take_hole_fits(request, self)
    }
}

fn publish_default<T>(
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

fn publish_default_format<T>(
    request: &CompilerRequest,
    result: Result<T, crate::fmt::FormatError>,
) -> Result<T, crate::fmt::FormatError> {
    match result {
        Ok(value) => {
            request.try_publish()?;
            Ok(value)
        }
        Err(error @ crate::fmt::FormatError::Diagnostics(_)) => {
            request.try_publish()?;
            Err(error)
        }
        Err(error @ crate::fmt::FormatError::Compiler(_)) => Err(error),
    }
}

pub(crate) fn publish_unbounded<T>(
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
}

fn materialize_probe_source(
    meter: &(impl Budget + ?Sized),
    source: &str,
    at: usize,
    inserted: &str,
) -> Result<String, CompilerError> {
    let mut probed = OwnedText::default();
    probed.append(meter, &source[..at])?;
    probed.append(meter, inserted)?;
    probed.append(meter, &source[at..])?;
    Ok(probed.into_inner())
}

fn copy_temporary_text(
    meter: &(impl Budget + ?Sized),
    source: &str,
) -> Result<String, CompilerError> {
    let mut copied = OwnedText::default();
    copied.append(meter, source)?;
    Ok(copied.into_inner())
}

fn copy_temporary_source_inputs(
    meter: &(impl Budget + ?Sized),
    path: &str,
    source: &str,
) -> Result<(String, String), CompilerError> {
    let path = copy_temporary_text(meter, path)?;
    let source = copy_temporary_text(meter, source)?;
    Ok((path, source))
}

#[cfg(test)]
fn collect_probe_modules(
    request: &CompilerRequest,
    originals: &[ModuleData],
    selected: usize,
    probed: String,
    mut analyze: impl FnMut(&ModuleData, String) -> Result<ModuleData, CompilerError>,
) -> Result<Vec<ModuleData>, CompilerError> {
    project::admit_module_data_collection_owner(request)?;
    let meter = request.control();
    let mut modules = Vec::new();
    let mut capacity = 0;
    crate::compiler_control::materialize::reserve_vec(
        meter,
        &mut modules,
        &mut capacity,
        originals.len(),
    )?;
    let mut probed = Some(probed);
    for (index, module) in originals.iter().enumerate() {
        meter.work(1)?;
        let source = if index == selected {
            probed
                .take()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?
        } else {
            copy_temporary_text(meter, &module.source)?
        };
        project::admit_module_data_owner(request)?;
        let module = analyze(module, source)?;
        meter.work(1)?;
        modules.push(module);
    }
    Ok(modules)
}

impl Session {
    /// Re-checks after an edit through the persistent query database.
    pub fn edit(&mut self, file: &str, source: String) -> Result<bool, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let Some(prepared) = self.prepare_edit_with_request(&request, file, &source)? else {
            request.try_publish()?;
            return Ok(false);
        };
        request.try_publish()?;
        prepared.commit();
        Ok(true)
    }

    /// Replaces a rebuilt program while retaining per-file revision stamps.
    pub fn refresh_from(&mut self, next: Session) -> Result<(), CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_refresh_with_request(&request, next)?;
        request.try_publish()?;
        prepared.commit();
        Ok(())
    }

    /// Actual query work, including preparations that were later discarded.
    pub fn query_counts(&self) -> QueryCounts {
        self.db.query_counts()
    }

    pub fn semantic_query_counts(&self) -> crate::db::SemanticQueryCounts {
        self.db.semantic_query_counts()
    }

    pub fn inference_results_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<crate::check::InferenceResult>, CompilerError> {
        let published = self.versions.published(request.control())?;
        let inference = published
            .inference
            .as_ref()
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        inference.results(request.control())
    }

    pub fn shape_results_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<crate::check::ShapeResult>, CompilerError> {
        let published = self.versions.published(request.control())?;
        let inference = published
            .inference
            .as_ref()
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        inference.shape_results(request.control())
    }

    #[doc(hidden)]
    pub fn retained(&self) -> RetainedCounts {
        publish_unbounded(|request| self.retained_counts_with_request(request))
            .expect("a session retains published compiler roots")
    }

    #[doc(hidden)]
    pub fn retained_counts_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<RetainedCounts, CompilerError> {
        self.retained_counts_in(request.control())
    }

    fn retained_counts_in(&self, budget: &dyn Budget) -> Result<RetainedCounts, CompilerError> {
        budget.poll()?;
        budget.nodes(2)?;
        let semantic_owner =
            crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
        let result_owner = crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
        let published = self.versions.published(budget)?;
        let spare = self.versions.spare(budget)?;
        let mut semantic = semantic_owner
            .create(RetainedSemanticOwners::default)
            .into_inner();
        budget.work(2)?;
        budget.poll()?;
        if let Some(inference) = &published.inference {
            inference.retained_owners(budget, &mut semantic)?;
        }
        if let Some(inference) = spare
            .as_ref()
            .and_then(|version| version.inference.as_ref())
        {
            inference.retained_owners(budget, &mut semantic)?;
        }
        budget.work(3)?;
        budget.poll()?;
        let module_inputs = self.module_files.len();
        let trait_tables = self.checked.world().trait_table_entries();
        let arenas = self.db.arena_counts();
        budget.poll()?;
        Ok(result_owner
            .create(|| RetainedCounts {
                module_inputs,
                trait_tables,
                arenas,
                semantic,
            })
            .into_inner())
    }

    pub fn view(&self) -> ProgramView<'_> {
        ProgramView::indexed(&self.modules, &self.checked, &self.indices)
    }

    /// Which module a caller's file names. Never the prelude: it is not a
    /// file anyone has, so it is not one anyone can ask about.
    pub fn index_of(&self, file: &str) -> Result<Option<usize>, CompilerError> {
        self.view().index_of(file)
    }

    pub fn index_of_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        self.view().index_of_with_request(request, file)
    }

    pub fn source(&self, file: &str) -> Result<Option<&str>, CompilerError> {
        self.view().source(file)
    }

    pub fn source_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<&str>, CompilerError> {
        self.view().source_with_request(request, file)
    }

    pub fn local_imports(&self, file: &str) -> Result<Option<Vec<String>>, CompilerError> {
        publish_default(|request| self.local_imports_with_request(request, file))
    }

    pub fn local_imports_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        request.poll()?;
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        request.work(1)?;
        Ok(Some(project::local_imports(
            request,
            self.modules[index].ast(),
        )?))
    }

    /// The imports an edit would name, without changing this coherent revision.
    pub fn local_imports_after_edit(
        &self,
        file: &str,
        source: String,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        publish_default(|request| {
            self.local_imports_after_edit_with_request(request, file, &source)
        })
    }

    pub fn local_imports_after_edit_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        source: &str,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        request.poll()?;
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let meter = request.control();
        meter.work(1)?;
        if text_eq(meter, &self.modules[index].source, source)? {
            return self.local_imports_with_request(request, file);
        }
        let db = RootDatabase::default();
        db.with_database(|database| {
            let published = &self.modules[index];
            let module_file =
                ModuleFile::new(request, database, &published.path, source, &published.name)?;
            meter.nodes(1)?;
            let role = AnalysisRole {
                root: request.copy_shared_text(&self.role.root)?,
                purpose: AnalysisPurpose::ImportDiscovery,
            };
            let module = request.analyze_in(database, module_file, &role)?;
            Ok(Some(project::local_imports(request, module.ast())?))
        })
    }

    /// The revision of a source in this coherent session snapshot.
    pub fn revision(&self, file: &str) -> Result<Option<u64>, CompilerError> {
        Ok(self.index_of(file)?.map(|index| self.revisions[index]))
    }

    pub fn revision_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<u64>, CompilerError> {
        Ok(self
            .index_of_with_request(request, file)?
            .map(|index| self.revisions[index]))
    }

    /// Which of this program's modules an id belongs to.
    pub fn index_of_module(&self, module: crate::check::types::ModuleId) -> Option<usize> {
        let index = (module.0 as usize).checked_sub(crate::check::world::STD_MODULES)?;
        (index < self.modules.len()).then_some(index)
    }

    /// Where a span is, for a caller that already knows the module.
    pub fn location_of(&self, index: usize, span: Span) -> Result<Location, CompilerError> {
        publish_unbounded(|request| self.location_of_with_request(request, index, span))
    }

    pub fn location_of_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
        span: Span,
    ) -> Result<Location, CompilerError> {
        projection::Projection::run(self, request, |projection| projection.locate(index, span))
    }

    /// The source a span covers, on one line: a place is best named by the
    /// way it was written.
    pub fn text_of(&self, index: usize, span: Span) -> Result<String, CompilerError> {
        publish_unbounded(|request| self.text_of_with_request(request, index, span))
    }

    pub fn text_of_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
        span: Span,
    ) -> Result<String, CompilerError> {
        let meter = request.control();
        meter.work(1)?;
        let source = self
            .modules
            .get(index)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?
            .source
            .as_str();
        let start = usize::try_from(span.start)
            .map_err(|_| meter.stop_error(CompilerError::Invalidated))?;
        let end =
            usize::try_from(span.end).map_err(|_| meter.stop_error(CompilerError::Invalidated))?;
        let Some(text) = source.get(start..end) else {
            meter.poll()?;
            return Ok(String::new());
        };
        meter.work(u64_len(meter, text.len())?)?;
        let mut shown = OwnedText::default();
        for (index, word) in text.split_whitespace().enumerate() {
            meter.work(1)?;
            if index != 0 {
                shown.append(meter, " ")?;
            }
            shown.append(meter, word)?;
        }
        meter.poll()?;
        Ok(shown.into_inner())
    }

    // ---- diagnostics ----

    /// Syntax and semantic diagnostics in module and source order.
    pub fn diagnostics(&self) -> Result<Vec<FileDiagnostic>, CompilerError> {
        self.view().diagnostics()
    }

    pub fn diagnostics_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<FileDiagnostic>, CompilerError> {
        self.view().diagnostics_with_request(request)
    }

    // ---- positions ----

    /// A line and column as a person counts them, turned into the byte
    /// offset everything here uses.
    ///
    /// Characters, to match what [At] reports; `offset_of_utf16` is the twin
    /// for editors, which count in UTF-16 code units.
    pub fn offset_of(
        &self,
        file: &str,
        line: u32,
        column: u32,
    ) -> Result<Option<u32>, CompilerError> {
        publish_unbounded(|request| {
            let Some(positions) = self.view().positions_with_request(request, file)? else {
                return Ok(None);
            };
            let result = positions.scalar_offset(line, column);
            positions.retire_with_request(request)?;
            result
        })
    }

    /// An editor's column, in the UTF-16 code units LSP counts, turned into
    /// the byte offset everything here uses.
    pub fn offset_of_utf16(
        &self,
        file: &str,
        line: u32,
        column: u32,
    ) -> Result<Option<u32>, CompilerError> {
        publish_unbounded(|request| {
            let Some(positions) = self.view().positions_with_request(request, file)? else {
                return Ok(None);
            };
            let result = positions.utf16_offset(line, column);
            positions.retire_with_request(request)?;
            result
        })
    }

    /// The reverse of [Session::offset_of]: a byte offset as a person would
    /// point at it.
    pub fn at(&self, file: &str, offset: u32) -> Result<Option<At>, CompilerError> {
        publish_unbounded(|request| {
            let Some(positions) = self.view().positions_with_request(request, file)? else {
                return Ok(None);
            };
            let result = positions.scalar_at(offset);
            positions.retire_with_request(request)?;
            result
        })
    }

    /// The reverse: a byte offset as an editor would point at it.
    pub fn at_utf16(&self, file: &str, offset: u32) -> Result<Option<At>, CompilerError> {
        self.view().at_utf16(file, offset)
    }

    // ---- the queries ----

    /// The type of the expression at a position: what a hover shows, and what
    /// an agent asks before writing the next token.
    pub fn type_at(&self, file: &str, offset: u32) -> Result<Option<String>, CompilerError> {
        publish_unbounded(|request| self.type_at_with_request(request, file, offset))
    }

    /// The type this position has to produce.
    ///
    /// The question is what a value *written here* would have to be, which is
    /// what a `???` written here would be, so that is what is asked, and the
    /// compiler already answers it. One mechanism: the cursor is a hole.
    /// Where a hole does not parse, the type of what is already here is the
    /// next best answer, and bidirectional checking makes it the same one.
    pub fn expected_type(&self, file: &str, offset: u32) -> Result<Option<String>, CompilerError> {
        publish_default(|request| self.expected_type_with_request(request, file, offset))
    }

    pub fn expected_type_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<String>, CompilerError> {
        Ok(match self.hole_at_with_request(request, file, offset)? {
            Some(hole) => Some(retirement::take_hole_expected(request, hole)?),
            None => self.type_at_with_request(request, file, offset)?,
        })
    }

    /// Whether a value written here would be a value of its own.
    ///
    /// In the middle of an expression, that expression already *is* what is
    /// here, and asking again costs a whole re-check for an answer the tree
    /// already has. A value of its own goes at an expression's very start, in
    /// the gaps a block leaves between its statements, or outside every
    /// expression, and a half-written statement leaves exactly such a gap.
    fn value_position_with_request(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        offset: u32,
    ) -> Result<bool, CompilerError> {
        let module = &self.modules[index].lowered.module;
        Ok(match projection.expr_at(index, offset)? {
            Some(expr) => {
                module.expr(expr).span.start == offset
                    || matches!(module.expr(expr).kind, ast::ExprKind::Block(_))
            }
            None => true,
        })
    }

    /// Every file the program is made of. Not the prelude: it is nobody's to
    /// open, edit, or see listed.
    pub fn files(&self) -> Result<Vec<String>, CompilerError> {
        publish_unbounded(|request| self.files_with_request(request))
    }

    pub fn files_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<String>, CompilerError> {
        self.view().files_with_request(request)
    }

    /// What a `???` written at this position would be: type, effects, and
    /// what would fill it, without the `???` having to be written.
    pub fn hole_at(&self, file: &str, offset: u32) -> Result<Option<HoleAt>, CompilerError> {
        publish_default(|request| self.hole_at_with_request(request, file, offset))
    }

    pub fn hole_at_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<HoleAt>, CompilerError> {
        let found = self.probe(request, file, offset, |probe, file, at| {
            let Some((hole, ty)) = probe.written_hole_with_request(request, file, at)? else {
                return Ok(None);
            };
            projection::retire_ty(request.control(), &ty)?;
            Ok(Some(hole))
        })?;
        if let Some(found) = found {
            request.control().charge_work(
                u64::try_from(found.expected.len())
                    .map_err(|_| request.control().stop_error(CompilerError::Invalidated))?,
            )?;
            if settled(&found.expected) {
                return Ok(Some(found));
            }
            found.retire_with_request(request)?;
        }
        request.poll()?;
        Ok(None)
    }

    /// Writes `???` at a position and asks the resulting program the question.
    ///
    /// The answer is assembled inside the probe session, because a probed
    /// hole's type names that session's declarations.
    fn probe<T>(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        ask: impl Fn(&ProgramView<'_>, &str, u32) -> Result<Option<T>, CompilerError>,
    ) -> Result<Option<T>, CompilerError> {
        request.poll()?;
        projection::Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            if !self.value_position_with_request(projection, index, offset)? {
                return Ok(None);
            }
            self.with_inserted(request, file, offset, HOLE, |probe, file, at| {
                ask(probe, file, at + 1)
            })
        })
    }

    fn with_inserted<T>(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        inserted: &str,
        ask: impl Fn(&ProgramView<'_>, &str, u32) -> Result<Option<T>, CompilerError>,
    ) -> Result<Option<T>, CompilerError> {
        request.poll()?;
        projection::Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            let source = &self.modules[index].source;
            let at = offset as usize;
            if at > source.len() || !source.is_char_boundary(at) {
                return Ok(None);
            }
            let meter = request.control();
            let probed = materialize_probe_source(meter, source, at, inserted)?;
            let role = self.speculation_role_with_request(request, index, offset, inserted)?;
            let mut probed = Some(probed);
            self.with_candidate(
                request,
                &role,
                self.entry,
                |candidate, module| {
                    if candidate != index {
                        return Ok(None);
                    }
                    Ok(Some((
                        copy_temporary_text(meter, &module.name)?,
                        copy_temporary_text(meter, &module.path)?,
                        probed
                            .take()
                            .ok_or_else(|| request.fail(CompilerError::Invalidated))?,
                    )))
                },
                |view| ask(&view, file, offset),
            )
        })
    }

    fn speculation_role_with_request(
        &self,
        request: &CompilerRequest,
        index: usize,
        offset: u32,
        inserted: &str,
    ) -> Result<AnalysisRole, CompilerError> {
        let meter = request.control();
        let file = project::file_key_with_budget(meter, &self.modules[index].path)?;
        let selection = format_owned_text(
            meter,
            format_args!(
                "{}:{file}:{offset}:{}:{inserted}",
                file.len(),
                inserted.len()
            ),
        )?;
        retire_owned_text(meter, file)?;
        meter.work(u64::try_from(selection.len()).map_err(|_| meter.overflow_error())?)?;
        meter.nodes(1)?;
        let shared_selection = request.copy_shared_text(&selection)?;
        retire_owned_text(meter, selection)?;
        meter.work(1)?;
        let role = AnalysisRole {
            root: request.copy_shared_text(&self.role.root)?,
            purpose: AnalysisPurpose::Speculation {
                selection: shared_selection,
            },
        };
        meter.poll()?;
        Ok(role)
    }

    /// What a function written here is allowed to do: the enclosing function's
    /// `uses` clause, which the checker holds it to exactly.
    pub fn allowed_effects(
        &self,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        publish_unbounded(|request| self.allowed_effects_with_request(request, file, offset))
    }

    /// Everything nameable at a position: the bindings whose scope covers it,
    /// then what the module and the prelude offer.
    pub fn symbols(&self, file: &str, offset: u32) -> Result<Vec<Symbol>, CompilerError> {
        publish_unbounded(|request| self.symbols_with_request(request, file, offset))
    }

    /// What can follow a member or path access here: public module items,
    /// accessible fields or variants, and legal receiver-callable functions.
    ///
    /// There are no methods in Wizzy (`x.f(y)` *is* `f(x, y)`) so this is
    /// not a separate namespace to maintain. Qualifiers, receiver modes,
    /// bounds, and UFCS candidates use the checker's laws one token early.
    pub fn members(&self, file: &str, offset: u32) -> Result<Vec<Symbol>, CompilerError> {
        publish_default(|request| self.members_with_request(request, file, offset))
    }

    pub fn members_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Vec<Symbol>, CompilerError> {
        Ok(self
            .member_context_with_request(request, file, offset)?
            .unwrap_or_default())
    }

    /// A member position and its legal candidates, including an empty set.
    pub fn member_context(
        &self,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        publish_default(|request| self.member_context_with_request(request, file, offset))
    }

    pub fn member_context_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        self.member_context_inner(request, file, offset, true)
    }

    fn member_context_inner(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        allow_probe: bool,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let role = self.speculation_role_with_request(request, index, offset, "member-access")?;
        self.view()
            .member_context_in(request, file, offset, &self.db, &role, || {
                if allow_probe {
                    self.probe_member_context(request, file, offset, &role)
                } else {
                    Ok(None)
                }
            })
    }

    fn probe_member_context(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        role: &AnalysisRole,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        self.with_inserted(request, file, offset, "member_probe", |probe, file, at| {
            probe.member_context_in(request, file, at, &self.db, role, || Ok(None))
        })
    }

    /// Where the name under a position was written.
    pub fn definition(&self, file: &str, offset: u32) -> Result<Option<Location>, CompilerError> {
        publish_unbounded(|request| self.definition_with_request(request, file, offset))
    }

    pub fn hover(&self, file: &str, offset: u32) -> Result<Option<Hover>, CompilerError> {
        publish_unbounded(|request| self.hover_with_request(request, file, offset))
    }

    /// Every `???` in the program, with what belongs there.
    pub fn holes(&self) -> Result<Vec<HoleAt>, CompilerError> {
        publish_unbounded(|request| self.holes_with_request(request))
    }

    /// The hole at a position, if the cursor is on one.
    /// The hole at this position, whether or not one is written there.
    pub fn fits(&self, file: &str, offset: u32) -> Result<Option<HoleAt>, CompilerError> {
        publish_default(|request| self.fits_with_request(request, file, offset))
    }

    pub fn fits_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<HoleAt>, CompilerError> {
        request.poll()?;
        match self.written_hole_with_request(request, file, offset)? {
            Some((hole, ty)) => {
                projection::retire_ty(request.control(), &ty)?;
                Ok(Some(hole))
            }
            None => self.hole_at_with_request(request, file, offset),
        }
    }

    /// What a `???` at this position needs to be filled: types, scope, and
    /// the declarations that bear on it.
    pub fn context_for(
        &self,
        file: &str,
        offset: u32,
    ) -> Result<Option<HoleContext>, CompilerError> {
        publish_default(|request| self.context_for_with_request(request, file, offset))
    }

    pub fn context_for_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<HoleContext>, CompilerError> {
        request.poll()?;
        let Some(revision) = self.revision_with_request(request, file)? else {
            return Ok(None);
        };
        match self.written_context_with_request(request, file, offset, revision)? {
            Some(context) => Ok(Some(context)),
            None => self.probe(request, file, offset, |probe, file, offset| {
                probe.written_context_with_request(request, file, offset, revision)
            }),
        }
    }

    /// What every function in the program can do.
    pub fn effects(&self) -> Result<Vec<FnEffects>, CompilerError> {
        publish_unbounded(|request| self.effects_with_request(request))
    }

    /// The canonical formatting of a file, or the diagnostic that stopped it.
    pub fn format(&self, file: &str) -> Result<Option<String>, crate::fmt::FormatError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        publish_default_format(&request, self.format_with_request(&request, file))
    }

    pub fn format_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<String>, crate::fmt::FormatError> {
        request.poll()?;
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let db = RootDatabase::default();
        crate::fmt::format_file_with_request(
            request,
            &db,
            &self.modules[index].path,
            &self.modules[index].source,
        )
        .map(Some)
    }
}

impl ProgramView<'_> {
    fn member_context_in(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        db: &RootDatabase,
        role: &AnalysisRole,
        fallback: impl Fn() -> Result<Option<Vec<Symbol>>, CompilerError>,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        request.poll()?;
        projection::Projection::run_view(*self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            let source = &self.modules[index].source;
            let Some(head) = source.get(..offset as usize) else {
                return Ok(None);
            };
            (|| {
                let (path, input_head) = copy_temporary_source_inputs(
                    request.control(),
                    &self.modules[index].path,
                    head,
                )?;
                let lexed = db.with_database(|database| {
                    let input = SourceFile::new(request, database, path, input_head)?;
                    request.lex_in(database, input, role)
                })?;
                let Some(access) = member_access_with_request(request, head, &lexed)? else {
                    return Ok(None);
                };
                let result = (|| {
                    let tables = &self.checked.module_tables[index];
                    let mut out = Vec::new();
                    let mut out_capacity = 0;
                    let mut enum_qualifier = false;
                    if !access.optional
                        && let Some(qualifier) = &access.qualifier
                        && let Some(target) =
                            self.member_module_qualifier(projection, index, qualifier)?
                    {
                        return Ok(Some(projection.module_members(
                            target,
                            self.type_position(projection, index, access.operator.start)?,
                        )?));
                    }
                    if !access.optional
                        && let Some(qualifier) = &access.qualifier
                        && let Some(enm) =
                            self.member_enum_qualifier(projection, index, qualifier)?
                    {
                        enum_qualifier = true;
                        let info = self.checked.world.enum_info(enm);
                        for (variant, (name, _)) in info.variants.iter().enumerate() {
                            request.control().charge_work(1)?;
                            let variant = u32::try_from(variant).map_err(|_| {
                                request.control().stop_error(CompilerError::Invalidated)
                            })?;
                            let symbol = projection.variant_symbol(name, enm, variant)?;
                            projection::append_symbol(
                                request,
                                &mut out,
                                &mut out_capacity,
                                symbol,
                            )?;
                        }
                    }
                    if let Some(qualifier) = access.qualifier.as_ref()
                        && projection.append_qualifier_candidates(
                            index,
                            qualifier,
                            offset,
                            &mut out,
                            &mut out_capacity,
                        )?
                    {
                        return projection::finish_qualifier_members(request, out).map(Some);
                    }
                    if enum_qualifier {
                        return projection::sort_member_names(request, out).map(Some);
                    }
                    let receiver = self.member_receiver(projection, index, &access)?;
                    let Some(receiver) = receiver else {
                        if out.is_empty() {
                            return fallback();
                        }
                        return projection::sort_member_names(request, out).map(Some);
                    };
                    let map_place = if access.optional {
                        None
                    } else {
                        projection.map_place_projection_type(index, receiver)?
                    };
                    let meter = request.control();
                    meter.lookup(4)?;
                    let direct_ty = tables
                        .expr_tys
                        .get(&receiver)
                        .map(|ty| projection.copy_ty(ty))
                        .transpose()?;
                    let inferred_ty = match direct_ty {
                        Some(ty) => Some(ty),
                        None => projection
                            .place_projection_type(index, receiver)?
                            .map(|(ty, _)| ty),
                    };
                    let mut ty = match inferred_ty {
                        Some(ty) => ty,
                        None => match &map_place {
                            Some(place) if place.direct => projection.option_ty(&place.ty)?,
                            Some(place) => projection.copy_ty(&place.ty)?,
                            None => {
                                return fallback();
                            }
                        },
                    };
                    if access.optional {
                        let Ty::Enum(id, args) = &ty else {
                            projection::retire_ty(meter, &ty)?;
                            return Ok(Some(Vec::new()));
                        };
                        if *id != self.checked.world.option || args.len() != 1 {
                            projection::retire_ty(meter, &ty)?;
                            return Ok(Some(Vec::new()));
                        }
                        let unwrapped = projection.copy_ty(&args[0])?;
                        projection::retire_ty(meter, &ty)?;
                        ty = unwrapped;
                    }
                    let place_only = map_place.as_ref().is_some_and(|place| !place.direct);
                    if map_place
                        .as_ref()
                        .is_some_and(|place| !place.direct && !place.mutable)
                    {
                        projection::retire_ty(meter, &ty)?;
                        if let Some(place) = map_place {
                            projection.retire_map_place_projection(place)?;
                        }
                        return Ok(Some(out));
                    }
                    if place_only {
                        let place = map_place
                            .as_ref()
                            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                        let replacement = projection.copy_ty(&place.ty)?;
                        projection::retire_ty(meter, &ty)?;
                        ty = replacement;
                    }
                    projection.append_fields(module_id(index), &ty, &mut out, &mut out_capacity)?;
                    let receiver_use = if place_only {
                        ReceiverUse::Inout
                    } else if access.optional || map_place.is_some() {
                        ReceiverUse::Read
                    } else if self.mutable_place(projection, index, receiver)? {
                        ReceiverUse::Any
                    } else {
                        ReceiverUse::Read
                    };
                    let caller_bounds = match projection.fn_at(index, offset)? {
                        Some(id) => {
                            request.work(1)?;
                            self.checked.world.fn_info(id).bounds.as_slice()
                        }
                        None => &[],
                    };
                    projection.append_ufcs_candidates(
                        module_id(index),
                        projection::DotReceiver {
                            ty: &ty,
                            usage: receiver_use,
                        },
                        caller_bounds,
                        &mut out,
                        &mut out_capacity,
                    )?;
                    if let Some(place) = map_place
                        .as_ref()
                        .filter(|place| place.direct && place.mutable)
                    {
                        projection.append_fields(
                            module_id(index),
                            &place.ty,
                            &mut out,
                            &mut out_capacity,
                        )?;
                        projection.append_ufcs_candidates(
                            module_id(index),
                            projection::DotReceiver {
                                ty: &place.ty,
                                usage: ReceiverUse::Inout,
                            },
                            caller_bounds,
                            &mut out,
                            &mut out_capacity,
                        )?;
                    }
                    projection::retire_ty(meter, &ty)?;
                    if let Some(place) = map_place {
                        projection.retire_map_place_projection(place)?;
                    }
                    projection::finish_members(request, out).map(Some)
                })();
                finish_member_access(request.control(), access, result)
            })()
        })
    }

    fn member_enum_qualifier(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Option<EnumId>, CompilerError> {
        let meter = projection.meter();
        let current = module_id(index);
        let id = match &qualifier.module {
            None => {
                if projection.visible_binding(index, &qualifier.name, qualifier.at)? {
                    return Ok(None);
                }
                let info = self.checked.world.module(current);
                meter.lookup(
                    u64::try_from(qualifier.name.len()).map_err(|_| meter.overflow_error())?,
                )?;
                let definition = match info.types.get(&qualifier.name).copied() {
                    Some(definition) => Some(definition),
                    None => {
                        meter.lookup(
                            u64::try_from(qualifier.name.len())
                                .map_err(|_| meter.overflow_error())?,
                        )?;
                        if info.values.contains_key(&qualifier.name) {
                            return Ok(None);
                        }
                        meter.lookup(
                            u64::try_from(qualifier.name.len())
                                .map_err(|_| meter.overflow_error())?,
                        )?;
                        if info.imports.contains_key(&qualifier.name) {
                            return Ok(None);
                        }
                        let mut found = None;
                        for (enum_index, info) in self
                            .checked
                            .world
                            .enums
                            .iter()
                            .take(crate::check::world::PRELUDE_ENUMS)
                            .enumerate()
                        {
                            meter.work(1)?;
                            if info.module == ModuleId(0)
                                && text_eq(meter, &info.name, &qualifier.name)?
                            {
                                let enum_index = u32::try_from(enum_index)
                                    .map_err(|_| meter.overflow_error())?;
                                found = Some(TypeDef::Enum(EnumId(enum_index)));
                                break;
                            }
                        }
                        found
                    }
                };
                match definition {
                    Some(TypeDef::Enum(id)) => id,
                    Some(TypeDef::Struct(_)) | None => return Ok(None),
                }
            }
            Some(alias) => {
                let info = self.checked.world.module(current);
                if projection.visible_binding(index, alias, qualifier.module_at)? {
                    return Ok(None);
                }
                meter.lookup(u64::try_from(alias.len()).map_err(|_| meter.overflow_error())?)?;
                if info.values.contains_key(alias) {
                    return Ok(None);
                }
                meter.lookup(u64::try_from(alias.len()).map_err(|_| meter.overflow_error())?)?;
                let Some(target) = info.imports.get(alias).copied() else {
                    return Ok(None);
                };
                let target_info = self.checked.world.module(target);
                meter.lookup(
                    u64::try_from(qualifier.name.len()).map_err(|_| meter.overflow_error())?,
                )?;
                match target_info.types.get(&qualifier.name).copied() {
                    Some(TypeDef::Enum(id))
                        if self.checked.world.enum_info(id).module == target =>
                    {
                        id
                    }
                    _ => return Ok(None),
                }
            }
        };
        let info = self.checked.world.enum_info(id);
        meter.poll()?;
        Ok((info.module == current || info.is_pub && !info.is_opaque).then_some(id))
    }

    fn member_module_qualifier(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Option<ModuleId>, CompilerError> {
        if qualifier.module.is_some()
            || projection.visible_binding(index, &qualifier.name, qualifier.at)?
        {
            return Ok(None);
        }
        let meter = projection.meter();
        let current = self.checked.world.module(module_id(index));
        meter.lookup(u64::try_from(qualifier.name.len()).map_err(|_| meter.overflow_error())?)?;
        if current.values.contains_key(&qualifier.name) {
            return Ok(None);
        }
        meter.lookup(u64::try_from(qualifier.name.len()).map_err(|_| meter.overflow_error())?)?;
        let found = current.imports.get(&qualifier.name).copied();
        meter.poll()?;
        Ok(found)
    }

    fn type_position(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        at: u32,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        for ty in &module.types {
            meter.work(1)?;
            if ty.span.start <= at && at <= ty.span.end {
                return Ok(true);
            }
        }
        for pat in &module.pats {
            meter.work(1)?;
            if pat.span.start <= at && at <= pat.span.end {
                return Ok(true);
            }
        }
        meter.poll()?;
        Ok(false)
    }

    fn member_receiver(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        access: &MemberAccess,
    ) -> Result<Option<ExprId>, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        for expr in &module.exprs {
            meter.work(1)?;
            if let ast::ExprKind::MethodCall {
                base,
                access_span: Some(span),
                ..
            } = &expr.kind
                && *span == access.operator
            {
                return Ok(Some(*base));
            }
        }

        let data = &self.modules[index];
        let tree = &data.parsed.tree;
        let operator_kind = if access.optional {
            TokenKind::QuestionDot
        } else {
            TokenKind::Dot
        };
        let mut field = None;
        let mut field_width = u32::MAX;
        for (node_index, node) in tree.nodes.iter().enumerate() {
            meter.work(1)?;
            if node.kind != crate::syntax::kind::NodeKind::FieldExpr {
                continue;
            }
            let mut matched = false;
            for child in &node.children {
                meter.work(1)?;
                let crate::syntax::tree::Child::Token(token) = child else {
                    continue;
                };
                let Some(token) = data.lexed.tokens.get(*token as usize) else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                if crate::syntax::tree::is_trivia(token.kind) {
                    continue;
                }
                if token.kind == operator_kind {
                    matched = token.span == access.operator;
                    break;
                }
            }
            if !matched {
                continue;
            }
            let width = node.span.end.saturating_sub(node.span.start);
            if width < field_width {
                let node_index = u32::try_from(node_index).map_err(|_| meter.overflow_error())?;
                field = Some(crate::syntax::tree::NodeId(node_index));
                field_width = width;
            }
        }
        let mut base = None;
        let mut base_end = 0;
        if let Some(field) = field {
            for child in &tree.node(field).children {
                meter.work(1)?;
                let crate::syntax::tree::Child::Node(child) = child else {
                    continue;
                };
                let span = tree.node(*child).span;
                if span.end <= access.operator.start && (base.is_none() || span.end >= base_end) {
                    base = Some(*child);
                    base_end = span.end;
                }
            }
        }
        let base_span = base.map(|base| tree.node(base).span);
        if let Some(base_span) = base_span {
            let mut best = None;
            let mut best_width = 0;
            for (expr_index, expr) in module.exprs.iter().enumerate() {
                meter.work(1)?;
                if base_span.start <= expr.span.start
                    && expr.span.end <= base_span.end
                    && expr.span.end > expr.span.start
                {
                    let width = expr.span.end - expr.span.start;
                    if width >= best_width {
                        let expr_index =
                            u32::try_from(expr_index).map_err(|_| meter.overflow_error())?;
                        best = Some(ExprId(expr_index));
                        best_width = width;
                    }
                }
            }
            if best.is_some() {
                return Ok(best);
            }
        }

        let mut exact = None;
        let mut exact_width = 0;
        for (expr_index, expr) in module.exprs.iter().enumerate() {
            meter.work(1)?;
            if expr.span.end == access.receiver_end
                && expr.span.end > expr.span.start
                && !matches!(expr.kind, ast::ExprKind::Missing(_))
            {
                let width = expr.span.end - expr.span.start;
                if width >= exact_width {
                    let expr_index =
                        u32::try_from(expr_index).map_err(|_| meter.overflow_error())?;
                    exact = Some(ExprId(expr_index));
                    exact_width = width;
                }
            }
        }
        if exact.is_some() {
            return Ok(exact);
        }
        if let Some(expr) = projection.expr_at(index, access.receiver_start)? {
            meter.work(1)?;
            if !matches!(module.expr(expr).kind, ast::ExprKind::Missing(_)) {
                return Ok(Some(expr));
            }
        }
        if let Some(expr) = projection.first_non_missing_widening(index, access.receiver_start)? {
            return Ok(Some(expr));
        }
        meter.poll()?;
        Ok(None)
    }

    fn mutable_place(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        mut expr: ExprId,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        loop {
            meter.work(1)?;
            match &module.expr(expr).kind {
                ast::ExprKind::Name(name) => {
                    let at = module.expr(expr).span.start;
                    meter.lookup(4)?;
                    let result = match tables.name_res.get(&expr) {
                        Some(NameRes::Local(_)) => {
                            self.binding_assignable(projection, index, name, at)?
                        }
                        Some(NameRes::Capture(capture)) => {
                            self.mutable_capture(projection, index, name, at, *capture)?
                        }
                        None => {
                            let mut enclosed = false;
                            for closure in tables.closures.keys() {
                                meter.work(1)?;
                                let span = module.expr(*closure).span;
                                if span.start <= at && at <= span.end {
                                    enclosed = true;
                                    break;
                                }
                            }
                            if enclosed {
                                false
                            } else {
                                self.binding_assignable(projection, index, name, at)?
                            }
                        }
                        _ => false,
                    };
                    meter.poll()?;
                    return Ok(result);
                }
                ast::ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ast::ExprKind::Index { base, .. } => expr = *base,
                _ => return Ok(false),
            }
        }
    }

    fn binding_assignable(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        name: &str,
        at: u32,
    ) -> Result<bool, CompilerError> {
        Ok(self
            .binding_at(projection, index, name, at)?
            .is_some_and(|binding| binding.assignable))
    }

    fn binding_at(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        name: &str,
        at: u32,
    ) -> Result<Option<&crate::check::Binding>, CompilerError> {
        let meter = projection.meter();
        let mut found = None;
        let mut width = u32::MAX;
        for binding in &self.checked.module_tables[index].bindings {
            meter.work(1)?;
            if text_eq(meter, &binding.name, name)?
                && binding.visible_from <= at
                && binding.over.start <= at
                && at <= binding.over.end
            {
                let candidate = binding.over.end - binding.over.start;
                if candidate < width {
                    found = Some(binding);
                    width = candidate;
                }
            }
        }
        meter.poll()?;
        Ok(found)
    }

    fn mutable_capture(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        name: &str,
        at: u32,
        capture: u32,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let mut closures = Vec::new();
        let mut closures_capacity = 0;
        let result = (|| {
            for closure in tables.closures.keys().copied() {
                meter.work(1)?;
                let span = module.expr(closure).span;
                if span.start <= at && at <= span.end {
                    projection::push_slot(meter, &mut closures, &mut closures_capacity, closure)?;
                }
            }
            let closure_count =
                u64::try_from(closures.len()).map_err(|_| meter.overflow_error())?;
            meter.sort(
                closure_count,
                closure_count
                    .checked_mul(4)
                    .ok_or_else(|| meter.overflow_error())?,
            )?;
            closures.sort_by_key(|closure| {
                let span = module.expr(*closure).span;
                span.end.saturating_sub(span.start)
            });

            let mut source = CaptureSource::Capture(capture);
            for closure in &closures {
                meter.work(1)?;
                let CaptureSource::Capture(capture) = source else {
                    break;
                };
                meter.lookup(4)?;
                let Some(info) = tables.closures.get(closure) else {
                    return Ok(false);
                };
                if info.escaping {
                    return Ok(false);
                }
                meter.work(1)?;
                let Some(next) = info.captures.get(capture as usize) else {
                    return Ok(false);
                };
                source = *next;
            }
            let result = matches!(source, CaptureSource::Local(_))
                && self.binding_assignable(projection, index, name, at)?;
            meter.poll()?;
            Ok(result)
        })();
        projection::finish_scalar_buffer(meter, closures, closures_capacity, result)
    }

    fn module_index(&self, id: crate::check::types::ModuleId) -> Option<usize> {
        let index = id.0 as usize;
        index
            .checked_sub(crate::check::world::STD_MODULES)
            .filter(|i| *i < self.modules.len())
    }
}
/// Where a user module sits in the world's numbering: the std modules come
/// first, so a source file's index is offset past them.
fn module_id(index: usize) -> crate::check::types::ModuleId {
    crate::check::types::ModuleId((index + crate::check::world::STD_MODULES) as u32)
}

fn member_access_with_request(
    request: &CompilerRequest,
    head: &str,
    lexed: &crate::syntax::lexer::Lexed,
) -> Result<Option<MemberAccess>, CompilerError> {
    let meter = request.control();
    let mut index = lexed.tokens.len();
    let mut trailing_trivia = false;
    let mut newline_after = false;
    while index > 0 {
        meter.work(1)?;
        match lexed.tokens[index - 1].kind {
            TokenKind::Eof | TokenKind::StringRejected | TokenKind::HoleRejected => index -= 1,
            TokenKind::Newline => {
                trailing_trivia = true;
                newline_after = true;
                index -= 1;
            }
            TokenKind::Whitespace => {
                trailing_trivia = true;
                index -= 1;
            }
            TokenKind::Comment | TokenKind::DocComment => {
                if !newline_after {
                    return Ok(None);
                }
                trailing_trivia = true;
                index -= 1;
            }
            _ => break,
        }
    }
    if !trailing_trivia && index > 0 && lexed.tokens[index - 1].kind == TokenKind::Ident {
        index -= 1;
        while index > 0 && member_trivia(lexed.tokens[index - 1].kind) {
            meter.work(1)?;
            index -= 1;
        }
    }
    let Some(operator_index) = index.checked_sub(1) else {
        return Ok(None);
    };
    meter.work(1)?;
    let Some(operator) = lexed.tokens.get(operator_index) else {
        return Ok(None);
    };
    let optional = match operator.kind {
        TokenKind::Dot => false,
        TokenKind::QuestionDot => true,
        _ => return Ok(None),
    };
    index -= 1;
    while index > 0 && member_trivia(lexed.tokens[index - 1].kind) {
        meter.work(1)?;
        index -= 1;
    }
    let Some(receiver_index) = index.checked_sub(1) else {
        return Ok(None);
    };
    meter.work(1)?;
    let Some(receiver) = lexed.tokens.get(receiver_index) else {
        return Ok(None);
    };
    let qualifier = if receiver.kind == TokenKind::Ident {
        let Some(name) = head.get(receiver.span.start as usize..receiver.span.end as usize) else {
            return Ok(None);
        };
        let mut before = index - 1;
        while before > 0 && member_trivia(lexed.tokens[before - 1].kind) {
            meter.work(1)?;
            before -= 1;
        }
        let module = if before > 0 && lexed.tokens[before - 1].kind == TokenKind::Dot {
            before -= 1;
            while before > 0 && member_trivia(lexed.tokens[before - 1].kind) {
                meter.work(1)?;
                before -= 1;
            }
            let Some(alias_index) = before.checked_sub(1) else {
                return Ok(None);
            };
            meter.work(1)?;
            let Some(alias) = lexed.tokens.get(alias_index) else {
                return Ok(None);
            };
            if alias.kind == TokenKind::Ident {
                let Some(text) = head.get(alias.span.start as usize..alias.span.end as usize)
                else {
                    return Ok(None);
                };
                Some((text, alias.span.start))
            } else {
                None
            }
        } else {
            None
        };
        let name = copy_temporary_text(meter, name)?;
        let module_at = module.map_or(0, |(_, at)| at);
        let module = module
            .map(|(text, _)| copy_temporary_text(meter, text))
            .transpose()?;
        admit_aggregate_owner(meter)?;
        Some(MemberQualifier {
            module,
            module_at,
            name,
            at: receiver.span.start,
        })
    } else {
        None
    };
    admit_aggregate_owner(meter)?;
    let access = MemberAccess {
        receiver_start: receiver.span.start,
        receiver_end: receiver.span.end,
        operator: operator.span,
        optional,
        qualifier,
    };
    meter.poll()?;
    Ok(Some(access))
}

fn retire_member_access(meter: &dyn Budget, access: &MemberAccess) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    if let Some(qualifier) = &access.qualifier {
        retire_aggregate_owner(meter)?;
        if let Some(module) = &qualifier.module {
            retire_text(meter, module)?;
        }
        retire_text(meter, &qualifier.name)?;
    }
    meter.poll()
}

fn finish_member_access<T>(
    meter: &dyn Budget,
    access: MemberAccess,
    result: Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    finish_owned(meter, access, result, retire_member_access)
}

fn member_trivia(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment | TokenKind::DocComment
    )
}

/// Syntax and semantic diagnostics from the shared program projection.
pub fn diagnostics_of(
    modules: &[ModuleData],
    checked: &Checked,
) -> Result<Vec<FileDiagnostic>, CompilerError> {
    ProgramView::new(modules, checked).diagnostics()
}

pub fn diagnostics_of_with_request(
    request: &CompilerRequest,
    modules: &[ModuleData],
    checked: &Checked,
) -> Result<Vec<FileDiagnostic>, CompilerError> {
    ProgramView::new(modules, checked).diagnostics_with_request(request)
}

pub use sarif::{
    OwnedSarifReport, SarifReport, owned_sarif_report_with_request, sarif, sarif_failure,
    sarif_failure_with_request, sarif_report_with_request,
};

fn narrower(a: Span, b: Span) -> bool {
    a.end - a.start <= b.end - b.start
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe_session() -> Session {
        let module = project::analyze_source("main", "main.wzi", String::new()).unwrap();
        Session::from_modules(vec![module], 0).unwrap()
    }

    fn exact_limits(usage: CompilerUsage) -> crate::compiler_control::CompilerLimits {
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
    fn ordinary_format_publishes_diagnostics_and_preserves_compiler_failures() {
        let module = project::analyze_source("main", "main.wzi", "fn main() {".into()).unwrap();
        let session = Session::from_modules(vec![module], 0).unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let formatted = session.format_with_request(&request, "main.wzi");
        assert!(matches!(
            &formatted,
            Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
        ));
        assert!(matches!(
            publish_default_format(&request, formatted),
            Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
        ));
        assert_eq!(
            request.try_publish(),
            Err(CompilerError::Invalidated),
            "the recoverable diagnostic result must publish its request"
        );
        assert!(matches!(
            session.format("main.wzi"),
            Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
        ));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let formatted = session.format_with_request(&cancelled, "main.wzi");
        assert!(matches!(
            &formatted,
            Err(crate::fmt::FormatError::Diagnostics(diagnostics)) if !diagnostics.is_empty()
        ));
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            publish_default_format(&cancelled, formatted),
            Err(crate::fmt::FormatError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let refused = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: 0,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error =
            publish_default_format(&refused, session.format_with_request(&refused, "main.wzi"))
                .unwrap_err();
        let crate::fmt::FormatError::Compiler(error) = error else {
            panic!("formatting did not preserve the compiler refusal");
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }

    #[test]
    fn temporary_source_input_owners_have_exact_and_abnormal_boundaries() {
        const PATH: &str = "main.wzi";
        const SOURCE: &str = "value.member";

        let measured = CompilerRequest::new(CompilerProfile::default());
        let (path, source) =
            copy_temporary_source_inputs(measured.control(), PATH, SOURCE).unwrap();
        let construction_usage = measured.usage();
        retire_owned_text(measured.control(), path).unwrap();
        retire_owned_text(measured.control(), source).unwrap();
        let total_usage = measured.usage();
        assert_eq!(total_usage.work, construction_usage.work + 2);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_limits(total_usage).validate().unwrap());
        let (path, source) = copy_temporary_source_inputs(exact.control(), PATH, SOURCE).unwrap();
        assert_eq!(exact.usage(), construction_usage);
        retire_owned_text(exact.control(), path).unwrap();
        retire_owned_text(exact.control(), source).unwrap();
        assert_eq!(exact.usage(), total_usage);
        exact.try_publish().unwrap();

        let cancelled = CompilerRequest::new(exact_limits(construction_usage).validate().unwrap());
        let inputs = copy_temporary_source_inputs(cancelled.control(), PATH, SOURCE).unwrap();
        assert!(cancelled.cancel_handle().cancel());
        drop(inputs);
        assert_eq!(cancelled.usage(), construction_usage);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: construction_usage.work - 1,
                ..exact_limits(construction_usage)
            }
            .validate()
            .unwrap(),
        );
        let error = copy_temporary_source_inputs(one_under.control(), PATH, SOURCE).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(
            one_under.usage().work,
            u64::try_from(PATH.len()).unwrap() + 1
        );
        assert_eq!(one_under.try_publish(), Err(error));

        let already_cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(already_cancelled.cancel_handle().cancel());
        let error =
            copy_temporary_source_inputs(already_cancelled.control(), PATH, SOURCE).unwrap_err();
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(already_cancelled.usage(), CompilerUsage::default());
        assert_eq!(already_cancelled.try_publish(), Err(error));
    }

    #[test]
    fn member_access_owners_have_exact_and_abnormal_boundaries() {
        const HEAD: &str = "module.item.";
        let lexed = crate::syntax::lex(HEAD).unwrap();

        let recoverable = CompilerRequest::new(CompilerProfile::default());
        let access = member_access_with_request(&recoverable, HEAD, &lexed)
            .unwrap()
            .unwrap();
        let qualifier = access.qualifier.as_ref().unwrap();
        assert_eq!(qualifier.name, "item");
        assert_eq!(qualifier.module.as_deref(), Some("module"));
        let construction = recoverable.usage();
        let result: Result<(), CompilerError> = finish_member_access(
            recoverable.control(),
            access,
            Err(CompilerError::Invalidated),
        );
        assert_eq!(result, Err(CompilerError::Invalidated));
        assert!(recoverable.usage().work > construction.work);
        recoverable.try_publish().unwrap();

        let cancelled = CompilerRequest::new(exact_limits(construction).validate().unwrap());
        let access = member_access_with_request(&cancelled, HEAD, &lexed)
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.usage(), construction);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            finish_member_access(cancelled.control(), access, Ok(())),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), construction);

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: construction.work - 1,
                ..exact_limits(construction)
            }
            .validate()
            .unwrap(),
        );
        let error = member_access_with_request(&one_under, HEAD, &lexed)
            .err()
            .expect("one unit below member access construction");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));
    }

    #[test]
    fn inserted_probe_owners_have_an_exact_success_bill() {
        let session = probe_session();
        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            session.with_inserted(&measured, "main.wzi", 0, " ", |_, _, _| Ok(Some(7))),
            Ok(Some(7))
        );
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let session = probe_session();
        let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
        assert_eq!(
            session.with_inserted(&exact, "main.wzi", 0, " ", |_, _, _| Ok(Some(7))),
            Ok(Some(7))
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
    }

    #[test]
    fn inserted_source_retirement_precedes_role_refusal_and_cancellation() {
        let session = probe_session();
        let index = session.index_of("main.wzi").unwrap().unwrap();

        let empty = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            materialize_probe_source(empty.control(), "", 0, ""),
            Ok(String::new())
        );
        assert_eq!(empty.usage(), CompilerUsage::default());
        empty.try_publish().unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        let probed = materialize_probe_source(measured.control(), "", 0, "x").unwrap();
        let string_usage = measured.usage();
        assert_eq!(string_usage.work, 2);
        assert_eq!(string_usage.storage, 4);
        let usage = measured.usage();
        assert_eq!(usage, string_usage);
        retire_owned_text(measured.control(), probed).unwrap();
        assert_eq!(
            measured.usage(),
            CompilerUsage {
                work: 3,
                storage: 4,
                ..CompilerUsage::default()
            }
        );
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let probed = materialize_probe_source(exact.control(), "", 0, "x").unwrap();
        let error = session
            .speculation_role_with_request(&exact, index, 0, "x")
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        drop(probed);
        assert_eq!(exact.usage(), usage);
        assert_eq!(exact.try_publish(), Err(error));

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: string_usage.work - 1,
                storage: string_usage.storage,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = materialize_probe_source(one_under.control(), "", 0, "x").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage(), CompilerUsage::default());
        assert_eq!(one_under.try_publish(), Err(error));

        let storage_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: string_usage.work,
                storage: string_usage.storage - 1,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = materialize_probe_source(storage_under.control(), "", 0, "x").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(storage_under.usage(), CompilerUsage::default());
        assert_eq!(storage_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let probed = materialize_probe_source(cancelled.control(), "", 0, "x").unwrap();
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            session.speculation_role_with_request(&cancelled, index, 0, "x"),
            Err(CompilerError::Cancelled)
        );
        drop(probed);
        assert_eq!(cancelled.usage(), usage);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    fn cancel_second_probe_analysis(
        request: &CompilerRequest,
        role: &AnalysisRole,
        originals: &[ModuleData],
        calls: &std::cell::Cell<usize>,
        second_entry_work: &std::cell::Cell<u64>,
    ) -> Result<Vec<ModuleData>, CompilerError> {
        let db = RootDatabase::default();
        collect_probe_modules(
            request,
            originals,
            originals.len() - 1,
            String::new(),
            |module, source| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    second_entry_work.set(request.usage().work);
                    assert!(request.cancel_handle().cancel());
                    return Err(request.poll().unwrap_err());
                }
                project::reanalyze_source(
                    request,
                    &db,
                    role,
                    module,
                    &module.name,
                    &module.path,
                    source,
                )
            },
        )
    }

    #[test]
    fn inserted_module_owners_precede_analyzer_cancellation_and_refusal() {
        let originals = [
            project::analyze_source("a", "a.wzi", "fn a() {}\n".into()).unwrap(),
            project::analyze_source("b", "b.wzi", "fn b() {}\n".into()).unwrap(),
            project::analyze_source("c", "c.wzi", String::new()).unwrap(),
        ];
        let role = AnalysisRole {
            root: Arc::from("probe"),
            purpose: AnalysisPurpose::Check,
        };
        let measured = CompilerRequest::new(CompilerProfile::default());
        let calls = std::cell::Cell::new(0);
        let boundary = std::cell::Cell::new(0);
        assert!(matches!(
            cancel_second_probe_analysis(&measured, &role, &originals, &calls, &boundary),
            Err(CompilerError::Cancelled)
        ));
        assert_eq!(calls.get(), 2);
        let boundary = boundary.get();
        assert_eq!(measured.usage().work, boundary);
        assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

        let exact = CompilerRequest::new(exact_limits(measured.usage()).validate().unwrap());
        let calls = std::cell::Cell::new(0);
        let exact_boundary = std::cell::Cell::new(0);
        assert!(matches!(
            cancel_second_probe_analysis(&exact, &role, &originals, &calls, &exact_boundary),
            Err(CompilerError::Cancelled)
        ));
        assert_eq!(calls.get(), 2);
        assert_eq!(exact_boundary.get(), boundary);
        assert_eq!(exact.usage(), measured.usage());
        assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

        let one_under = CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                work: boundary - 1,
                ..exact_limits(measured.usage())
            }
            .validate()
            .unwrap(),
        );
        let calls = std::cell::Cell::new(0);
        let refused_boundary = std::cell::Cell::new(0);
        let error = match cancel_second_probe_analysis(
            &one_under,
            &role,
            &originals,
            &calls,
            &refused_boundary,
        ) {
            Ok(_) => panic!("second probe module did not require its retirement permit"),
            Err(error) => error,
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

    #[test]
    fn ordinary_queries_do_not_apply_the_v1_profile() {
        let value = publish_unbounded(|request| {
            request
                .control()
                .charge_work(crate::compiler_control::CompilerLimits::V1.work + 1)?;
            Ok(7)
        });
        assert_eq!(value, Ok(7));
    }

    #[test]
    fn ordinary_queries_propagate_work_and_publication_refusal() {
        assert_eq!(
            publish_unbounded::<()>(|request| {
                Err(request.fail(CompilerError::AllocationFailed))
            }),
            Err(CompilerError::AllocationFailed)
        );
        assert_eq!(
            publish_unbounded(|request| {
                assert!(request.cancel_handle().cancel());
                Ok(7)
            }),
            Err(CompilerError::Cancelled)
        );
    }

    #[test]
    fn ordinary_queries_do_not_intercept_panics() {
        let panic = std::panic::catch_unwind(|| {
            let _ = publish_unbounded::<()>(|_| panic!("query panic"));
        });
        assert!(panic.is_err());
    }

    #[test]
    fn deeply_nested_referenced_types_fit_a_small_host_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let expected = StructId(7);
                let mut ty = Ty::Struct(expected, Vec::new());
                for _ in 0..100_000 {
                    ty = Ty::List(Box::new(ty));
                }
                assert_eq!(referenced_types(&ty), vec![expected]);
            })
            .expect("small-stack API worker starts")
            .join()
            .expect("type reference discovery stays off the host stack");
    }
}
