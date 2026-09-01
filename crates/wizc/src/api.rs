//! The compiler as a queryable service.
//!
//! Traditional compilers serve one client: a human running a batch build.
//! Wizzy assumes five — human, IDE, CI, static analyzer, and agent — and the
//! batch and persistent-tooling paths are thin frontends over the queries here
//! ([docs/design/compiler-architecture.md]). Nothing in this module derives a
//! fact of its own: it reads what the checker already knew, which is the rule
//! that keeps the CLI, the LSP, and the MCP server from drifting apart.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use line_index::{LineIndex, TextSize};
use salsa::Setter;
use serde::Serialize;

use crate::ast::{self, ExprId};
use crate::check::types::{FnId, StructId, Ty, display};
use crate::check::world::ValueDef;
use crate::check::{CallTarget, Checked, NameRes, PatRes};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};
use crate::span::Span;
use crate::{ModuleFile, Program, QueryCounts, RootDatabase, SourceFile};

mod rename;

pub use rename::{FileRename, RenameFailure, WorkspaceChange, WorkspaceEdits};

/// One open program: its sources, and everything the checker learned.
pub struct Session {
    pub modules: Vec<ModuleData>,
    pub checked: Arc<Checked>,
    pub entry: usize,
    db: RootDatabase,
    program: Program,
    module_files: Vec<ModuleFile>,
    revisions: Vec<u64>,
    complete_project: bool,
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
    pub effects: Vec<String>,
    pub declared_at: Option<Location>,
}

/// What the compiler knows about one position.
#[derive(Clone, Serialize)]
pub struct Hover {
    pub what: String,
    pub ty: Option<String>,
    pub effects: Vec<String>,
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
    /// What the compiler proved it does.
    pub effects: Vec<String>,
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
    /// reported here rather than as a diagnostic, because it is not a mistake
    /// — but a reader still has to be able to see it.
    pub reserved: Vec<String>,
    /// Parameters this function forwards its callers' effects through.
    pub forwards: Vec<String>,
    /// Type parameters whose structural cleanup this function may run.
    pub cleanup_forwards: Vec<String>,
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
    pub effects: Vec<String>,
}

/// What is written into a program to ask it what belongs at a position.
const HOLE: &str = "???";

/// Every struct a type mentions, outermost first.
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
            Ty::Fn(params, ret) => {
                pending.push(ret);
                pending.extend(params.iter().rev());
            }
            Ty::Error
            | Ty::Never
            | Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Str
            | Ty::Param(_)
            | Ty::Var(_) => {}
        }
    }
    out
}

/// Whether a rendered type says anything.
///
/// `{error}` is the checker's sentinel for a type it could not work out, and
/// a bare `_` is a hole that nothing pinned down — neither is an answer about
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
    /// What a function written here may do — the enclosing `uses` clause.
    pub allowed_effects: Vec<String>,
    pub in_scope: Vec<Symbol>,
    /// Ranked: what already has the type first, then what would after a call.
    pub fits: Vec<Fit>,
}

impl Session {
    /// Opens an entry file and everything it imports.
    pub fn open(entry: &Path) -> Result<Session, project::LoadError> {
        Session::open_file_with_sources(entry, &[])
    }

