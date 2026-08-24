//! The compiler as a queryable service.
//!
//! Traditional compilers serve one client: a human running a batch build.
//! Wizzy's assumes five — human, IDE, CI, static analyzer, and agent — and
//! every one of them is a thin frontend over the queries here
//! ([docs/design/compiler-architecture.md]). Nothing in this module derives a
//! fact of its own: it reads what the checker already knew, which is the rule
//! that keeps the CLI, the LSP, and the MCP server from drifting apart.

use std::collections::BTreeSet;
use std::path::Path;

use line_index::{LineIndex, TextSize};
use serde::Serialize;

use crate::ast::{self, ExprId};
use crate::check::types::{FnId, Ty, display};
use crate::check::world::ValueDef;
use crate::check::{CallTarget, Checked, NameRes};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};
use crate::span::Span;

/// One open program: its sources, and everything the checker learned.
pub struct Session {
    pub modules: Vec<ModuleData>,
    pub checked: Checked,
    pub entry: usize,
}

/// A point in a file, as an editor thinks of it.
#[derive(Clone, Copy, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
pub struct FileDiagnostic {
    pub file: String,
    pub start: At,
    pub end: At,
    #[serde(flatten)]
    pub diagnostic: Diagnostic,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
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
    pub effects: Vec<String>,
    /// Parameters this function forwards its callers' effects through.
    pub forwards: Vec<String>,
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
    pub fn open(entry: &Path) -> Result<Session, String> {
        let modules = project::load_program(entry)?;
        Ok(Session::from_modules(modules, 0))
    }

    /// Opens a whole project directory.
    pub fn open_project(root: &Path) -> Result<Session, String> {
        let (modules, entry) = project::load_project(root)?;
        Ok(Session::from_modules(modules, entry))
    }

    pub fn from_modules(modules: Vec<ModuleData>, entry: usize) -> Session {
        let checked = project::check_modules(&modules, entry);
        Session {
            modules,
            checked,
            entry,
        }
    }

    /// Re-checks after an edit. The whole program is re-analyzed; the Salsa
    /// spine underneath makes that cheap enough to do on every keystroke, and
    /// keeping one code path is what keeps the answers consistent.
    pub fn edit(&mut self, file: &str, source: String) -> bool {
        let Some(index) = self.index_of(file) else {
            return false;
        };
        let module = &self.modules[index];
        self.modules[index] = project::analyze_source(&module.name, &module.path, source);
        self.checked = project::check_modules(&self.modules, self.entry);
        true
    }

    pub fn index_of(&self, file: &str) -> Option<usize> {
        self.modules
            .iter()
            .position(|m| same_file(&m.path, file) || m.name == file)
    }

    pub fn source(&self, file: &str) -> Option<&str> {
        self.index_of(file).map(|i| self.modules[i].source.as_str())
    }

    // ---- diagnostics ----

