//! The compiler as a queryable service: the session and the facts its queries return.
//! Nothing here derives a fact of its own, which keeps the CLI, LSP and MCP frontends agreed.

mod authority_transition;
mod diagnostics;
mod edit;
mod fix;
mod load;
mod member_access;
mod positions;
mod prefix;
mod projection;
mod rename;
mod retirement;
mod sarif;
mod view;

#[doc(hidden)]
pub use crate::check::RetainedSemanticOwners;
pub use crate::db::ArenaCounts;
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
pub use rename::{FileRename, RenameError, RenameFailure, WorkspaceChange, WorkspaceEdits};
#[doc(hidden)]
pub use retirement::RetireWithRequest;
pub use sarif::{
    OwnedSarifReport, SarifReport, owned_sarif_report_with_request, sarif, sarif_failure,
    sarif_failure_with_request, sarif_report_with_request,
};
pub use view::ProgramView;

use std::sync::Arc;

use crate::RootDatabase;
use crate::ast;
use crate::check::Checked;
use crate::check::types::StructId;
use crate::compiler_control::materialize::{
    Budget, OwnedText, format_owned_text, retire_owned_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole};
use crate::db::{ModuleFile, QueryCounts, Versions};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};
use crate::span::Span;

use member_access::{MapPlaceProjection, MemberQualifier};

const HOLE: &str = "???";

/// One open program: its sources, and everything the checker learned.
#[derive(Debug)]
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
    pub fn refresh_from(&mut self, next: Self) -> Result<(), CompilerError> {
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

    pub fn view(&self) -> ProgramView<'_> {
        ProgramView::indexed(&self.modules, &self.checked, &self.indices)
    }

    /// The module a caller's file names, never the prelude.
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

    /// The source a span covers, on one line.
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

    /// The byte offset of a line and a column counted in characters, as [At] reports them.
    pub fn offset_of(
        &self,
        file: &str,
        line: u32,
        column: u32,
    ) -> Result<Option<u32>, CompilerError> {
        self.view()
            .with_positions(file, |positions| positions.scalar_offset(line, column))
    }

    /// The byte offset of a line and a column counted in UTF-16 code units, as LSP does.
    pub fn offset_of_utf16(
        &self,
        file: &str,
        line: u32,
        column: u32,
    ) -> Result<Option<u32>, CompilerError> {
        self.view()
            .with_positions(file, |positions| positions.utf16_offset(line, column))
    }

    /// The reverse of [Session::offset_of].
    pub fn at(&self, file: &str, offset: u32) -> Result<Option<At>, CompilerError> {
        self.view()
            .with_positions(file, |positions| positions.scalar_at(offset))
    }

    /// The reverse of [Session::offset_of_utf16].
    pub fn at_utf16(&self, file: &str, offset: u32) -> Result<Option<At>, CompilerError> {
        self.view().at_utf16(file, offset)
    }

    /// The type of the expression at a position.
    pub fn type_at(&self, file: &str, offset: u32) -> Result<Option<String>, CompilerError> {
        publish_unbounded(|request| self.type_at_with_request(request, file, offset))
    }

    /// The type this position has to produce: what a `???` written here would expect, or where
    /// a hole does not parse, the type of what is already here.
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

    /// Every file the program is made of, without the prelude.
    pub fn files(&self) -> Result<Vec<String>, CompilerError> {
        publish_unbounded(|request| self.files_with_request(request))
    }

    pub fn files_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<String>, CompilerError> {
        self.view().files_with_request(request)
    }

    /// What a `???` written at this position would be: type, effects, and what would fill it.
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

    /// What a function written here may do: the enclosing function's `uses` clause.
    pub fn allowed_effects(
        &self,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        publish_unbounded(|request| self.allowed_effects_with_request(request, file, offset))
    }

    /// Everything nameable at a position: bindings in scope, then module and prelude names.
    pub fn symbols(&self, file: &str, offset: u32) -> Result<Vec<Symbol>, CompilerError> {
        publish_unbounded(|request| self.symbols_with_request(request, file, offset))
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

    /// What filling a `???` here needs: types, scope, and the declarations that bear on it.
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

    // The answer is assembled inside the probe session: a probed hole's type names its declarations.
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

    // Mid-expression the tree already has the answer; only an expression's start, a block's gaps
    // and positions outside every expression are worth a re-check.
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
        meter.work(u64_len(meter, selection.len())?)?;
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
}

/// Session-owned counts reachable from the active and spare versions; shared payloads count per
/// owned occurrence.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[doc(hidden)]
pub struct RetainedCounts {
    pub module_inputs: usize,
    pub trait_tables: usize,
    pub arenas: ArenaCounts,
    pub semantic: RetainedSemanticOwners,
}

/// Source-shaped input retained by a session's active and spare versions.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[doc(hidden)]
pub struct RetainedInputUsage {
    pub module_occurrences: u64,
    pub text_bytes: u64,
}