    /// Opens a program with editor-held source taking precedence over disk.
    pub fn open_with_sources(
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Session, project::LoadError> {
        Session::open_file_with_sources(entry, sources)
    }

    /// Opens a whole project directory.
    pub fn open_project(root: &Path) -> Result<Session, project::LoadError> {
        Session::open_root_with_sources(root, &[])
    }

    /// Opens a project with editor-held source taking precedence over disk.
    pub fn open_project_with_sources(
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Session, project::LoadError> {
        Session::open_root_with_sources(root, sources)
    }

    pub fn from_modules(modules: Vec<ModuleData>, entry: usize) -> Session {
        Session::assemble(modules, entry, false)
    }

    fn open_file_with_sources(
        entry: &Path,
        sources: &[(String, String)],
    ) -> Result<Session, project::LoadError> {
        let db = RootDatabase::default();
        let mut module_files = Vec::new();
        let modules = project::load_program_with_analyzer(
            entry,
            sources,
            &mut |name, path, source, is_prelude| {
                let source = SourceFile::new(&db, path.to_string(), source);
                let module = ModuleFile::new(&db, source, name.to_string(), is_prelude);
                module_files.push(module);
                (*crate::analyze(&db, module)).clone()
            },
        )?;
        Ok(Session::assemble_database(
            db,
            module_files,
            modules,
            0,
            false,
        ))
    }

    fn open_root_with_sources(
        root: &Path,
        sources: &[(String, String)],
    ) -> Result<Session, project::LoadError> {
        let db = RootDatabase::default();
        let mut module_files = Vec::new();
        let (modules, entry) = project::load_project_with_analyzer(
            root,
            sources,
            &mut |name, path, source, is_prelude| {
                let source = SourceFile::new(&db, path.to_string(), source);
                let module = ModuleFile::new(&db, source, name.to_string(), is_prelude);
                module_files.push(module);
                (*crate::analyze(&db, module)).clone()
            },
        )?;
        Ok(Session::assemble_database(
            db,
            module_files,
            modules,
            entry,
            true,
        ))
    }

    fn assemble(modules: Vec<ModuleData>, entry: usize, complete_project: bool) -> Session {
        let modules = project::with_prelude(modules);
        let db = RootDatabase::default();
        let module_files: Vec<ModuleFile> = modules
            .iter()
            .map(|module| {
                let source = SourceFile::new(&db, module.path.clone(), module.source.clone());
                ModuleFile::new(&db, source, module.name.clone(), module.is_prelude())
            })
            .collect();
        let modules: Vec<ModuleData> = module_files
            .iter()
            .map(|module| (*crate::analyze(&db, *module)).clone())
            .collect();
        Session::assemble_database(db, module_files, modules, entry, complete_project)
    }

    fn assemble_database(
        db: RootDatabase,
        module_files: Vec<ModuleFile>,
        modules: Vec<ModuleData>,
        entry: usize,
        complete_project: bool,
    ) -> Session {
        let program = Program::new(&db, module_files.clone(), entry as u32);
        let checked = crate::check_program(&db, program);
        let revisions = vec![0; modules.len()];
        Session {
            modules,
            checked,
            entry,
            db,
            program,
            module_files,
            revisions,
            complete_project,
        }
    }

    /// Re-checks after an edit through the persistent query database.
    pub fn edit(&mut self, file: &str, source: String) -> bool {
        let Some(index) = self.index_of(file) else {
            return false;
        };
        let changed = self.modules[index].source != source;
        if !changed {
            return true;
        }
        let source_file = self.module_files[index].source(&self.db);
        source_file.set_text(&mut self.db).to(source);
        self.modules[index] = (*crate::analyze(&self.db, self.module_files[index])).clone();
        self.revisions[index] = self.revisions[index].saturating_add(u64::from(changed));
        self.checked = crate::check_program(&self.db, self.program);
        true
    }

    /// Replaces a rebuilt program while retaining per-file revision stamps.
    pub fn refresh_from(&mut self, mut next: Session) {
        next.revisions = next
            .modules
            .iter()
            .map(|module| {
                self.modules
                    .iter()
                    .position(|old| project::same_file(&old.path, &module.path))
                    .map(|index| {
                        self.revisions[index]
                            .saturating_add(u64::from(self.modules[index].source != module.source))
                    })
                    .unwrap_or(0)
            })
            .collect();
        *self = next;
    }

    pub fn query_counts(&self) -> QueryCounts {
        self.db.query_counts()
    }

    /// Which module a caller's file names. Never the prelude: it is not a
    /// file anyone has, so it is not one anyone can ask about.
    pub fn index_of(&self, file: &str) -> Option<usize> {
        self.modules
            .iter()
            .position(|m| !m.is_prelude() && (project::same_file(&m.path, file) || m.name == file))
    }

    pub fn source(&self, file: &str) -> Option<&str> {
        self.index_of(file).map(|i| self.modules[i].source.as_str())
    }

    pub fn local_imports(&self, file: &str) -> Option<Vec<String>> {
        self.index_of(file)
            .map(|index| project::local_imports(self.modules[index].ast()))
    }

    /// The imports an edit would name, without changing this coherent revision.
    pub fn local_imports_after_edit(&self, file: &str, source: String) -> Option<Vec<String>> {
        let index = self.index_of(file)?;
        if self.modules[index].source == source {
            return self.local_imports(file);
        }
        let db = RootDatabase::default();
        let source_file = SourceFile::new(&db, self.modules[index].path.clone(), source);
        let module_file = ModuleFile::new(
            &db,
            source_file,
            self.modules[index].name.clone(),
            self.modules[index].is_prelude(),
        );
        let module = crate::analyze(&db, module_file);
        Some(project::local_imports(module.ast()))
    }

    /// The revision of a source in this coherent session snapshot.
    pub fn revision(&self, file: &str) -> Option<u64> {
        self.index_of(file).map(|index| self.revisions[index])
    }

    /// Which of this program's modules an id belongs to.
    pub fn index_of_module(&self, module: crate::check::types::ModuleId) -> Option<usize> {
        let index = (module.0 as usize).checked_sub(crate::check::world::STD_MODULES)?;
        (index < self.modules.len()).then_some(index)
    }

    /// Where a span is, for a caller that already knows the module.
    pub fn location_of(&self, index: usize, span: Span) -> Location {
        self.locate(index, span)
    }

    /// The source a span covers, on one line: a place is best named by the
    /// way it was written.
    pub fn text_of(&self, index: usize, span: Span) -> String {
        let source = &self.modules[index].source;
        let (start, end) = (span.start as usize, span.end as usize);
        match source.get(start..end) {
            Some(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
            None => String::new(),
        }
    }

    // ---- diagnostics ----

    /// Every diagnostic in the program, syntax first: a file that does not
    /// parse gets no type errors, because they would be about a tree nobody
    /// wrote.
    pub fn diagnostics(&self) -> Vec<FileDiagnostic> {
        diagnostics_of(&self.modules, &self.checked)
    }

    // ---- positions ----

    /// A line and column as a person counts them, turned into the byte
    /// offset everything here uses.
    ///
    /// Characters, to match what [At] reports; `offset_of_utf16` is the twin
    /// for editors, which count in UTF-16 code units.
    pub fn offset_of(&self, file: &str, line: u32, column: u32) -> Option<u32> {
        let source = self.source(file)?;
        let lines = LineIndex::new(source);
        let narrow = lines.to_utf8(
            line_index::WideEncoding::Utf32,
            line_index::WideLineCol { line, col: column },
        )?;
        on_line(source, &lines, line, lines.offset(narrow)?)
    }

    /// An editor's column, in the UTF-16 code units LSP counts, turned into
    /// the byte offset everything here uses.
    pub fn offset_of_utf16(&self, file: &str, line: u32, column: u32) -> Option<u32> {
        let source = self.source(file)?;
        let lines = LineIndex::new(source);
        let narrow = lines.to_utf8(
            line_index::WideEncoding::Utf16,
            line_index::WideLineCol { line, col: column },
        )?;
        on_line(source, &lines, line, lines.offset(narrow)?)
    }

    /// The reverse of [Session::offset_of]: a byte offset as a person would
    /// point at it.
    pub fn at(&self, file: &str, offset: u32) -> Option<At> {
        let source = self.source(file)?;
        inside(source, offset)?;
        Some(at(&LineIndex::new(source), offset))
    }

    /// The reverse: a byte offset as an editor would point at it.
    pub fn at_utf16(&self, file: &str, offset: u32) -> Option<At> {
        let source = self.source(file)?;
        inside(source, offset)?;
        let lines = LineIndex::new(source);
        let wide = lines.to_wide(
            line_index::WideEncoding::Utf16,
            lines.line_col(TextSize::new(offset)),
        )?;
        Some(At {
            line: wide.line,
            column: wide.col,
        })
    }

    fn locate(&self, index: usize, span: Span) -> Location {
        let module = &self.modules[index];
        let lines = LineIndex::new(&module.source);
        Location {
            file: module.path.clone(),
            span,
            start: at(&lines, span.start),
            end: at(&lines, span.end),
        }
    }

    /// The smallest expression covering an offset. Ties go to the one written
    /// last, which is the innermost: a child is always built after its parent
    /// has been started and before it is finished.
    fn expr_at(&self, index: usize, offset: u32) -> Option<ExprId> {
        let module = &self.modules[index].lowered.module;
        let mut best: Option<(ExprId, u32)> = None;
        for (i, expr) in module.exprs.iter().enumerate() {
            let span = expr.span;
            if span.start > offset || span.end < offset || span.end == span.start {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                best = Some((ast::ExprId(i as u32), width));
            }
        }
        best.map(|(id, _)| id)
    }

    /// The smallest pattern covering an offset — a `let` name, a match
    /// binding. Patterns are not expressions, so a cursor on one would
    /// otherwise answer with the whole block it sits in.
    fn pat_at(&self, index: usize, offset: u32) -> Option<ast::PatId> {
        let module = &self.modules[index].lowered.module;
        let mut best: Option<(ast::PatId, u32)> = None;
        for (i, pat) in module.pats.iter().enumerate() {
            let span = pat.span;
            if span.start > offset || span.end < offset || span.end == span.start {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                best = Some((ast::PatId(i as u32), width));
            }
        }
        best.map(|(id, _)| id)
    }

    /// What a call at this position resolves to. A direct call's callee is not
    /// an ordinary name — resolution happens on the call — so hover and
    /// go-to-definition have to ask the call.
    fn callee_at(&self, index: usize, offset: u32) -> Option<CallTarget> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let mut best: Option<(ExprId, u32)> = None;
        for (i, expr) in module.exprs.iter().enumerate() {
            let named = match &expr.kind {
                ast::ExprKind::Call { callee, .. } => module.expr(*callee).span,
                ast::ExprKind::MethodCall { name, .. } => name.span,
                _ => continue,
            };
            if named.start > offset || named.end < offset {
                continue;
            }
            let width = named.end - named.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                best = Some((ast::ExprId(i as u32), width));
            }
        }
        let (call, _) = best?;
        Some(tables.call_res.get(&call)?.target)
    }

    fn callable_field_at(&self, index: usize, offset: u32) -> Option<(StructId, u32, Ty)> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let mut best: Option<(ExprId, ExprId, u32)> = None;
        for (i, expr) in module.exprs.iter().enumerate() {
            let ast::ExprKind::MethodCall { base, name, .. } = &expr.kind else {
                continue;
            };
            if name.span.start > offset || name.span.end < offset {
                continue;
            }
            let call = ExprId(i as u32);
            if !tables
                .call_res
                .get(&call)
                .is_some_and(|res| matches!(res.target, CallTarget::Value))
            {
                continue;
            }
            let width = name.span.end - name.span.start;
            if best.is_none_or(|(_, _, best_width)| width <= best_width) {
                best = Some((call, *base, width));
            }
        }
        let (call, base, _) = best?;
        let receiver = tables.expr_tys.get(&base)?;
        let (id, args) = match receiver {
            Ty::Struct(id, args) => (*id, args.as_slice()),
            Ty::Enum(id, option_args) if *id == self.checked.world.option => {
                match option_args.first()? {
                    Ty::Struct(id, args) => (*id, args.as_slice()),
                    _ => return None,
                }
            }
            _ => return None,
        };
        let field = tables.field_res.get(&call).copied()?;
        let ty = self.checked.world.struct_info(id).fields[field as usize]
            .1
            .instantiate(args);
        Some((id, field, ty))
    }

    fn field_location(&self, id: StructId, field: u32) -> Option<Location> {
        let info = self.checked.world.struct_info(id);
        let index = self.module_index(info.module)?;
        let module = &self.modules[index].lowered.module;
        let def = module.items.iter().find_map(|item| match item {
            ast::Item::Struct(def) if def.name.text == info.name => Some(def),
            _ => None,
        })?;
        Some(self.locate(index, def.fields.get(field as usize)?.name.span))
    }