    /// Every diagnostic in the program, syntax first: a file that does not
    /// parse gets no type errors, because they would be about a tree nobody
    /// wrote.
    pub fn diagnostics(&self) -> Vec<FileDiagnostic> {
        let mut all = Vec::new();
        for (index, module) in self.modules.iter().enumerate() {
            let mut found = module.syntax_diagnostics();
            if found.is_empty() {
                found.extend(
                    self.checked.module_tables[index]
                        .diagnostics
                        .iter()
                        .cloned(),
                );
                found.sort_by_key(|d| (d.span.start, d.span.end));
            }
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

    // ---- positions ----

    pub fn offset_of(&self, file: &str, line: u32, column: u32) -> Option<u32> {
        let source = self.source(file)?;
        let lines = LineIndex::new(source);
        let offset = lines.offset(line_index::LineCol { line, col: column })?;
        Some(u32::from(offset))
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
        let tables = &self.checked.module_tables[index];
        let module = &self.modules[index].lowered.module;
        let from_pat = self.pat_at(index, offset).and_then(|pat| {
            tables
                .pat_tys
                .get(&pat)
                .map(|ty| (module.pat(pat).span, ty))
        });
        let from_expr = self.expr_at(index, offset).and_then(|expr| {
            tables
                .expr_tys
                .get(&expr)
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
        Some(self.show(ty))
    }

    /// The type this position has to produce. Inside an expression that is the
    /// expression's own checked type — bidirectional checking already unified
    /// the two. At a position that is not inside any expression there is
    /// nothing to answer with until typed holes land in v0.3.
    pub fn expected_type(&self, file: &str, offset: u32) -> Option<String> {
        self.type_at(file, offset)
    }

    /// What a function written here is allowed to do: the enclosing function's
    /// `uses` clause, which the checker holds it to exactly.
    pub fn allowed_effects(&self, file: &str, offset: u32) -> Vec<String> {
        let Some(index) = self.index_of(file) else {
            return Vec::new();
        };
        let Some(id) = self.fn_at(index, offset) else {
            return Vec::new();
        };
        self.render_effects(&self.checked.world.fn_info(id).declared_effects)
    }

    /// Everything nameable at a position: the bindings whose scope covers it,
    /// then what the module and the prelude offer.
    pub fn symbols(&self, file: &str, offset: u32) -> Vec<Symbol> {
        let Some(index) = self.index_of(file) else {
            return Vec::new();
        };
        let module_id = module_id(index);
        let tables = &self.checked.module_tables[index];
        let mut out = Vec::new();
        for binding in &tables.bindings {
            if binding.name == "_"
                || binding.over.start > offset
                || binding.over.end < offset
                || binding.decl.start > offset
            {
                continue;
            }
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
        for (name, def) in &info.values {
            out.push(self.value_symbol(name, def));
        }
        for (name, def) in &self.checked.world.prelude_values {
            out.push(self.value_symbol(name, def));
        }
        for (name, id) in &info.imports {
            out.push(Symbol {
                name: name.clone(),
                kind: SymbolKind::Module,
                ty: None,
                assignable: false,
                effects: Vec::new(),
                declared_at: None,
            });
            let _ = id;
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out.dedup_by(|a, b| a.name == b.name && a.kind == b.kind);
        out
    }

    fn value_symbol(&self, name: &str, def: &ValueDef) -> Symbol {
        let world = &self.checked.world;
        let (kind, ty, effects) = match def {
            ValueDef::Fn(id) => {
                let info = world.fn_info(*id);
                let params: Vec<Ty> = info.params.iter().map(|p| p.ty.clone()).collect();
                (
                    SymbolKind::Function,
                    Some(self.show(&Ty::Fn(params, Box::new(info.ret.clone())))),
                    self.render_effects(&info.declared_effects),
                )
            }
            ValueDef::Const(id) => (
                SymbolKind::Constant,
                Some(self.show(&self.checked.const_tys[id.0 as usize])),
                Vec::new(),
            ),
            ValueDef::Variant(id, _) => (
                SymbolKind::Variant,
                Some(world.enum_info(*id).name.clone()),
                Vec::new(),
            ),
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

    /// Where the name under a position was written.
    pub fn definition(&self, file: &str, offset: u32) -> Option<Location> {
        let index = self.index_of(file)?;
        if let Some(target) = self.callee_at(index, offset)
            && let Some(location) = self.target_location(target)
        {
            return Some(location);
        }
        let expr = self.expr_at(index, offset)?;
        let tables = &self.checked.module_tables[index];
        match tables.name_res.get(&expr)? {
            NameRes::Local(slot) => {
                let name = match &self.modules[index].lowered.module.expr(expr).kind {
                    ast::ExprKind::Name(name) => name.clone(),
                    _ => return None,
                };
                let _ = slot;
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
                Some(self.locate(module, info.span))
            }
            NameRes::Const(id) => {
                let info = self.checked.world.const_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.span))
            }
            NameRes::StructCtor(id) => {
                let info = self.checked.world.struct_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.span))
            }
            NameRes::Variant(id, _) => {
                let info = self.checked.world.enum_info(*id);
                let module = self.module_index(info.module)?;
                Some(self.locate(module, info.span))
            }
            NameRes::Capture(_) | NameRes::Builtin(_) => None,
        }
    }

    pub fn hover(&self, file: &str, offset: u32) -> Option<Hover> {
        let index = self.index_of(file)?;
        if let Some(CallTarget::Fn(id)) = self.callee_at(index, offset) {
            let info = self.checked.world.fn_info(id);
            let params: Vec<Ty> = info.params.iter().map(|p| p.ty.clone()).collect();
            return Some(Hover {
                what: format!("fn {}", info.name),
                ty: Some(self.show(&Ty::Fn(params, Box::new(info.ret.clone())))),
                effects: self.render_effects(&info.declared_effects),
                docs: info.docs.clone(),
                span: self
                    .module_index(info.module)
                    .map(|module| self.locate(module, info.span)),
            });
        }
        let expr = self.expr_at(index, offset)?;
        let tables = &self.checked.module_tables[index];
        let ty = tables.expr_tys.get(&expr).map(|ty| self.show(ty));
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
    pub fn fits(&self, file: &str, offset: u32) -> Option<HoleAt> {
        let index = self.index_of(file)?;
        let hole = self.checked.module_tables[index]
            .holes
            .iter()
            .find(|hole| hole.span.start <= offset && offset <= hole.span.end)?
            .clone();
        Some(self.describe_hole(index, &hole))
    }

    fn describe_hole(&self, index: usize, hole: &crate::check::Hole) -> HoleAt {
        let file = self.modules[index].path.clone();
        let offset = hole.span.start;
        let allowed = self.allowed_effects(&file, offset);
        let in_scope = self.symbols(&file, offset);
        HoleAt {
            at: self.locate(index, hole.span),
            expected: self.show(&hole.ty),
            fits: self.rank_fits(&hole.ty, &in_scope, &allowed, self.fn_at(index, offset)),
            allowed_effects: allowed,
            in_scope,
        }
    }

    /// GHC's shape, with Wizzy's extra question: a candidate whose effects the
    /// enclosing clause does not allow is not a fit, however well it types.
    fn rank_fits(
        &self,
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
            let Some(ty) = self.lookup_ty(symbol) else {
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
    fn lookup_ty(&self, symbol: &Symbol) -> Option<Ty> {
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
            .map(|(index, info)| {
                let found = &self.checked.effects.fns[index];
                FnEffects {
                    module: world.module(info.module).name.clone(),
                    function: info.name.clone(),
                    is_pub: info.is_pub,
                    effects: self.render_effects(&world.effects.canonical(&found.ground)),
                    forwards: found
                        .params
                        .iter()
                        .filter_map(|p| info.params.get(*p as usize).map(|s| s.name.clone()))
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
    pub fn format(&self, file: &str) -> Result<String, Vec<Diagnostic>> {
        let index = self.index_of(file).ok_or_else(|| {
            vec![Diagnostic::error(
                "unknown-file",
                Span::new(0, 0),
                format!("no file `{file}`"),
            )]
        })?;
        crate::fmt::format(&self.modules[index].source)
    }

    fn target_location(&self, target: CallTarget) -> Option<Location> {
        let world = &self.checked.world;
        let (module, span) = match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                (info.module, info.span)
            }
            CallTarget::StructCtor(id) => {
                let info = world.struct_info(id);
                (info.module, info.span)
            }
            CallTarget::Variant(id, _) => {
                let info = world.enum_info(id);
                (info.module, info.span)
            }
            CallTarget::Builtin(_) | CallTarget::Value => return None,
        };
        self.module_index(module).map(|i| self.locate(i, span))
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

/// Diagnostics as SARIF 2.1.0, for code scanning and CI interop.
///
/// SARIF is an interchange format, never the internal model: this renders the
/// same diagnostics every other frontend gets, and nothing is computed here
/// that a `Diagnostic` did not already carry.
pub fn sarif(found: &[FileDiagnostic]) -> serde_json::Value {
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
    let results: Vec<serde_json::Value> = found
        .iter()
        .map(|entry| {
            let fixes: Vec<serde_json::Value> = entry
                .diagnostic
                .fixits
                .iter()
                .map(|fix| serde_json::json!({ "description": { "text": fix.message } }))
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
                        "artifactLocation": { "uri": entry.file.replace('\\', "/") },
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
        .collect();
    serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "wzi",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/limbwizard/wizards-ink",
                    "rules": rules,
                },
            },
            "results": results,
        }],
    })
}

/// Whether a candidate type would satisfy an expected one. A type parameter in
/// the candidate stands for anything, because instantiating it is free.
fn matches(candidate: &Ty, expected: &Ty) -> bool {
    match (candidate, expected) {
        (Ty::Param(_), _) | (_, Ty::Param(_)) | (Ty::Error, _) | (_, Ty::Error) => true,
        (Ty::List(a), Ty::List(b)) | (Ty::Task(a), Ty::Task(b)) | (Ty::Chan(a), Ty::Chan(b)) => {
            matches(a, b)
        }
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

fn at(lines: &LineIndex, offset: u32) -> At {
    let pos = lines.line_col(TextSize::new(offset));
    At {
        line: pos.line,
        column: pos.col,
    }
}

/// Paths reach us from editors in whatever shape the client uses, so compare
/// them the way a filesystem would rather than byte for byte.
fn same_file(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_start_matches("./").to_lowercase();
    norm(a) == norm(b)
}