/// A point in a file, as an editor thinks of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct At {
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Location {
    pub file: String,
    pub span: Span,
    pub start: At,
    pub end: At,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct FileDiagnostic {
    pub file: String,
    pub start: At,
    pub end: At,
    #[serde(flatten)]
    pub diagnostic: Diagnostic,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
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

#[derive(Clone, Debug, serde::Serialize)]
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
#[derive(Clone, Debug, serde::Serialize)]
pub struct Hover {
    pub what: String,
    pub ty: Option<String>,
    pub callable: Option<CallableFacts>,
    /// The `///` lines above whatever this is.
    pub docs: String,
    pub span: Option<Location>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct FnEffects {
    pub module: String,
    pub function: String,
    #[serde(rename = "pub")]
    pub public: bool,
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
    /// What its signature claims beyond what it does ([ADR-0034](../../../docs/decisions/0034-effect-versioning.md)).
    pub reserved: Vec<String>,
    /// Parameters this function forwards its callers' effects through.
    pub forwards: Vec<String>,
    /// Type parameters whose structural cleanup this function may run.
    pub cleanup_forwards: Vec<String>,
}

/// Checked callable facts; incomplete inference is a known lower bound.
#[derive(Clone, Debug, serde::Serialize)]
pub struct CallableFacts {
    pub inferred: Vec<String>,
    pub declared: Option<Vec<String>>,
    pub behavior: Vec<String>,
    pub unknown: bool,
    pub origins: Vec<CaptureOrigin>,
    pub reserved: Vec<String>,
    pub forwards: Vec<String>,
    pub cleanup_forwards: Vec<String>,
    /// What a function-typed value's row says a call may exercise; absent for a declared function.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct CaptureOrigin {
    pub module: String,
    pub effect: String,
    pub provenance: String,
}

/// One way to fill a hole, ranked.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Fit {
    /// What to write.
    pub text: String,
    /// `exact` when it already has the type, `refine` when calling it does.
    pub kind: &'static str,
    pub ty: String,
    pub required: Vec<String>,
    pub callable: Option<CallableFacts>,
}

/// Everything that bears on one gap in a program ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
#[derive(Clone, Debug, serde::Serialize)]
pub struct HoleContext {
    #[serde(flatten)]
    pub hole: HoleAt,
    /// The signature this hole is being written inside.
    pub enclosing: Option<Definition>,
    /// The expected type's declaration, the types it is built from, and everything `fits` names.
    pub related: Vec<Definition>,
    /// The source revision every fact here was computed against.
    pub revision: u64,
    pub authority: AuthorityInScope,
    pub cleanup: CleanupInScope,
    pub ownership: OwnershipInScope,
    pub suspension: SuspensionAt,
}

/// Whether a position fact is complete; an unknown fact keeps what is known and names why.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FactState {
    Known,
    Unknown,
}

/// Capture provenance of the authority the enclosing function or test exercises.
#[derive(Clone, Debug, serde::Serialize)]
pub struct AuthorityInScope {
    pub state: FactState,
    pub reason: Option<&'static str>,
    pub origins: Vec<CaptureOrigin>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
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
#[derive(Clone, Debug, serde::Serialize)]
pub struct OwnedBinding {
    pub name: String,
    pub ty: String,
    pub ownership: BindingOwnership,
    pub declared_at: Location,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct OwnershipInScope {
    pub state: FactState,
    pub reason: Option<&'static str>,
    pub bindings: Vec<OwnedBinding>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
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
#[derive(Clone, Debug, serde::Serialize)]
pub struct CleanupObligation {
    pub name: String,
    pub ty: String,
    pub cleanup: CleanupKind,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct CleanupInScope {
    pub state: FactState,
    pub reason: Option<&'static str>,
    pub obligations: Vec<CleanupObligation>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SuspensionState {
    Admissible,
    Unknown,
}

/// Whether code written at the position may suspend.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SuspensionAt {
    pub state: SuspensionState,
    pub reason: &'static str,
}

/// One declaration, as a reader of the hole would need to see it.
#[derive(Clone, Debug, serde::Serialize)]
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
#[derive(Clone, Debug, serde::Serialize)]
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

pub(crate) fn publish_unbounded<T>(
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    publish_under(CompilerProfile::INTERNAL_UNBOUNDED, work)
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

fn publish_default<T>(
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    publish_under(CompilerProfile::default(), work)
}

// `{error}` and a bare `_` say nothing about a position; a type with an unknown part does.
fn settled(ty: &str) -> bool {
    ty != "_" && !ty.contains("{error}")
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

fn publish_under<T>(
    profile: CompilerProfile,
    work: impl FnOnce(&CompilerRequest) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    let request = CompilerRequest::new(profile);
    let value = work(&request)?;
    request.try_publish()?;
    Ok(value)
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

/// A source file's module id: the world numbers the std modules first.
fn module_id(index: usize) -> crate::check::types::ModuleId {
    crate::check::types::ModuleId((index + crate::check::world::STD_MODULES) as u32)
}

fn narrower(a: Span, b: Span) -> bool {
    a.end - a.start <= b.end - b.start
}

#[cfg(test)]
mod tests;