    /// Every expression covering an offset, narrowest first. A direct call's
    /// callee has no type of its own, so the answer for a position is the
    /// nearest enclosing expression that does — not silence.
    fn widening(&self, index: usize, offset: u32) -> impl Iterator<Item = ExprId> + '_ {
        let module = &self.modules[index].lowered.module;
        let mut found: Vec<(ExprId, u32)> = module
            .exprs
            .iter()
            .enumerate()
            .filter(|(_, expr)| {
                expr.span.start <= offset
                    && offset <= expr.span.end
                    && expr.span.end > expr.span.start
            })
            .map(|(i, expr)| (ast::ExprId(i as u32), expr.span.end - expr.span.start))
            .collect();
        found.sort_by_key(|(_, width)| *width);
        found.into_iter().map(|(id, _)| id)
    }

    /// The function whose body covers an offset.
    fn fn_at(&self, index: usize, offset: u32) -> Option<FnId> {
        let module_id = module_id(index);
        let mut best: Option<(FnId, u32)> = None;
        for (i, info) in self.checked.world.fns.iter().enumerate() {
            if info.module != module_id {
                continue;
            }
            let span = self.modules[index].lowered.module.expr(info.body).span;
            if span.start > offset || span.end < offset {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                best = Some((FnId(i as u32), width));
            }
        }
        best.map(|(id, _)| id)
    }

    // ---- the queries ----

    /// The type of the expression at a position — what a hover shows, and what
    /// an agent asks before writing the next token.
    pub fn type_at(&self, file: &str, offset: u32) -> Option<String> {
        let index = self.index_of(file)?;
        if let Some((_, _, ty)) = self.callable_field_at(index, offset) {
            return Some(self.show(&ty));
        }
        // A direct call's callee is resolved on the call, not as a name, so
        // ask the call — otherwise the answer widens past it to the call's own
        // result type, which is about a different thing.
        if let Some(target) = self.callee_at(index, offset)
            && let Some(ty) = self.target_type(target)
        {
            return Some(self.show(&ty));
        }
        let tables = &self.checked.module_tables[index];
        let module = &self.modules[index].lowered.module;
        let from_pat = self.pat_at(index, offset).and_then(|pat| {
            tables
                .pat_tys
                .get(&pat)
                .map(|ty| (module.pat(pat).span, ty))
        });
        // Widen rather than give up: a direct call's callee has no type of its
        // own, and answering nothing there would be a hole in the API that
        // `hover` does not have.
        // Past a marked type, the way `hover` does: `{error}` is the
        // compiler saying it already complained, and no frontend may answer a
        // question the others cannot (design/tooling.md rule 2).
        let from_expr = self.widening(index, offset).find_map(|expr| {
            tables
                .expr_tys
                .get(&expr)
                .filter(|ty| !matches!(ty, Ty::Error))
                .map(|ty| (module.expr(expr).span, ty))
        });
        // The tighter of the two wins: a name in a `let` is a pattern sitting
        // inside the block expression that contains it.
        let ty = match (from_pat, from_expr) {
            (Some((pat_span, pat_ty)), Some((expr_span, expr_ty))) => {
                if pat_span.end - pat_span.start <= expr_span.end - expr_span.start {
                    pat_ty
                } else {
                    expr_ty
                }
            }
            (Some((_, ty)), None) | (None, Some((_, ty))) => ty,
            (None, None) => return None,
        };
        Some(self.show_at(index, offset, ty))
    }

    /// The type this position has to produce.
    ///
    /// The question is what a value *written here* would have to be, which is
    /// what a `???` written here would be — so that is what is asked, and the
    /// compiler already answers it. One mechanism: the cursor is a hole.
    /// Where a hole does not parse, the type of what is already here is the
    /// next best answer, and bidirectional checking makes it the same one.
    pub fn expected_type(&self, file: &str, offset: u32) -> Option<String> {
        match self.hole_at(file, offset) {
            Some(hole) => Some(hole.expected),
            None => self.type_at(file, offset),
        }
    }

    /// Whether a value written here would be a value of its own.
    ///
    /// In the middle of an expression, that expression already *is* what is
    /// here, and asking again costs a whole re-check for an answer the tree
    /// already has. A value of its own goes at an expression's very start, in
    /// the gaps a block leaves between its statements, or outside every
    /// expression — and a half-written statement leaves exactly such a gap.
    fn value_position(&self, index: usize, offset: u32) -> bool {
        let module = &self.modules[index].lowered.module;
        match self.expr_at(index, offset) {
            Some(expr) => {
                module.expr(expr).span.start == offset
                    || matches!(module.expr(expr).kind, ast::ExprKind::Block(_))
            }
            None => true,
        }
    }

    /// Every file the program is made of. Not the prelude: it is nobody's to
    /// open, edit, or see listed.
    pub fn files(&self) -> Vec<String> {
        self.modules
            .iter()
            .filter(|m| !m.is_prelude())
            .map(|m| m.path.clone())
            .collect()
    }

    /// What a `???` written at this position would be — type, effects, and
    /// what would fill it — without the `???` having to be written.
    pub fn hole_at(&self, file: &str, offset: u32) -> Option<HoleAt> {
        let found = self.probe(file, offset, |probe, file, at| {
            probe.written_hole(file, at).map(|(hole, _)| hole)
        })?;
        // A hole whose type nothing pins down is not an answer about this
        // position — it is the probe saying the position is not one where a
        // value goes. The caller has a better answer than `{error}`.
        settled(&found.expected).then_some(found)
    }

    /// Writes `???` at a position and asks the resulting program the question.
    ///
    /// The answer is assembled inside the probe session, because a probed
    /// hole's type names that session's declarations.
    fn probe<T>(
        &self,
        file: &str,
        offset: u32,
        ask: impl Fn(&Session, &str, u32) -> Option<T>,
    ) -> Option<T> {
        let index = self.index_of(file)?;
        if !self.value_position(index, offset) {
            return None;
        }
        let source = &self.modules[index].source;
        let at = offset as usize;
        if at > source.len() || !source.is_char_boundary(at) {
            return None;
        }
        let mut probed = source.clone();
        probed.insert_str(at, HOLE);
        let modules: Vec<ModuleData> = self
            .modules
            .iter()
            .enumerate()
            .map(|(module_index, module)| {
                let source = if module_index == index {
                    probed.clone()
                } else {
                    module.source.clone()
                };
                project::reanalyze_source(module, &module.name, &module.path, source)
            })
            .collect();
        let probe = Session::from_modules(modules, self.entry);
        ask(&probe, file, offset + 1)
    }

    /// What a function written here is allowed to do: the enclosing function's
    /// `uses` clause, which the checker holds it to exactly.
    pub fn allowed_effects(&self, file: &str, offset: u32) -> Option<Vec<String>> {
        let index = self.index_of(file)?;
        if let Some(id) = self.fn_at(index, offset) {
            return Some(self.render_effects(&self.checked.world.fn_info(id).declared_effects));
        }
        // A `test` block has no clause to hold it to, so anything the program
        // declares is fair game inside one.
        let module_id = module_id(index);
        let module = &self.modules[index].lowered.module;
        let in_test = self.checked.world.tests.iter().any(|info| {
            info.module == module_id && {
                let span = module.expr(info.body).span;
                span.start <= offset && offset <= span.end
            }
        });
        in_test.then(|| {
            let mut all: Vec<String> = self
                .checked
                .world
                .effects
                .all()
                .filter(|id| self.checked.world.effects.is_declared(*id))
                .map(|id| self.checked.world.effects.path(id).to_string())
                .collect();
            all.sort();
            all
        })
    }

    /// Everything nameable at a position: the bindings whose scope covers it,
    /// then what the module and the prelude offer.
    pub fn symbols(&self, file: &str, offset: u32) -> Vec<Symbol> {
        let Some(index) = self.index_of(file) else {
            return Vec::new();
        };
        let module_id = module_id(index);
        let tables = &self.checked.module_tables[index];
        // Innermost first, so a name that shadows another wins the dedup below
        // and reports the type the checker would give it here.
        let mut visible: Vec<&crate::check::Binding> = tables
            .bindings
            .iter()
            .filter(|binding| {
                binding.name != "_"
                    && binding.over.start <= offset
                    && offset <= binding.over.end
                    && binding.visible_from <= offset
            })
            .collect();
        visible.sort_by_key(|binding| binding.over.end - binding.over.start);

        let mut out = Vec::new();
        for binding in visible {
            out.push(Symbol {
                name: binding.name.clone(),
                kind: if binding.is_param {
                    SymbolKind::Parameter
                } else {
                    SymbolKind::Binding
                },
                ty: Some(self.show(&binding.ty)),
                assignable: binding.assignable,
                effects: Vec::new(),
                declared_at: Some(self.locate(index, binding.decl)),
            });
        }
        let info = self.checked.world.module(module_id);
        // An item the parser could not name is registered so its body is
        // checked, under a key nobody can write. Offering it in completion
        // would offer a name that cannot be typed.
        for (name, def) in &info.values {
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            out.push(self.value_symbol(name, def));
        }
        let mut variant_names: Vec<String> = info.variants.keys().cloned().collect();
        variant_names.extend(
            self.checked
                .world
                .prelude_values
                .iter()
                .filter(|(_, def)| matches!(def, ValueDef::Variant(_, _)))
                .map(|(name, _)| name.clone()),
        );
        variant_names.sort();
        variant_names.dedup();
        for name in variant_names {
            let candidates = self.checked.world.bare_variants(module_id, &name);
            let symbol = match candidates.as_slice() {
                [(enm, variant)] => self.variant_symbol(&name, *enm, *variant),
                _ => Symbol {
                    name,
                    kind: SymbolKind::Variant,
                    ty: None,
                    assignable: false,
                    effects: Vec::new(),
                    declared_at: None,
                },
            };
            out.push(symbol);
        }
        for (name, def) in &self.checked.world.prelude_values {
            if matches!(def, ValueDef::Variant(_, _)) {
                continue;
            }
            out.push(self.value_symbol(name, def));
        }
        // The prelude keeps its builtins and its Wizzy-written functions on
        // separate shelves, and this read one of them: `map` and `filter` are
        // written in Wizzy, so nothing that asks what is in scope could see
        // them — including completion, which is how an agent finds its way.
        for (name, set) in &self.checked.world.prelude_fns {
            out.push(self.value_symbol(name, &ValueDef::Fns(set.clone())));
        }
        // A type is nameable too: its constructor is how a struct is made, and
        // completion that cannot offer one is missing the common case.
        for (name, def) in &info.types {
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            out.push(self.type_symbol(name, *def));
        }
        for name in crate::check::world::RESERVED_TYPE_NAMES {
            out.push(Symbol {
                name: (*name).to_string(),
                kind: if matches!(*name, "Option" | "Result" | "ParseError" | "Desc") {
                    SymbolKind::Enum
                } else {
                    SymbolKind::Struct
                },
                ty: None,
                assignable: false,
                effects: Vec::new(),
                declared_at: None,
            });
        }
        for name in info.imports.keys() {
            out.push(Symbol {
                name: name.clone(),
                kind: SymbolKind::Module,
                ty: None,
                assignable: false,
                effects: Vec::new(),
                declared_at: None,
            });
        }
        // Stable by name, keeping the first of each run — which, for bindings,
        // is the innermost.
        let mut seen = std::collections::HashSet::new();
        out.retain(|symbol| seen.insert((symbol.name.clone(), symbol.kind)));
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn value_symbol(&self, name: &str, def: &ValueDef) -> Symbol {
        let world = &self.checked.world;
        let (kind, ty, effects) = match def {
            // An overloaded name is shown by its first candidate; completion
            // offers the name, and the call site is what picks.
            ValueDef::Fns(set) if !set.is_empty() => {
                let id = set[0];
                let info = world.fn_info(id);
                let params: Vec<Ty> = info.params.iter().map(|p| p.ty.clone()).collect();
                (
                    SymbolKind::Function,
                    Some(self.show_fn(id, &Ty::Fn(params, Box::new(info.ret.clone())))),
                    self.render_effects(&info.declared_effects),
                )
            }
            ValueDef::Fns(_) => (SymbolKind::Function, None, Vec::new()),
            ValueDef::Const(id) => (
                SymbolKind::Constant,
                Some(self.show(&self.checked.const_tys[id.0 as usize])),
                Vec::new(),
            ),
            ValueDef::Variant(id, variant) => {
                return self.variant_symbol(name, *id, *variant);
            }
            ValueDef::Builtins(ids) => {
                let shown = ids.first().map(|id| {
                    let sig = world.builtin(*id);
                    self.show(&Ty::Fn(sig.params.clone(), Box::new(sig.ret.clone())))
                });
                (SymbolKind::Builtin, shown, Vec::new())
            }
        };
        Symbol {
            name: name.to_string(),
            kind,
            ty,
            assignable: false,
            effects,
            declared_at: None,
        }
    }

    fn variant_symbol(&self, name: &str, id: crate::check::types::EnumId, variant: u32) -> Symbol {
        let info = self.checked.world.enum_info(id);
        let args: Vec<Ty> = (0..info.generics).map(Ty::Param).collect();
        let result = Ty::Enum(id, args);
        let payload = &info.variants[variant as usize].1;
        let ty = if payload.is_empty() {
            result
        } else {
            Ty::Fn(payload.clone(), Box::new(result))
        };
        Symbol {
            name: name.to_string(),
            kind: SymbolKind::Variant,
            ty: Some(self.show(&ty)),
            assignable: false,
            effects: Vec::new(),
            declared_at: self.openable(info.module, info.name_span),
        }
    }

    fn type_symbol(&self, name: &str, def: crate::check::world::TypeDef) -> Symbol {
        use crate::check::world::TypeDef;
        let world = &self.checked.world;
        // One dispatch. There were two, and the first also cloned the item's
        // doc comment to discard it a line later — [Symbol] has nowhere to put
        // one.
        let (kind, module, span) = match def {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                (SymbolKind::Struct, info.module, info.span)
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                (SymbolKind::Enum, info.module, info.span)
            }
        };
        let declared_at = self
            .module_index(module)
            .map(|module| self.locate(module, span));
        Symbol {
            name: name.to_string(),
            kind,
            ty: None,
            assignable: false,
            effects: Vec::new(),
            declared_at,
        }
    }

    /// What can follow a `.` here: the receiver's own fields, then every
    /// function in scope whose first parameter it fits.
    ///
    /// There are no methods in Wizzy — `x.f(y)` *is* `f(x, y)` — so this is
    /// not a separate namespace to maintain. It is the same UFCS resolution
    /// the checker does, asked one token early.
    pub fn members(&self, file: &str, offset: u32) -> Vec<Symbol> {
        let Some(index) = self.index_of(file) else {
            return Vec::new();
        };
        let source = self.source(file).unwrap_or_default();
        // The cursor sits just after the dot, or after the first characters
        // of the name being typed. Nowhere else is a member position: the
        // nearest dot *anywhere* behind the cursor answered about an
        // expression lines away, and confidently.
        let Some(head) = source.get(..offset.min(source.len() as u32) as usize) else {
            return Vec::new();
        };
        let name = head.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
        let Some(dot) = name.strip_suffix('.').map(|before| before.len() as u32) else {
            return Vec::new();
        };
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let receiver = module
            .exprs
            .iter()
            .enumerate()
            .filter(|(_, expr)| expr.span.end == dot && expr.span.end > expr.span.start)
            .max_by_key(|(_, expr)| expr.span.end - expr.span.start)
            .map(|(i, _)| ast::ExprId(i as u32));
        let Some(ty) = receiver.and_then(|expr| tables.expr_tys.get(&expr)) else {
            return Vec::new();
        };

        let mut out = Vec::new();
        if let Ty::Struct(id, args) = ty {
            let info = self.checked.world.struct_info(*id);
            if !info.is_opaque || info.module == module_id(index) {
                for (name, field) in &info.fields {
                    out.push(Symbol {
                        name: name.clone(),
                        kind: SymbolKind::Binding,
                        ty: Some(self.show(&field.instantiate(args))),
                        assignable: false,
                        effects: Vec::new(),
                        declared_at: None,
                    });
                }
            }
        }
        for symbol in self.symbols(file, offset) {
            if let Some(candidate) = self.dot_candidate(module_id(index), &symbol, ty) {
                out.push(candidate);
            }
        }
        out
    }

    /// The candidate under this name that a dot-call on `receiver` would
    /// reach, described as itself.
    ///
    /// A name carries as many functions as can be told apart by their first
    /// parameter ([ADR-0037](../../../docs/decisions/0037-surface-forks.md) §2),
    /// so asking for "the" first parameter under a name answered for whichever
    /// was declared first: `sound.describe()` was not offered at all when
    /// `describe(Pixel)` came before `describe(Sound)`, and the one that was
    /// offered was shown with the wrong signature.
    fn dot_candidate(
        &self,
        module: crate::check::types::ModuleId,
        symbol: &Symbol,
        receiver: &Ty,
    ) -> Option<Symbol> {
        let world = &self.checked.world;
        match symbol.kind {
            SymbolKind::Function => {
                // The candidates are the ones a call here could reach: this
                // module's, then the prelude's. Searching `world.fns` by name
                // offered a function from another module that the checker then
                // refuses — and printed its signature, which for a private
                // function is not the reader's to see.
                let id = world
                    .module(module)
                    .values
                    .get(&symbol.name)
                    .map(|def| def.fns().to_vec())
                    .unwrap_or_default()
                    .into_iter()
                    .chain(
                        world
                            .prelude_fns
                            .get(&symbol.name)
                            .cloned()
                            .unwrap_or_default(),
                    )
                    .find(|id| {
                        world
                            .fn_info(*id)
                            .params
                            .first()
                            .is_some_and(|p| matches(&p.ty, receiver))
                    })?;
                let info = world.fn_info(id);
                let params: Vec<Ty> = info.params.iter().map(|p| p.ty.clone()).collect();
                Some(Symbol {
                    ty: Some(self.show_fn(id, &Ty::Fn(params, Box::new(info.ret.clone())))),
                    effects: self.render_effects(&info.declared_effects),
                    ..symbol.clone()
                })
            }
            SymbolKind::Builtin => {
                let sig = world.builtins.iter().find(|b| {
                    b.name == symbol.name && b.params.first().is_some_and(|t| matches(t, receiver))
                })?;
                Some(Symbol {
                    ty: Some(self.show(&Ty::Fn(sig.params.clone(), Box::new(sig.ret.clone())))),
                    ..symbol.clone()
                })
            }
            _ => None,
        }
    }

    /// Where the name under a position was written.
    pub fn definition(&self, file: &str, offset: u32) -> Option<Location> {
        let index = self.index_of(file)?;
        if let Some((id, field, _)) = self.callable_field_at(index, offset) {
            return self.field_location(id, field);
        }
        if let Some(target) = self.callee_at(index, offset)
            && let Some(location) = self.target_location(target)
        {
            return Some(location);
        }
        let tables = &self.checked.module_tables[index];
        if let Some(pat) = self.pat_at(index, offset) {
            let (module, span) = match tables.pat_res.get(&pat) {
                Some(PatRes::Variant { enm, .. }) => {
                    let info = self.checked.world.enum_info(*enm);
                    (info.module, info.name_span)
                }
                Some(PatRes::Struct { id, .. }) => {
                    let info = self.checked.world.struct_info(*id);
                    (info.module, info.name_span)
                }
                _ => return None,
            };
            return self
                .module_index(module)
                .map(|module| self.locate(module, span));
        }
        let expr = self.expr_at(index, offset)?;
        match tables.name_res.get(&expr)? {
            NameRes::Local(_) => {
                let name = match &self.modules[index].lowered.module.expr(expr).kind {
                    ast::ExprKind::Name(name) => name.clone(),
                    _ => return None,
                };

                let span = tables
                    .bindings
                    .iter()
                    .filter(|b| b.name == name && b.decl.start <= offset && b.over.end >= offset)
                    .map(|b| b.decl)
                    .next_back()?;
                Some(self.locate(index, span))
            }
            NameRes::Fn(id) => {
                let info = self.checked.world.fn_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.name_span))
            }
            NameRes::Const(id) => {
                let info = self.checked.world.const_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.name_span))
            }
            NameRes::StructCtor(id) => {
                let info = self.checked.world.struct_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.name_span))
            }
            NameRes::Variant(id, _) => {
                let info = self.checked.world.enum_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.name_span))
            }
            NameRes::Capture(_) | NameRes::Builtin(_) => None,
        }
    }

    pub fn hover(&self, file: &str, offset: u32) -> Option<Hover> {
        let index = self.index_of(file)?;
        if let Some((id, field, ty)) = self.callable_field_at(index, offset) {
            let info = self.checked.world.struct_info(id);
            let name = &info.fields[field as usize].0;
            return Some(Hover {
                what: format!("field {}.{name}", info.name),
                ty: Some(self.show(&ty)),
                effects: Vec::new(),
                docs: String::new(),
                span: self.field_location(id, field),
            });
        }
        match self.callee_at(index, offset) {
            Some(CallTarget::Fn(id)) => {
                let info = self.checked.world.fn_info(id);
                let params: Vec<Ty> = info.params.iter().map(|p| p.ty.clone()).collect();
                return Some(Hover {
                    what: format!("fn {}", info.name),
                    ty: Some(self.show_fn(id, &Ty::Fn(params, Box::new(info.ret.clone())))),
                    effects: self.render_effects(&info.declared_effects),
                    docs: info.docs.clone(),
                    span: self.openable(info.module, info.span),
                });
            }
            Some(CallTarget::StructCtor(id)) => {
                let info = self.checked.world.struct_info(id);
                let fields: Vec<Ty> = info.fields.iter().map(|(_, ty)| ty.clone()).collect();
                let made = Ty::Struct(id, Vec::new());
                return Some(Hover {
                    what: format!("struct {}", info.name),
                    ty: Some(self.show(&Ty::Fn(fields, Box::new(made)))),
                    effects: Vec::new(),
                    docs: info.docs.clone(),
                    span: self.openable(info.module, info.span),
                });
            }
            Some(CallTarget::Variant(id, index)) => {
                let info = self.checked.world.enum_info(id);
                let (name, payload) = &info.variants[index as usize];
                return Some(Hover {
                    what: format!("{}.{name}", info.name),
                    ty: Some(
                        self.show(&Ty::Fn(payload.clone(), Box::new(Ty::Enum(id, Vec::new())))),
                    ),
                    effects: Vec::new(),
                    docs: info.docs.clone(),
                    span: self.openable(info.module, info.span),
                });
            }
            _ => {}
        }
        let tables = &self.checked.module_tables[index];
        let module = &self.modules[index].lowered.module;
        // A name in a `let` or a match arm is a *pattern*: hovering one is the
        // commonest hover there is, and the enclosing block is not an answer.
        if let Some(pat) = self.pat_at(index, offset)
            && let Some(ty) = tables.pat_tys.get(&pat)
            && self
                .expr_at(index, offset)
                .is_none_or(|expr| narrower(module.pat(pat).span, module.expr(expr).span))
        {
            let (what, docs, span) = match tables.pat_res.get(&pat) {
                Some(PatRes::Variant { enm, variant }) => {
                    let info = self.checked.world.enum_info(*enm);
                    (
                        format!("{}.{}", info.name, info.variants[*variant as usize].0),
                        info.docs.clone(),
                        self.openable(info.module, info.name_span),
                    )
                }
                Some(PatRes::Struct { id, .. }) => {
                    let info = self.checked.world.struct_info(*id);
                    (
                        format!("struct {}", info.name),
                        info.docs.clone(),
                        self.openable(info.module, info.name_span),
                    )
                }
                _ => (
                    "binding".to_string(),
                    String::new(),
                    Some(self.locate(index, module.pat(pat).span)),
                ),
            };
            return Some(Hover {
                what,
                ty: Some(self.show(ty)),
                effects: Vec::new(),
                docs,
                span,
            });
        }
        let expr = self.expr_at(index, offset)?;
        // The narrowest expression is not always the one with a type: a
        // direct call's callee has none of its own, so widen until something
        // does rather than answering nothing.
        // A marked type is not an answer — `{error}` says only that the
        // compiler already complained, which the diagnostic said better — so
        // widening continues past one. An enclosing expression usually has a
        // real type, and where nothing does, hover says nothing.
        let ty = self
            .widening(index, offset)
            .filter_map(|expr| tables.expr_tys.get(&expr))
            .find(|ty| !matches!(ty, Ty::Error))
            .map(|ty| self.show_at(index, offset, ty));
        let (what, effects, docs) = match tables.name_res.get(&expr) {
            Some(NameRes::Fn(id)) => {
                let info = self.checked.world.fn_info(*id);
                (
                    format!("fn {}", info.name),
                    self.render_effects(&info.declared_effects),
                    info.docs.clone(),
                )
            }
            Some(NameRes::Local(_)) => ("binding".to_string(), Vec::new(), String::new()),
            Some(NameRes::Capture(_)) => ("capture".to_string(), Vec::new(), String::new()),
            Some(NameRes::Const(id)) => {
                let info = self.checked.world.const_info(*id);
                (
                    format!("const {}", info.name),
                    Vec::new(),
                    info.docs.clone(),
                )
            }
            Some(NameRes::StructCtor(id)) => {
                let info = self.checked.world.struct_info(*id);
                (info.name.clone(), Vec::new(), info.docs.clone())
            }
            Some(NameRes::Variant(id, variant)) => {
                let info = self.checked.world.enum_info(*id);
                (
                    format!("{}.{}", info.name, info.variants[*variant as usize].0),
                    Vec::new(),
                    info.docs.clone(),
                )
            }
            _ => ("expression".to_string(), Vec::new(), String::new()),
        };
        let span = self.modules[index].lowered.module.expr(expr).span;
        Some(Hover {
            what,
            ty,
            effects,
            docs,
            span: Some(self.locate(index, span)),
        })
    }

    /// Every `???` in the program, with what belongs there.
    pub fn holes(&self) -> Vec<HoleAt> {
        let mut out = Vec::new();
        for index in 0..self.modules.len() {
            for hole in self.checked.module_tables[index].holes.clone() {
                out.push(self.describe_hole(index, &hole));
            }
        }
        out
    }

    /// The hole at a position, if the cursor is on one.
    /// The hole at this position, whether or not one is written there.
    pub fn fits(&self, file: &str, offset: u32) -> Option<HoleAt> {
        self.written_hole(file, offset)
            .map(|(hole, _)| hole)
            .or_else(|| self.hole_at(file, offset))
    }

    fn written_hole(&self, file: &str, offset: u32) -> Option<(HoleAt, Ty)> {
        let index = self.index_of(file)?;
        let hole = self.checked.module_tables[index]
            .holes
            .iter()
            .find(|hole| hole.span.start <= offset && offset <= hole.span.end)?
            .clone();
        Some((self.describe_hole(index, &hole), hole.ty))
    }

    /// What a `???` at this position needs to be filled — types, scope, and
    /// the declarations that bear on it.
    pub fn context_for(&self, file: &str, offset: u32) -> Option<HoleContext> {
        // A probed hole lives in a throwaway session, and its type names that
        // session's declarations — so the context is assembled *there*, where
        // the type and the world agree, rather than carried across.
        match self.written_context(file, offset) {
            Some(context) => Some(context),
            None => self.probe(file, offset, Session::written_context),
        }
    }

    fn written_context(&self, file: &str, offset: u32) -> Option<HoleContext> {
        let index = self.index_of(file)?;
        let (hole, ty) = self.written_hole(file, offset)?;
        let enclosing = self
            .fn_at(index, offset)
            .and_then(|id| self.fn_definition(id));

        let mut related: Vec<Definition> = Vec::new();
        let mut seen_types = BTreeSet::new();
        // The type that belongs here, and the types its fields are built from
        // — a reader needs the shape, not the whole graph.
        for id in referenced_types(&ty) {
            self.push_type(module_id(index), id, &mut related, &mut seen_types);
        }
        // And whatever could fill it: a candidate is no use without its shape.
        let mut seen: BTreeSet<String> = related.iter().map(|def| def.what.clone()).collect();
        for fit in &hole.fits {
            let name = fit.text.split('(').next().unwrap_or(&fit.text).to_string();
            if let Some(def) = self.named_definition(index, &name)
                && seen.insert(def.what.clone())
            {
                related.push(def);
            }
        }
        Some(HoleContext {
            hole,
            enclosing,
            related,
        })
    }

    fn fn_definition(&self, id: crate::check::types::FnId) -> Option<Definition> {
        let info = self.checked.world.fn_info(id);
        let params: Vec<Ty> = info.params.iter().map(|p| p.ty.clone()).collect();
        Some(Definition {
            what: format!("fn {}", info.name),
            signature: self.show_fn(id, &Ty::Fn(params, Box::new(info.ret.clone()))),
            docs: info.docs.clone(),
            at: self.openable(info.module, info.name_span),
        })
    }

    fn push_type(
        &self,
        observer: crate::check::types::ModuleId,
        id: crate::check::types::StructId,
        out: &mut Vec<Definition>,
        seen: &mut BTreeSet<u32>,
    ) {
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if !seen.insert(id.0) {
                continue;
            }
            let info = self.checked.world.struct_info(id);
            let sealed = info.is_opaque && info.module != observer;
            let what = format!(
                "{}{} {}",
                if info.is_opaque { "opaque " } else { "" },
                if info.is_resource {
                    "resource"
                } else {
                    "struct"
                },
                info.name
            );
            let fields: Vec<String> = if sealed {
                Vec::new()
            } else {
                info.fields
                    .iter()
                    .map(|(name, ty)| format!("    {name}: {}", self.show(ty)))
                    .collect()
            };
            let nested: Vec<StructId> = if sealed {
                Vec::new()
            } else {
                info.fields
                    .iter()
                    .flat_map(|(_, ty)| referenced_types(ty))
                    .collect()
            };
            out.push(Definition {
                what,
                signature: if sealed {
                    String::new()
                } else {
                    format!("{{\n{}\n}}", fields.join("\n"))
                },
                docs: info.docs.clone(),
                at: self.openable(info.module, info.name_span),
            });
            pending.extend(nested.into_iter().rev());
        }
    }

    /// The declaration a name refers to, when it is one this query can show.
    fn named_definition(&self, index: usize, name: &str) -> Option<Definition> {
        let module = module_id(index);
        let world = &self.checked.world;
        let def = world
            .module(module)
            .values
            .get(name)
            .or_else(|| world.prelude_values.get(name))?;
        let id = def.sole_fn().or_else(|| def.fns().first().copied())?;
        self.fn_definition(id)
    }

    fn describe_hole(&self, index: usize, hole: &crate::check::Hole) -> HoleAt {
        let file = self.modules[index].path.clone();
        let offset = hole.span.start;
        let allowed = self.allowed_effects(&file, offset).unwrap_or_default();
        let in_scope = self.symbols(&file, offset);
        HoleAt {
            at: self.locate(index, hole.span),
            expected: self.show(&hole.ty),
            fits: self.rank_fits(
                index,
                &hole.ty,
                &in_scope,
                &allowed,
                self.fn_at(index, offset),
            ),
            allowed_effects: allowed,
            in_scope,
        }
    }

    /// GHC's shape, with Wizzy's extra question: a candidate whose effects the
    /// enclosing clause does not allow is not a fit, however well it types.
    fn rank_fits(
        &self,
        index: usize,
        expected: &Ty,
        in_scope: &[Symbol],
        allowed: &[String],
        enclosing: Option<FnId>,
    ) -> Vec<Fit> {
        // Filling a hole with a call to the function it is in is a suggestion
        // nobody wanted.
        let itself = enclosing.map(|id| self.checked.world.fn_info(id).name.clone());
        let mut exact = Vec::new();
        let mut refine = Vec::new();
        for symbol in in_scope {
            let Some(shown) = &symbol.ty else { continue };
            if itself.as_deref() == Some(symbol.name.as_str()) {
                continue;
            }
            if symbol
                .effects
                .iter()
                .any(|effect| !allowed.iter().any(|ok| effect == ok))
            {
                continue;
            }
            let Some(ty) = self.lookup_ty(index, symbol) else {
                continue;
            };
            if matches(&ty, expected) {
                exact.push(Fit {
                    text: symbol.name.clone(),
                    kind: "exact",
                    ty: shown.clone(),
                    effects: symbol.effects.clone(),
                });
                continue;
            }
            // A refinement fit is one call away, and only worth offering while
            // the call is small enough to read.
            if let Ty::Fn(params, ret) = &ty
                && params.len() <= 2
                && matches(ret, expected)
            {
                let holes: Vec<&str> = params.iter().map(|_| "_").collect();
                // Fewer arguments first, then fewer effects: the smallest and
                // quietest thing that would work.
                refine.push((
                    (params.len(), symbol.effects.len()),
                    Fit {
                        text: format!("{}({})", symbol.name, holes.join(", ")),
                        kind: "refine",
                        ty: shown.clone(),
                        effects: symbol.effects.clone(),
                    },
                ));
            }
        }
        exact.sort_by(|a, b| a.text.cmp(&b.text));
        refine.sort_by(|a, b| (a.0, &a.1.text).cmp(&(b.0, &b.1.text)));
        exact
            .into_iter()
            .chain(refine.into_iter().map(|(_, fit)| fit))
            .take(20)
            .collect()
    }

    /// The type behind a symbol, as the checker knows it rather than as it was
    /// rendered.
    fn lookup_ty(&self, index: usize, symbol: &Symbol) -> Option<Ty> {
        let world = &self.checked.world;
        match symbol.kind {
            SymbolKind::Binding | SymbolKind::Parameter => {
                let at = symbol.declared_at.as_ref()?;
                let index = self.index_of(&at.file)?;
                self.checked.module_tables[index]
                    .bindings
                    .iter()
                    .find(|b| b.decl == at.span)
                    .map(|b| b.ty.clone())
            }
            SymbolKind::Function => world.fns.iter().find(|f| f.name == symbol.name).map(|f| {
                Ty::Fn(
                    f.params.iter().map(|p| p.ty.clone()).collect(),
                    Box::new(f.ret.clone()),
                )
            }),
            SymbolKind::Constant => world
                .consts
                .iter()
                .position(|c| c.name == symbol.name)
                .map(|index| self.checked.const_tys[index].clone()),
            SymbolKind::Variant => {
                let candidates = world.bare_variants(module_id(index), &symbol.name);
                let [(enm, variant)] = candidates.as_slice() else {
                    return None;
                };
                let info = world.enum_info(*enm);
                let args: Vec<Ty> = (0..info.generics).map(Ty::Param).collect();
                let result = Ty::Enum(*enm, args);
                let payload = &info.variants[*variant as usize].1;
                Some(if payload.is_empty() {
                    result
                } else {
                    Ty::Fn(payload.clone(), Box::new(result))
                })
            }
            _ => None,
        }
    }

    /// What every function in the program can do.
    pub fn effects(&self) -> Vec<FnEffects> {
        let world = &self.checked.world;
        let mut rows: Vec<FnEffects> = world
            .fns
            .iter()
            .enumerate()
            .filter(|(_, info)| !world.is_prelude(info.module))
            .map(|(index, info)| {
                let found = &self.checked.effects.fns[index];
                let effects = self.render_effects(&world.effects.canonical(&found.ground));
                let declared = self.render_effects(&info.declared_effects);
                let mut behavior: Vec<String> = found
                    .facets
                    .iter()
                    .map(|facet| facet.name().to_string())
                    .collect();
                behavior.sort();
                let mut origins: Vec<CaptureOrigin> = found
                    .origins
                    .iter()
                    .map(|origin| CaptureOrigin {
                        module: world
                            .effects
                            .owner(origin.effect)
                            .map(|owner| world.module(owner).name.clone())
                            .unwrap_or_else(|| "std".to_string()),
                        effect: world.effects.path(origin.effect).to_string(),
                        provenance: origin.provenance.name().to_string(),
                    })
                    .collect();
                origins.sort_by(|a, b| {
                    (&a.module, &a.effect, &a.provenance).cmp(&(
                        &b.module,
                        &b.effect,
                        &b.provenance,
                    ))
                });
                FnEffects {
                    module: world.module(info.module).name.clone(),
                    function: info.name.clone(),
                    is_pub: info.is_pub,
                    reserved: declared
                        .iter()
                        .filter(|effect| !effects.contains(effect))
                        .cloned()
                        .collect(),
                    declared: info.uses_span.map(|_| declared),
                    behavior,
                    unknown: found.unknown,
                    origins,
                    effects,
                    forwards: found
                        .params
                        .iter()
                        .filter_map(|p| info.params.get(*p as usize).and_then(|s| s.label.clone()))
                        .collect(),
                    cleanup_forwards: found
                        .cleanup_params
                        .iter()
                        .filter_map(|param| info.generic_names.get(*param as usize).cloned())
                        .collect(),
                }
            })
            .collect();
        rows.sort_by(|a, b| {
            (&a.module, &a.function, a.effects.len()).cmp(&(
                &b.module,
                &b.function,
                b.effects.len(),
            ))
        });
        rows
    }

    /// The canonical formatting of a file, or the diagnostic that stopped it.
    pub fn format(&self, file: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        let index = self.index_of(file)?;
        Some(crate::fmt::format(&self.modules[index].source))
    }

    /// What a call target is, as a value.
    fn target_type(&self, target: CallTarget) -> Option<Ty> {
        let world = &self.checked.world;
        match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                Some(Ty::Fn(
                    info.params.iter().map(|p| p.ty.clone()).collect(),
                    Box::new(info.ret.clone()),
                ))
            }
            CallTarget::StructCtor(id) => {
                let info = world.struct_info(id);
                Some(Ty::Fn(
                    info.fields.iter().map(|(_, ty)| ty.clone()).collect(),
                    Box::new(Ty::Struct(id, Vec::new())),
                ))
            }
            CallTarget::Variant(id, index) => {
                let info = world.enum_info(id);
                Some(Ty::Fn(
                    info.variants[index as usize].1.clone(),
                    Box::new(Ty::Enum(id, Vec::new())),
                ))
            }
            CallTarget::Builtin(id) => {
                let sig = world.builtin(id);
                Some(Ty::Fn(sig.params.clone(), Box::new(sig.ret.clone())))
            }
            CallTarget::Value => None,
        }
    }

    fn target_location(&self, target: CallTarget) -> Option<Location> {
        let world = &self.checked.world;
        // A jump lands on the name, not on the whole declaration.
        let (module, span) = match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                (info.module, info.name_span)
            }
            CallTarget::StructCtor(id) => {
                let info = world.struct_info(id);
                (info.module, info.name_span)
            }
            CallTarget::Variant(id, _) => {
                let info = world.enum_info(id);
                (info.module, info.name_span)
            }
            CallTarget::Builtin(_) | CallTarget::Value => return None,
        };
        // Nothing in the prelude is at a path an editor could open, and a
        // location that cannot be opened is worse than no location.
        self.openable(module, span)
    }

    /// Where something is, when it is somewhere a reader can open.
    fn openable(&self, module: crate::check::types::ModuleId, span: Span) -> Option<Location> {
        let index = self.module_index(module)?;
        (!self.modules[index].is_prelude()).then(|| self.locate(index, span))
    }

    fn module_index(&self, id: crate::check::types::ModuleId) -> Option<usize> {
        let index = id.0 as usize;
        index
            .checked_sub(crate::check::world::STD_MODULES)
            .filter(|i| *i < self.modules.len())
    }

    fn show(&self, ty: &Ty) -> String {
        display(ty, &self.checked.world)
    }

    /// A type rendered with the parameter names in scope where it was written.
    fn show_at(&self, index: usize, offset: u32, ty: &Ty) -> String {
        match self.fn_at(index, offset) {
            Some(id) => self.show_fn(id, ty),
            None => self.show(ty),
        }
    }

    /// A type rendered with the parameter names of the function it belongs to.
    ///
    /// A type parameter is an index in the IR and a name in the source; a
    /// query that hands back the index is handing back what the IR lost.
    fn show_fn(&self, id: crate::check::types::FnId, ty: &Ty) -> String {
        display(
            ty,
            &crate::check::types::WithParams {
                names: &self.checked.world,
                params: &self.checked.world.fn_info(id).generic_names,
            },
        )
    }

    fn render_effects(&self, set: &crate::check::effects::EffectSet) -> Vec<String> {
        let mut names: BTreeSet<String> = BTreeSet::new();
        for id in set.iter() {
            names.insert(self.checked.world.effects.path(id).to_string());
        }
        names.into_iter().collect()
    }
}

/// Where a user module sits in the world's numbering: the std modules come
/// first, so a source file's index is offset past them.
fn module_id(index: usize) -> crate::check::types::ModuleId {
    crate::check::types::ModuleId((index + crate::check::world::STD_MODULES) as u32)
}

/// Every diagnostic in a checked program, syntax first: a file that does not
/// parse gets no type errors, because they would be about a tree nobody wrote.
///
/// Free of `Session` so the CLI can answer with the same code rather than a
/// second rendering that drifts.
pub fn diagnostics_of(modules: &[ModuleData], checked: &Checked) -> Vec<FileDiagnostic> {
    let mut all = Vec::new();
    for (index, module) in modules.iter().enumerate() {
        // Both halves, always. A file that does not parse still elaborates —
        // that is what the resilient parser and the marked core are for
        // ([ADR-0029](../../../docs/decisions/0029-marked-core.md)) — and holding
        // the semantic diagnostics back meant one missing bracket hid every
        // type error in the file, while `wzi serve` answered about them
        // happily. A frontend that knows less than the query behind it is the
        // drift the query API exists to prevent.
        let mut found = module.syntax_diagnostics();
        found.extend(checked.module_tables[index].diagnostics.iter().cloned());
        found.sort_by_key(|d| (d.span.start, d.span.end));
        let lines = LineIndex::new(&module.source);
        for diagnostic in found {
            all.push(FileDiagnostic {
                file: module.path.clone(),
                start: at(&lines, diagnostic.span.start),
                end: at(&lines, diagnostic.span.end),
                diagnostic,
            });
        }
    }
    all
}

/// Diagnostics as SARIF 2.1.0, for code scanning and CI interop.
///
/// SARIF is an interchange format, never the internal model: this renders the
/// same diagnostics every other frontend gets, and nothing is computed here
/// that a `Diagnostic` did not already carry.
pub fn sarif(found: &[FileDiagnostic], sources: &[(String, String)]) -> serde_json::Value {
    sarif_log(
        sarif_driver(sarif_rules(found)),
        sarif_results(found, sources),
        None,
    )
}

/// A failure to run at all, as SARIF.
///
/// SARIF has a place for this — an invocation that was not successful, with a
/// notification saying why. A CI consumer that gets prose on stderr instead has
/// nothing to show and no way to tell this apart from a clean run.
pub fn sarif_failure(code: &str, message: &str) -> serde_json::Value {
    let notification = serde_json::json!({
        "descriptor": { "id": code },
        "level": "error",
        "message": { "text": message },
    });
    sarif_log(sarif_driver(Vec::new()), Vec::new(), Some(notification))
}

fn sarif_driver(rules: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({
        "name": "wzi",
        "version": env!("CARGO_PKG_VERSION"),
        "informationUri": "https://github.com/wizards-ecosystem/wizards-ink",
        "rules": rules,
    })
}

fn sarif_log(
    driver: serde_json::Value,
    results: Vec<serde_json::Value>,
    failure: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut run = serde_json::json!({
        "tool": { "driver": driver },
        "results": results,
    });
    if let Some(notification) = failure {
        run["invocations"] = serde_json::json!([{
            "executionSuccessful": false,
            "toolExecutionNotifications": [notification],
        }]);
    }
    serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [run],
    })
}

fn sarif_rules(found: &[FileDiagnostic]) -> Vec<serde_json::Value> {
    let mut rules: Vec<serde_json::Value> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for entry in found {
        if seen.insert(entry.diagnostic.code) {
            // The one-line summary is the first line of the long-form
            // explanation when there is one, and the code itself when there is
            // not. Nothing here invents a description or a link.
            let explanation = crate::explain::explain(entry.diagnostic.code);
            let summary = explanation
                .and_then(|text| text.lines().next())
                .unwrap_or(entry.diagnostic.code);
            let mut rule = serde_json::json!({
                "id": entry.diagnostic.code,
                "name": entry.diagnostic.code,
                "shortDescription": { "text": summary },
            });
            if let Some(text) = explanation {
                rule["fullDescription"] = serde_json::json!({ "text": text });
            }
            rules.push(rule);
        }
    }
    rules
}

fn sarif_results(found: &[FileDiagnostic], sources: &[(String, String)]) -> Vec<serde_json::Value> {
    found
        .iter()
        .map(|entry| {
            let lines = LineIndex::new(source_of(sources, &entry.file));
            // SARIF requires a fix to carry the change it would make. The
            // edits were already in hand; sending only the description made
            // every run invalid.
            let fixes: Vec<serde_json::Value> = entry
                .diagnostic
                .fixits
                .iter()
                .filter(|fix| !fix.edits.is_empty())
                .map(|fix| {
                    let replacements: Vec<serde_json::Value> = fix
                        .edits
                        .iter()
                        .map(|edit| {
                            let start = at(&lines, edit.span.start);
                            let end = at(&lines, edit.span.end);
                            serde_json::json!({
                                "deletedRegion": {
                                    "startLine": start.line + 1,
                                    "startColumn": start.column + 1,
                                    "endLine": end.line + 1,
                                    "endColumn": end.column + 1,
                                },
                                "insertedContent": { "text": edit.replacement },
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "description": { "text": fix.message },
                        "artifactChanges": [{
                            "artifactLocation": { "uri": file_uri(&entry.file) },
                            "replacements": replacements,
                        }],
                    })
                })
                .collect();
            serde_json::json!({
                "ruleId": entry.diagnostic.code,
                "level": match entry.diagnostic.severity {
                    crate::diagnostics::Severity::Error => "error",
                    crate::diagnostics::Severity::Warning => "warning",
                },
                "message": { "text": entry.diagnostic.message },
                "fixes": fixes,
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": { "uri": file_uri(&entry.file) },
                        // SARIF counts from one; everything else here counts
                        // from zero, so the conversion happens once, here.
                        "region": {
                            "startLine": entry.start.line + 1,
                            "startColumn": entry.start.column + 1,
                            "endLine": entry.end.line + 1,
                            "endColumn": entry.end.column + 1,
                        },
                    },
                }],
            })
        })
        .collect()
}

/// Whether a candidate type would satisfy an expected one. A type parameter in
/// the candidate stands for anything, because instantiating it is free.
fn matches(candidate: &Ty, expected: &Ty) -> bool {
    match (candidate, expected) {
        (Ty::Param(_), _) | (_, Ty::Param(_)) | (Ty::Error, _) | (_, Ty::Error) => true,
        (Ty::List(a), Ty::List(b))
        | (Ty::Set(a), Ty::Set(b))
        | (Ty::Deque(a), Ty::Deque(b))
        | (Ty::Heap(a), Ty::Heap(b))
        | (Ty::Task(a), Ty::Task(b))
        | (Ty::Chan(a), Ty::Chan(b)) => matches(a, b),
        (Ty::Map(ak, av), Ty::Map(bk, bv)) => matches(ak, bk) && matches(av, bv),
        (Ty::Tuple(a), Ty::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| matches(a, b))
        }
        (Ty::Fn(ap, ar), Ty::Fn(bp, br)) => {
            ap.len() == bp.len() && ap.iter().zip(bp).all(|(a, b)| matches(a, b)) && matches(ar, br)
        }
        (Ty::Struct(a, aa), Ty::Struct(b, ba)) => {
            a == b && aa.len() == ba.len() && aa.iter().zip(ba).all(|(a, b)| matches(a, b))
        }
        (Ty::Enum(a, aa), Ty::Enum(b, ba)) => {
            a == b && aa.len() == ba.len() && aa.iter().zip(ba).all(|(a, b)| matches(a, b))
        }
        _ => candidate == expected,
    }
}

/// SARIF wants a URI, and a Windows path is not one.
fn file_uri(path: &str) -> String {
    if path.starts_with("file://") {
        return path.to_string();
    }
    let slashed = path.replace('\\', "/");
    // Every character outside the URI path's unreserved set, not just the
    // space. A `#` ends the path and starts a fragment, so a directory named
    // `#hash` truncated the URI at it and any conformant reader saw a different
    // file; `?` starts a query, and a literal `%` in a name made `%20` decode
    // back to a space. RFC 8089 and RFC 3986 §3.3.
    let encoded: String = slashed
        .chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' | '_' | '~' | '/' | ':' => c.to_string(),
            other => {
                let mut bytes = [0u8; 4];
                other
                    .encode_utf8(&mut bytes)
                    .bytes()
                    .map(|b| format!("%{b:02X}"))
                    .collect()
            }
        })
        .collect();
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else if encoded.len() > 1 && encoded.as_bytes()[1] == b':' {
        format!("file:///{encoded}")
    } else {
        encoded
    }
}

fn source_of<'a>(sources: &'a [(String, String)], file: &str) -> &'a str {
    sources
        .iter()
        .find(|(path, _)| project::same_file(path, file))
        .map(|(_, text)| text.as_str())
        .unwrap_or_default()
}

fn narrower(a: Span, b: Span) -> bool {
    a.end - a.start <= b.end - b.start
}

/// An offset a position may be asked about: inside the file, and where a
/// character starts.
///
/// `LineIndex` panics on anything else, and an editor asks about the position
/// after the last character every time the cursor sits at the end of a line.
/// One of those took the whole language server down with it.
fn inside(source: &str, offset: u32) -> Option<()> {
    let at = offset as usize;
    (at <= source.len() && source.is_char_boundary(at)).then_some(())
}

/// An offset that is really on the line it was asked about.
///
/// `LineIndex::offset` is the start of the line plus the column, with nothing
/// checking the line is that long, so a column past the end lands on a later
/// line and every query answers confidently about the wrong thing.
fn on_line(source: &str, lines: &LineIndex, line: u32, offset: TextSize) -> Option<u32> {
    let offset = u32::from(offset);
    inside(source, offset)?;
    (lines.line_col(TextSize::new(offset)).line == line).then_some(offset)
}

fn at(lines: &LineIndex, offset: u32) -> At {
    let pos = lines.line_col(TextSize::new(offset));
    match lines.to_wide(line_index::WideEncoding::Utf32, pos) {
        Some(wide) => At {
            line: wide.line,
            column: wide.col,
        },
        None => At {
            line: pos.line,
            column: pos.col,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                while let Ty::List(inner) = ty {
                    ty = *inner;
                }
            })
            .expect("small-stack API worker starts")
            .join()
            .expect("type reference discovery stays off the host stack");
    }
}
