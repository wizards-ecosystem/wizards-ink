use std::collections::{HashMap, HashSet};

use crate::ast::{self, BinOp, ExprId, ExprKind, PatId, StrPart, UnOp};
use crate::check::exhaust;
use crate::check::types::*;
use std::collections::BTreeSet;

use crate::check::traits::{self, Trait};
use crate::check::world::{Builtin, ReceiverUse, TypeDef, UfcsCandidates, ValueDef, World};
use crate::check::{
    ArgSource, Binding, BodyInfo, CallRes, CallTarget, CaptureSource, ClosureInfo, IndexKind,
    ModuleTables, NameRes, PatRes, StorageRoot,
};
use crate::diagnostics::{Applicability, Diagnostic, Severity, TextEdit};
use crate::span::Span;

pub fn check_fn_body(
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    fn_id: FnId,
    const_tys: &[Ty],
    tables: &mut ModuleTables,
) {
    let info = world.fn_info(fn_id);
    let generics: Vec<String> = (0..info.generics).map(|i| format!("T{i}")).collect();
    let mut checker = Checker::new(
        world,
        module_id,
        ast,
        const_tys,
        tables,
        generics,
        info.bounds.clone(),
    );
    checker.generic_names = fn_generic_names(ast, info.body, info.span);

    checker.push_body(info.body, info.ret.clone(), false);
    let roots: Vec<u32> = info
        .params
        .iter()
        .map(|param| checker.reserve_param(param.inout, param.ty.clone()))
        .collect();
    for (param, root) in info.params.iter().zip(roots) {
        if param.inout
            && !matches!(ast.pat(param.pattern).kind, ast::PatKind::Path { ref segments, args: None } if segments.len() == 1)
        {
            checker.error(
                "inout-pattern",
                param.span,
                "an `inout` parameter must be one plain name so its value has one place to write back to",
            );
        }
        checker.bind_binder_pattern(param.pattern, &param.ty, false, true, Some(root));
    }
    for param in &info.params {
        if let Some(default) = param.default {
            checker.const_mode = true;
            checker.infer_expr(default, Some(&param.ty));
            checker.const_mode = false;
        }
    }
    let body_ty = checker.infer_expr(info.body, None);
    checker.check_body_result(info.body, &body_ty, &info.ret.clone());
    checker.pop_body();
    checker.finish();
}

pub fn check_test_body(
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    test_index: usize,
    const_tys: &[Ty],
    tables: &mut ModuleTables,
) {
    let body = world.tests[test_index].body;
    let mut checker = Checker::new(
        world,
        module_id,
        ast,
        const_tys,
        tables,
        Vec::new(),
        Vec::new(),
    );
    checker.push_body(body, Ty::unit(), false);
    let body_ty = checker.infer_expr(body, None);
    checker.check_body_result(body, &body_ty, &Ty::unit());
    checker.pop_body();
    checker.finish();
}

pub fn check_const_body(
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    const_id: ConstId,
    value: ExprId,
    const_tys: &[Ty],
    tables: &mut ModuleTables,
) -> Ty {
    let annotation = world.const_info(const_id).annotation.clone();
    let mut checker = Checker::new(
        world,
        module_id,
        ast,
        const_tys,
        tables,
        Vec::new(),
        Vec::new(),
    );
    checker.push_body(value, Ty::unit(), false);
    checker.const_mode = true;
    let ty = checker.infer_expr(value, annotation.as_ref());
    checker.const_mode = false;
    let resolved = checker.u.resolve(&ty);
    checker.pop_body();
    checker.finish();
    resolved
}

fn fn_generic_names(ast: &ast::Module, body: ExprId, span: Span) -> Vec<String> {
    for item in &ast.items {
        if let ast::Item::Fn(def) = item
            && def.body == body
            && def.span == span
        {
            return def.generics.iter().map(|g| g.name.text.clone()).collect();
        }
    }
    Vec::new()
}

struct LocalInfo {
    assignable: bool,
    is_param: bool,
    ty: Ty,
    /// Which [Binding] this is, so an unused one can say where it was written.
    binding: Option<usize>,
    /// Whether the name was ever mentioned after it was bound.
    ///
    /// Any mention counts, including assigning to a `var`: telling a read from
    /// a write is a narrower question than this one asks, and answering it
    /// wrongly would report a name the author does use.
    used: bool,
}

struct CaptureInfo {
    source: CaptureSource,
    name: String,
    ty: Ty,
    mutability: Mutability,
    is_fn_param: bool,
}

/// Whether a captured name can be assigned through, and if not, why not.
///
/// The reason is kept rather than folded into a `bool`, because the two are
/// different mistakes and the advice for one is wrong for the other: telling
/// someone to write `var` on a variable they already wrote `var` on sends
/// them looking for a typo instead of at the closure.
#[derive(Clone, Copy, PartialEq)]
enum Mutability {
    Yes,
    /// Declared with `let`.
    Declared,
    /// Reached through a closure that outlives the frame, so what it holds is
    /// a copy ([spec/05](../../../../docs/spec/05-functions.md)).
    Copied,
}

struct BodyCtx {
    key: ExprId,
    ret: Ty,
    escaping: bool,
    locals: Vec<LocalInfo>,
    scopes: Vec<Vec<(String, u32)>>,
    captures: Vec<CaptureInfo>,
    cells: HashSet<u32>,
    capture_cells: HashSet<u32>,
    loop_depth: u32,
}

struct HoleCheck {
    ty: Ty,
    format: Option<ast::FormatSpec>,
    span: Span,
}

/// A trait a type must have, checked once inference has resolved it.
struct BoundCheck {
    ty: Ty,
    wanted: Trait,
    span: Span,
    /// What needed it, for the diagnostic: "`sort` needs an order".
    why: String,
}

enum Resolved {
    Value(NameRes, Ty),
    BareVariants(Vec<(EnumId, u32)>),
    StructVariants(StructId, Vec<(EnumId, u32)>),
    EnumType(EnumId),
    StructType(StructId),
    Module(ModuleId),
    /// A name a rejected import would have bound. The module is present when
    /// only the `as` clause was missing ([ADR-0119]).
    MarkedImport(Option<ModuleId>),
    AmbiguousBuiltin,
    Unknown,
}

#[derive(Clone, Copy)]
enum OpaqueNominal {
    Struct(StructId),
    Enum(EnumId),
}

struct MethodSyntax {
    optional: bool,
    access_span: Option<Span>,
    open_paren_span: Option<Span>,
}

struct MethodReceiver {
    expr: ExprId,
    ty: Ty,
    optional: bool,
}

enum CallReceiver {
    Known(ExprId, Ty),
    Contextual(ExprId),
}

struct Checkpoint {
    u: UnifierCheckpoint,
    body_depth: usize,
    body_locals: Vec<usize>,
    body_captures: Vec<usize>,
    body_scopes: Vec<Vec<usize>>,
    body_loops: Vec<u32>,
    diagnostics: usize,
    bindings: usize,
    table_holes: usize,
    table_undo: usize,
    body_undo: usize,
    bound_checks: usize,
    span_hint: Span,
    audit: usize,
    expr_tys: usize,
    pat_tys: usize,
    scope_spans: usize,
    holes_found: usize,
    visible_from: Option<u32>,
    holes: usize,
    stmt_results: usize,
    hash_members: usize,
    call_type_args: usize,
    const_mode: bool,
    allow_fn_param: bool,
    scope_depth: u32,
    candidate_probe: Option<CandidateProbeCheckpoint>,
}

enum TableUndo {
    Name(ExprId, Option<NameRes>, Option<StorageRoot>),
    Call(ExprId, Option<CallRes>),
    Field(ExprId, Option<u32>),
    Index(ExprId, Option<IndexKind>),
    Pattern(PatId, Option<PatRes>),
    Body(ExprId, Option<BodyInfo>),
    Closure(ExprId, Option<ClosureInfo>),
    Optional(ExprId, Option<bool>),
}

enum BodyUndo {
    Used(usize, usize, bool),
    Cell(usize, u32),
    CaptureCell(usize, u32),
}

fn restore_entry<K: Eq + std::hash::Hash, V>(map: &mut HashMap<K, V>, key: K, old: Option<V>) {
    match old {
        Some(value) => {
            map.insert(key, value);
        }
        None => {
            map.remove(&key);
        }
    }
}

#[derive(Clone, Copy)]
struct ProbeStart {
    diagnostics: usize,
    audit: usize,
    holes_found: usize,
    holes: usize,
    stmt_results: usize,
    hash_members: usize,
    bound_checks: usize,
    expr_tys: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeViability {
    Invalid,
    Viable,
    Potential,
}

#[derive(Clone, Copy)]
enum HashMember {
    MapKey,
    SetElement,
}

struct ProbeOutcome {
    viability: ProbeViability,
    missing: bool,
    used: Vec<(usize, usize)>,
}

impl ProbeOutcome {
    fn is_possible(&self) -> bool {
        self.viability != ProbeViability::Invalid
    }
}

#[derive(Default)]
struct CandidateProbe {
    potential: bool,
    potential_events: u32,
    missing: bool,
    tainted_audit: Vec<usize>,
    tainted_expr_tys: Vec<usize>,
}

struct CandidateProbeCheckpoint {
    potential: bool,
    potential_events: u32,
    missing: bool,
    tainted_audit: usize,
    tainted_expr_tys: usize,
}

impl CandidateProbe {
    fn checkpoint(&self) -> CandidateProbeCheckpoint {
        CandidateProbeCheckpoint {
            potential: self.potential,
            potential_events: self.potential_events,
            missing: self.missing,
            tainted_audit: self.tainted_audit.len(),
            tainted_expr_tys: self.tainted_expr_tys.len(),
        }
    }

    fn restore(&mut self, checkpoint: CandidateProbeCheckpoint) {
        self.potential = checkpoint.potential;
        self.potential_events = checkpoint.potential_events;
        self.missing = checkpoint.missing;
        debug_assert!(self.tainted_audit.len() >= checkpoint.tainted_audit);
        self.tainted_audit.truncate(checkpoint.tainted_audit);
        debug_assert!(self.tainted_expr_tys.len() >= checkpoint.tainted_expr_tys);
        self.tainted_expr_tys.truncate(checkpoint.tainted_expr_tys);
    }
}

#[derive(Default)]
struct RecoveryBindings {
    active: HashMap<String, Vec<Vec<Span>>>,
    scopes: Vec<Vec<String>>,
}

impl RecoveryBindings {
    fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        for name in self
            .scopes
            .pop()
            .expect("a recovery scope")
            .into_iter()
            .rev()
        {
            let entries = self.active.get_mut(&name).expect("a recovery binding");
            entries.pop();
            if entries.is_empty() {
                self.active.remove(&name);
            }
        }
    }

    fn bind(&mut self, name: String, mut declarations: Vec<Span>) {
        declarations.sort_unstable_by_key(|span| (span.start, span.end));
        declarations.dedup();
        self.active
            .entry(name.clone())
            .or_default()
            .push(declarations);
        self.scopes.last_mut().expect("a recovery scope").push(name);
    }

    fn resolve(&self, name: &str) -> Option<&[Span]> {
        self.active
            .get(name)
            .and_then(|entries| entries.last())
            .map(Vec::as_slice)
    }
}

struct Checker<'a> {
    world: &'a World,
    module_id: ModuleId,
    ast: &'a ast::Module,
    const_tys: &'a [Ty],
    tables: &'a mut ModuleTables,
    u: Unifier,
    bodies: Vec<BodyCtx>,
    generic_names: Vec<String>,
    /// The traits each in-scope type parameter is bounded by.
    param_bounds: Vec<BTreeSet<Trait>>,
    bound_checks: Vec<BoundCheck>,
    /// The span of the expression being inferred, so an instantiation always
    /// has somewhere to point.
    span_hint: Span,
    /// (expr span, ty) for every inferred expression — resolution audited at the end.
    audit: Vec<(Span, Ty)>,
    /// Every expression's type, resolved at the end for the backends.
    expr_tys: Vec<(ExprId, Ty)>,
    pat_tys: Vec<(PatId, Ty)>,
    /// The source range each open scope covers, so a query can ask what is
    /// visible at a position without guessing.
    scope_spans: Vec<Span>,
    /// Every `???` and the type it has to have.
    holes_found: Vec<(ExprId, Ty)>,
    /// One refusal per body. Past the ceiling every later type is built on a
    /// mark and grows again, so reporting each crossing turns one mistake into
    /// a column of them.
    reported_type_size: bool,
    /// Where the binding being declared becomes nameable, when that is later
    /// than its own name.
    visible_from: Option<u32>,
    /// How many bindings the module already had, so this body resolves only
    /// its own — a later body's substitution says nothing about an earlier
    /// body's type variables.
    bindings_start: usize,
    holes: Vec<HoleCheck>,
    stmt_results: Vec<(Span, Ty)>,
    hash_members: Vec<(HashMember, Span, Ty)>,
    call_type_args: Vec<(ExprId, Vec<Ty>)>,
    /// Resource-nesting shapes already reported in this body.
    const_mode: bool,
    allow_fn_param: bool,
    /// How many `scope` blocks enclose what is being checked — a `spawn`
    /// outside one would outlive everything.
    scope_depth: u32,
    transactions: u32,
    table_undo: Vec<TableUndo>,
    body_undo: Vec<BodyUndo>,
    candidate_probe: Option<CandidateProbe>,
    recovered_inputs: HashMap<ExprId, bool>,
    recovered_binding_uses: HashSet<Span>,
    binder: Option<(bool, bool)>,
}

impl<'a> Checker<'a> {
    fn new(
        world: &'a World,
        module_id: ModuleId,
        ast: &'a ast::Module,
        const_tys: &'a [Ty],
        tables: &'a mut ModuleTables,
        generic_names: Vec<String>,
        param_bounds: Vec<BTreeSet<Trait>>,
    ) -> Self {
        let bindings_start = tables.bindings.len();
        Checker {
            world,
            module_id,
            ast,
            const_tys,
            tables,
            u: Unifier::default(),
            bodies: Vec::new(),
            generic_names,
            param_bounds,
            bound_checks: Vec::new(),
            span_hint: Span::new(0, 0),
            audit: Vec::new(),
            expr_tys: Vec::new(),
            pat_tys: Vec::new(),
            scope_spans: Vec::new(),
            holes_found: Vec::new(),
            reported_type_size: false,
            visible_from: None,
            bindings_start,
            holes: Vec::new(),
            stmt_results: Vec::new(),
            hash_members: Vec::new(),
            call_type_args: Vec::new(),
            scope_depth: 0,
            const_mode: false,
            allow_fn_param: false,
            transactions: 0,
            table_undo: Vec::new(),
            body_undo: Vec::new(),
            candidate_probe: None,
            recovered_inputs: HashMap::new(),
            recovered_binding_uses: HashSet::new(),
            binder: None,
        }
    }

    fn insert_name_res(&mut self, expr: ExprId, value: NameRes) {
        let storage = self.storage_root(value);
        let old = self.tables.name_res.insert(expr, value);
        let old_storage = match storage {
            Some(root) => self.tables.storage_roots.insert(expr, root),
            None => self.tables.storage_roots.remove(&expr),
        };
        if self.transactions > 0 {
            self.table_undo
                .push(TableUndo::Name(expr, old, old_storage));
        }
    }

    fn storage_root(&self, res: NameRes) -> Option<StorageRoot> {
        let mut level = self.bodies.len().checked_sub(1)?;
        let mut source = match res {
            NameRes::Local(slot) => CaptureSource::Local(slot),
            NameRes::Capture(index) => CaptureSource::Capture(index),
            _ => return None,
        };
        loop {
            match source {
                CaptureSource::Local(slot) => {
                    return Some(StorageRoot {
                        body: self.bodies[level].key,
                        slot,
                    });
                }
                CaptureSource::Capture(index) => {
                    source = self.bodies[level].captures[index as usize].source;
                    level = level
                        .checked_sub(1)
                        .expect("a capture always has an enclosing body");
                }
            }
        }
    }

    fn insert_call_res(&mut self, expr: ExprId, value: CallRes) {
        let old = self.tables.call_res.insert(expr, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Call(expr, old));
        }
    }

    fn insert_field_res(&mut self, expr: ExprId, value: u32) {
        let old = self.tables.field_res.insert(expr, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Field(expr, old));
        }
    }

    fn insert_index_kind(&mut self, expr: ExprId, value: IndexKind) {
        let old = self.tables.index_kind.insert(expr, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Index(expr, old));
        }
    }

    fn insert_pat_res(&mut self, pat: PatId, value: PatRes) {
        let old = self.tables.pat_res.insert(pat, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Pattern(pat, old));
        }
    }

    fn insert_body_info(&mut self, expr: ExprId, value: BodyInfo) {
        let old = self.tables.bodies.insert(expr, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Body(expr, old));
        }
    }

    fn insert_closure_info(&mut self, expr: ExprId, value: ClosureInfo) {
        let old = self.tables.closures.insert(expr, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Closure(expr, old));
        }
    }

    fn insert_opt_flatten(&mut self, expr: ExprId, value: bool) {
        let old = self.tables.opt_flatten.insert(expr, value);
        if self.transactions > 0 {
            self.table_undo.push(TableUndo::Optional(expr, old));
        }
    }

    fn mark_used(&mut self, body: usize, local: usize) {
        let old = self.bodies[body].locals[local].used;
        if self.transactions > 0 {
            self.body_undo.push(BodyUndo::Used(body, local, old));
        }
        self.bodies[body].locals[local].used = true;
    }

    fn insert_cell(&mut self, body: usize, slot: u32) {
        if self.bodies[body].cells.insert(slot) && self.transactions > 0 {
            self.body_undo.push(BodyUndo::Cell(body, slot));
        }
    }

    fn insert_capture_cell(&mut self, body: usize, slot: u32) {
        if self.bodies[body].capture_cells.insert(slot) && self.transactions > 0 {
            self.body_undo.push(BodyUndo::CaptureCell(body, slot));
        }
    }

    // ---- diagnostics ----

    fn fn_field(&mut self, recv: &Ty, name: &str) -> Option<(u32, Ty)> {
        let Ty::Struct(id, args) = self.u.shallow(recv) else {
            return None;
        };
        let (index, field) = self
            .world
            .struct_info(id)
            .fields
            .iter()
            .enumerate()
            .find(|(_, (field, _))| field == name)?;
        let field = field.1.clone();
        let field = field.instantiate(&args);
        matches!(&field, Ty::Fn(..)).then_some((index as u32, field))
    }

    fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        // A `???` is the one thing in the language that is *meant* to leave a
        // type unknown, so "this type is unknown" is its diagnostic and not a
        // second one. A hole never cascades — that is what makes it usable on
        // a program still being written.
        if code == "cannot-infer" && (self.hole_inside(span) || self.already_failed(span)) {
            return;
        }
        self.tables
            .diagnostics
            .push(Diagnostic::error(code, span, message));
    }

    fn show(&self, ty: &Ty) -> String {
        // The body being checked is the one whose type parameters these are,
        // so they are shown by the names the author wrote.
        //
        // `known`, not `resolve`: a type nothing has settled yet reads as `_`,
        // which says what it is. `resolve` turned it into `{error}` first, and
        // that word means the compiler already complained — which it had not.
        display(
            &self.u.known(ty),
            &crate::check::types::WithParams {
                names: self.world,
                params: &self.generic_names,
            },
        )
    }

    /// A unit-returning body treats a non-unit final value as an unused
    /// result, not a return-type mismatch — the fix is different.
    fn check_body_result(&mut self, body: ExprId, body_ty: &Ty, ret: &Ty) {
        if ret.is_unit() {
            let tail = match &self.ast.expr(body).kind {
                ExprKind::Block(block) => block.tail,
                _ => None,
            };
            if tail.is_some_and(|t| self.ast.cut_short(t)) {
                return;
            }
            let span = tail
                .map(|t| self.ast.expr(t).span)
                .unwrap_or(self.ast.expr(body).span);
            self.stmt_results.push((span, body_ty.clone()));
        } else {
            let span = self.ast.expr(body).span;
            self.unify_at(body_ty, ret, span, "this function's body");
        }
    }

    fn const_call_error(&mut self, span: Span) -> Ty {
        self.error(
            "const-expr",
            span,
            "compile-time expressions can construct values but not call functions",
        );
        Ty::Error
    }

    fn unify_at(&mut self, found: &Ty, expected: &Ty, span: Span, what: &str) {
        if let Err((a, b)) = self.u.unify(found, expected) {
            let found = self.show(&a);
            let expected = self.show(&b);
            // A type the checker could not work out is not a requirement it can
            // state, so the sentence says what it wanted rather than printing
            // `Option<{error}>` at the author.
            let message = if expected.contains("{error}") {
                format!("{what} has type {found}")
            } else {
                format!("{what} has type {found}, but {expected} is required here")
            };
            self.error("type-mismatch", span, message);
        }
    }

    // ---- bodies, scopes, locals ----

    fn push_body(&mut self, key: ExprId, ret: Ty, escaping: bool) {
        self.scope_spans.push(self.ast.expr(key).span);
        self.bodies.push(BodyCtx {
            key,
            ret,
            escaping,
            locals: Vec::new(),
            scopes: vec![Vec::new()],
            captures: Vec::new(),
            cells: HashSet::new(),
            capture_cells: HashSet::new(),
            loop_depth: 0,
        });
    }

    /// spec/01: a value you do not want is written `_`. A name bound and never
    /// mentioned is the same situation with a name attached, and the same
    /// answer applies — so this is a warning rather than an error, for the
    /// reason `???` is: an unfinished body is in progress, not broken.
    /// `--deny-warnings` is what makes it fatal.
    ///
    /// Not, though, in a body holding something the compiler could not read:
    /// the mention that would have used the name may be exactly what did not
    /// parse. `Err(e) => return Err(e)` is a statement where an expression
    /// goes, and reporting `e` unused on top of that is a second complaint
    /// about the first one's damage.
    fn report_unused_bindings(&mut self, body: &BodyCtx) {
        // Only a body that has one asks the question, which is a scan of the
        // module's expressions.
        if body.locals.iter().all(|local| local.used)
            || self.holds_a_mark(self.ast.expr(body.key).span)
        {
            return;
        }
        for local in &body.locals {
            if local.used {
                continue;
            }
            // A `resource` is exempt: the binding *is* its lifetime. It is
            // closed when the scope it was bound in ends, so a name that is
            // never mentioned again is doing its whole job — and `_` would say
            // something else entirely, namely discard it now.
            if self.world.is_linear(
                self.module_id,
                &self.u.resolve(&local.ty),
                &self.param_bounds,
            ) {
                continue;
            }
            let Some(binding) = local.binding.map(|binding| &self.tables.bindings[binding]) else {
                continue;
            };
            let (name, span) = (binding.name.clone(), binding.decl);
            let mut diagnostic = Diagnostic::error(
                "unused-binding",
                span,
                format!("`{name}` is never used — write `_` if that is deliberate"),
            );
            diagnostic.severity = crate::diagnostics::Severity::Warning;
            self.tables.diagnostics.push(diagnostic);
        }
    }

    fn pop_body(&mut self) {
        self.scope_spans.pop();
        let body = self.bodies.pop().expect("body");
        self.report_unused_bindings(&body);
        let slot_tys = body
            .locals
            .iter()
            .map(|local| self.u.resolve(&local.ty))
            .collect();
        self.insert_body_info(
            body.key,
            BodyInfo {
                slots: body.locals.len() as u32,
                slot_tys,
                cells: body.cells,
            },
        );
        if !self.bodies.is_empty() {
            self.insert_closure_info(
                body.key,
                ClosureInfo {
                    escaping: body.escaping,
                    captures: body.captures.iter().map(|c| c.source).collect(),
                    capture_cells: body.capture_cells,
                },
            );
        }
    }

    fn body(&mut self) -> &mut BodyCtx {
        self.bodies.last_mut().expect("body")
    }

    fn push_scope(&mut self, over: Span) {
        self.scope_spans.push(over);
        self.body().scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.scope_spans.pop();
        self.body().scopes.pop();
    }

    fn declare(&mut self, name: &str, assignable: bool, is_param: bool, ty: Ty, span: Span) -> u32 {
        let recovered_use = self.recovered_binding_uses.contains(&span);
        let body = self.bodies.last_mut().expect("body");
        let scope = body.scopes.last().expect("scope");
        if name != "_" && scope.iter().any(|(n, _)| n == name) {
            let message =
                format!("`{name}` is already defined in this scope — shadowing needs a new scope");
            self.error("duplicate-binding", span, message);
        }
        let over = *self.scope_spans.last().expect("a scope");
        self.tables.bindings.push(Binding {
            name: name.to_string(),
            ty: ty.clone(),
            decl: span,
            visible_from: self.visible_from.unwrap_or(span.start),
            over,
            assignable,
            is_param,
        });
        let binding = self.tables.bindings.len() - 1;
        let body = self.bodies.last_mut().expect("body");
        let slot = body.locals.len() as u32;
        let nothing_known = matches!(ty, Ty::Error);
        body.locals.push(LocalInfo {
            assignable,
            is_param,
            ty,
            binding: Some(binding),
            // A parameter is the caller's contract, not the body's choice, so
            // it is never unused in the sense worth reporting. `_` is the
            // spelling for "I do not want this", so it is already answered.
            // And a name bound with nothing known about it is one `mark_pattern`
            // put in scope so the body would not report a name the author did
            // write — whether it is a binding at all is what was not known.
            used: is_param || name.starts_with('_') || nothing_known || recovered_use,
        });
        body.scopes
            .last_mut()
            .expect("scope")
            .push((name.to_string(), slot));
        slot
    }

    fn reserve_param(&mut self, inout: bool, ty: Ty) -> u32 {
        let slot = self.body().locals.len() as u32;
        self.body().locals.push(LocalInfo {
            assignable: inout,
            is_param: true,
            ty,
            binding: None,
            used: true,
        });
        slot
    }

    fn reserve_hidden(&mut self, ty: Ty) -> u32 {
        let slot = self.body().locals.len() as u32;
        self.body().locals.push(LocalInfo {
            assignable: false,
            is_param: false,
            ty,
            binding: None,
            used: true,
        });
        slot
    }

    fn attach_param_name(&mut self, slot: u32, name: &str, span: Span) {
        let ty = self.body().locals[slot as usize].ty.clone();
        let assignable = self.body().locals[slot as usize].assignable;
        let over = *self.scope_spans.last().expect("a scope");
        if self
            .body()
            .scopes
            .last()
            .expect("scope")
            .iter()
            .any(|(n, _)| n == name)
        {
            self.error(
                "duplicate-binding",
                span,
                format!("`{name}` is already defined in this scope — shadowing needs a new scope"),
            );
        }
        self.tables.bindings.push(Binding {
            name: name.to_string(),
            ty,
            decl: span,
            visible_from: self.visible_from.unwrap_or(span.start),
            over,
            assignable,
            is_param: true,
        });
        self.body().locals[slot as usize].binding = Some(self.tables.bindings.len() - 1);
        self.body()
            .scopes
            .last_mut()
            .expect("scope")
            .push((name.to_string(), slot));
    }

    /// Finds a name in the local scopes of the current or an enclosing body,
    /// threading captures through every closure in between.
    fn lookup_local(&mut self, name: &str) -> Option<(NameRes, Ty, bool, bool, bool)> {
        let top = self.bodies.len() - 1;

        // Already captured by the innermost closure?
        if let Some(idx) = self.bodies[top]
            .captures
            .iter()
            .position(|c| c.name == name)
        {
            let c = &self.bodies[top].captures[idx];
            return Some((
                NameRes::Capture(idx as u32),
                c.ty.clone(),
                c.mutability == Mutability::Yes,
                c.is_fn_param,
                true,
            ));
        }

        let mut owner = None;
        for level in (0..=top).rev() {
            let body = &self.bodies[level];
            let found = body
                .scopes
                .iter()
                .rev()
                .find_map(|scope| scope.iter().rev().find(|(n, _)| n == name))
                .map(|(_, slot)| *slot);
            if let Some(slot) = found {
                owner = Some((level, slot));
                break;
            }
        }
        let (level, slot) = owner?;
        // The one place a local name is resolved, whether to read it, to assign
        // to it, or to capture it — so it is the one place that has to say the
        // name was mentioned.
        self.mark_used(level, slot as usize);

        if level == top {
            let local = &self.bodies[level].locals[slot as usize];
            return Some((
                NameRes::Local(slot),
                local.ty.clone(),
                local.assignable,
                local.is_param && matches!(self.u.shallow(&local.ty), Ty::Fn(..)),
                false,
            ));
        }

        // Capture chain: every body between the owner and here is a closure.
        let assignable = self.bodies[level].locals[slot as usize].assignable;
        let ty = self.bodies[level].locals[slot as usize].ty.clone();
        let is_fn_param = self.bodies[level].locals[slot as usize].is_param
            && matches!(self.u.shallow(&ty), Ty::Fn(..));
        let all_nonescaping = self.bodies[level + 1..=top].iter().all(|b| !b.escaping);
        let mutability = match (assignable, all_nonescaping) {
            (false, _) => Mutability::Declared,
            (true, false) => Mutability::Copied,
            (true, true) => Mutability::Yes,
        };

        let mut source = CaptureSource::Local(slot);
        let mut idx = 0u32;
        for i in level + 1..=top {
            let existing = self.bodies[i].captures.iter().position(|c| c.name == name);
            idx = match existing {
                Some(found) => found as u32,
                None => {
                    // A non-escaping closure shares its source, which must live in a cell.
                    if !self.bodies[i].escaping {
                        match source {
                            CaptureSource::Local(s) => {
                                self.insert_cell(i - 1, s);
                            }
                            CaptureSource::Capture(c) => {
                                self.insert_capture_cell(i - 1, c);
                            }
                        }
                    }
                    self.bodies[i].captures.push(CaptureInfo {
                        source,
                        name: name.to_string(),
                        ty: ty.clone(),
                        mutability,
                        is_fn_param,
                    });
                    self.bodies[i].captures.len() as u32 - 1
                }
            };
            source = CaptureSource::Capture(idx);
        }
        Some((
            NameRes::Capture(idx),
            ty,
            mutability == Mutability::Yes,
            is_fn_param,
            true,
        ))
    }

    // ---- name resolution ----

    fn resolve_name(&mut self, name: &str) -> Resolved {
        if let Some(local) = self.resolve_local_name(name) {
            return local;
        }
        self.resolve_nonlocal_name(name)
    }

    fn resolve_field_base_name(&mut self, name: &str, member: &str) -> Resolved {
        if let Some(local) = self.resolve_local_name(name) {
            return local;
        }
        if let Some(def) = self
            .world
            .field_type_qualifier_for_member(self.module_id, name, member)
        {
            return match def {
                TypeDef::Enum(id) => Resolved::EnumType(id),
                TypeDef::Struct(id) => Resolved::StructType(id),
            };
        }
        self.resolve_nonlocal_name(name)
    }

    fn resolve_local_name(&mut self, name: &str) -> Option<Resolved> {
        if let Some((res, ty, _, is_fn_param, _)) = self.lookup_local(name) {
            if is_fn_param && !self.allow_fn_param {
                // Reported at the use site by the caller via Resolved::Value check.
            }
            return Some(Resolved::Value(res, ty));
        }
        None
    }

    fn resolve_nonlocal_name(&mut self, name: &str) -> Resolved {
        let module = self.world.module(self.module_id);
        if let Some(def) = module.values.get(name) {
            return self.value_def_to_resolved(def.clone());
        }
        if let Some(&id) = module.imports.get(name) {
            return Resolved::Module(id);
        }
        if let Some(&marked) = module.marked_imports.get(name) {
            return Resolved::MarkedImport(marked);
        }
        let variants = self.world.bare_variants(self.module_id, name);
        if !variants.is_empty() {
            return match module.types.get(name).copied() {
                Some(TypeDef::Struct(id)) => Resolved::StructVariants(id, variants),
                _ => Resolved::BareVariants(variants),
            };
        }
        if let Some(def) = self.world.prelude_values.get(name) {
            // A name the prelude also defines as a function overloads on the
            // first argument, even when the builtin side of it does not.
            if self.world.prelude_fns.contains_key(name)
                && !matches!(def, ValueDef::Builtins(set) if set.is_empty())
            {
                return Resolved::AmbiguousBuiltin;
            }
            return self.value_def_to_resolved(def.clone());
        }
        if let Some(set) = self.world.prelude_fns.get(name) {
            return self.value_def_to_resolved(ValueDef::Fns(set.clone()));
        }
        if let Some(def) = module.types.get(name) {
            return match *def {
                TypeDef::Enum(id) => Resolved::EnumType(id),
                TypeDef::Struct(id) => Resolved::StructType(id),
            };
        }
        if let Some(id) = self.world.prelude_enum(name) {
            return Resolved::EnumType(id);
        }
        Resolved::Unknown
    }

    fn resolve_call_name(&mut self, name: &str) -> Resolved {
        let bounds = self.bound_checks.len();
        let resolved = self.resolve_name(name);
        self.bound_checks.truncate(bounds);
        resolved
    }

    fn value_def_to_resolved(&mut self, def: ValueDef) -> Resolved {
        match def {
            // Several functions under one name is not a value; only a call
            // site, which has a first argument, can say which one is meant.
            ValueDef::Fns(set) if set.len() != 1 => Resolved::AmbiguousBuiltin,
            ValueDef::Fns(set) => {
                let id = set[0];
                let info = self.world.fn_info(id);
                if info.params.iter().any(|p| p.inout) {
                    // Callable, but not a first-class value; callers decide.
                }
                let bounds = info.bounds.clone();
                let what = info.name.clone();
                let args = self.instantiate(&bounds, &what);
                let params: Vec<Ty> = info
                    .params
                    .iter()
                    .map(|p| p.ty.instantiate(&args))
                    .collect();
                let ret = info.ret.instantiate(&args);
                Resolved::Value(NameRes::Fn(id), Ty::Fn(params, Box::new(ret)))
            }
            ValueDef::Const(id) => {
                let ty = self
                    .const_tys
                    .get(id.0 as usize)
                    .cloned()
                    .unwrap_or(Ty::Error);
                Resolved::Value(NameRes::Const(id), ty)
            }
            ValueDef::Builtins(set) => {
                if set.len() == 1 {
                    let sig = self.world.builtin(set[0]);
                    let bounds = self.builtin_bounds(set[0]);
                    let args = self.instantiate(&bounds, sig.name);
                    let params: Vec<Ty> = sig.params.iter().map(|p| p.instantiate(&args)).collect();
                    let ret = sig.ret.instantiate(&args);
                    Resolved::Value(NameRes::Builtin(set[0]), Ty::Fn(params, Box::new(ret)))
                } else {
                    Resolved::AmbiguousBuiltin
                }
            }
            ValueDef::Variant(enm, idx) => {
                let info = self.world.enum_info(enm);
                let bounds = info.bounds.clone();
                let what = info.name.clone();
                let args = self.instantiate(&bounds, &what);
                let ty = self.world.variant_value_type(enm, idx, &args);
                Resolved::Value(NameRes::Variant(enm, idx), ty)
            }
        }
    }

    /// The name the author probably meant, when one is close enough.
    ///
    /// Ties break on the name itself, never on iteration order: two of the
    /// candidate sources are hash maps, and a diagnostic that changes between
    /// runs breaks snapshot tests, CI diffs, and anything caching an answer
    /// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
    fn suggest(&self, name: &str) -> Option<String> {
        self.suggest_among(name, |_| true)
    }

    /// The same, restricted to names that would actually work here.
    ///
    /// A suggestion that cannot compile is worse than none: `y.len()` on an
    /// `Int` used to answer "did you mean `send`?", which does not take an
    /// `Int` either — and `send` suggested `len` right back.
    fn suggest_for(&mut self, name: &str, receiver: &Ty) -> Option<String> {
        let mut best: Option<(usize, String)> = None;
        for candidate in self.world.ufcs_names(self.module_id, receiver) {
            let Some(distance) = near(&candidate, name) else {
                continue;
            };
            // Nothing is better than a suggestion that does not compile: the
            // message this decorates is *about* the first-parameter test, so
            // the suggestion has to pass it.
            let known = self.u.known(receiver);
            let fits = !self
                .world
                .ufcs_candidates(self.module_id, &candidate, &known, &self.param_bounds)
                .is_empty();
            if !fits {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(d, c)| distance < *d || (distance == *d && candidate < *c))
            {
                best = Some((distance, candidate));
            }
        }
        best.map(|(_, name)| name)
    }

    /// Every name a program could write here.
    fn nameable(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for body in &self.bodies {
            for scope in &body.scopes {
                out.extend(scope.iter().map(|(n, _)| n.clone()));
            }
        }
        // An item the parser could not name is registered under a key nobody
        // can write, and suggesting it would be advice nobody can take.
        out.extend(
            self.world
                .module(self.module_id)
                .values
                .keys()
                .filter(|key| !crate::check::world::is_anonymous(key))
                .cloned(),
        );
        out.extend(self.world.module(self.module_id).variants.keys().cloned());
        out.extend(self.world.prelude_values.keys().cloned());
        out.extend(self.world.prelude_fns.keys().cloned());
        out.sort();
        out.dedup();
        out
    }

    /// `Enum.Variant`, when `name` is a variant of an enum in scope.
    ///
    /// Ordered, so two enums with a variant of the same name give the same
    /// answer every run.
    fn variant_named(&self, name: &str) -> Option<String> {
        let mut types: Vec<(&String, &TypeDef)> = self
            .world
            .module(self.module_id)
            .types
            .iter()
            .filter(|(key, _)| !crate::check::world::is_anonymous(key))
            .collect();
        types.sort_by_key(|(name, _)| *name);
        types.iter().find_map(|(_, def)| {
            let TypeDef::Enum(id) = def else {
                return None;
            };
            let info = self.world.enum_info(*id);
            info.variants
                .iter()
                .any(|(variant, _)| variant == name)
                .then(|| format!("{}.{name}", info.name))
        })
    }

    fn suggest_among(&self, name: &str, keep: impl Fn(&str) -> bool) -> Option<String> {
        self.nameable()
            .into_iter()
            .filter(|c| keep(c))
            .filter_map(|c| near(&c, name).map(|d| (d, c)))
            .min_by(|a, b| a.cmp(b))
            .map(|(_, c)| c)
    }

    // ---- expressions ----

    fn infer_expr(&mut self, expr: ExprId, expected: Option<&Ty>) -> Ty {
        let potential_events = self
            .candidate_probe
            .as_ref()
            .map_or(0, |probe| probe.potential_events);
        let span = self.ast.expr(expr).span;
        let outer = std::mem::replace(&mut self.span_hint, span);
        let ty = self.infer_expr_inner(expr, expected);
        self.span_hint = outer;
        if let Some(exp) = expected {
            self.unify_at(&ty, exp, span, "this expression");
        }
        let audit = self.audit.len();
        self.audit.push((span, ty.clone()));
        let expr_ty = self.expr_tys.len();
        self.expr_tys.push((expr, ty.clone()));
        if let Some(probe) = &mut self.candidate_probe
            && probe.potential_events > potential_events
        {
            probe.tainted_audit.push(audit);
            probe.tainted_expr_tys.push(expr_ty);
        }
        ty
    }

    fn infer_expr_inner(&mut self, expr: ExprId, expected: Option<&Ty>) -> Ty {
        let span = self.ast.expr(expr).span;
        let kind = self.ast.expr(expr).kind.clone();
        if self.const_mode && !const_allowed(&kind) {
            self.error(
                "const-expr",
                span,
                "this must be compile-time evaluable: literals, constants, constructors, \
                 arithmetic, and collections of those",
            );
            return Ty::Error;
        }
        match kind {
            ExprKind::Missing => {
                if let Some(probe) = &mut self.candidate_probe {
                    probe.missing = true;
                }
                Ty::Error
            }
            // A jump produces no value, so it is `Never` and fits wherever a
            // value is wanted
            // ([ADR-0045](../../../../docs/decisions/0045-never-expressions.md)).
            ExprKind::Break | ExprKind::Continue => {
                if self.body().loop_depth == 0 {
                    let what = if matches!(kind, ExprKind::Break) {
                        "break"
                    } else {
                        "continue"
                    };
                    self.error(
                        "outside-loop",
                        span,
                        format!("`{what}` only makes sense inside a loop"),
                    );
                }
                Ty::Never
            }
            ExprKind::Return(value) => {
                let ret = self.bodies.last().expect("body").ret.clone();
                match value {
                    Some(value) => {
                        self.infer_expr(value, Some(&ret));
                    }
                    None => self.unify_at(&Ty::unit(), &ret, span, "a bare `return`"),
                }
                Ty::Never
            }
            ExprKind::Hole => {
                // A hole is whatever belongs here: it takes the expected type
                // rather than producing one, so one hole never cascades.
                let ty = match expected {
                    Some(ty) => ty.clone(),
                    None => self.u.fresh(),
                };
                self.holes_found.push((expr, ty.clone()));
                ty
            }

            ExprKind::Int(_) => Ty::Int,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Str(parts) => {
                for part in &parts {
                    if let StrPart::Hole { expr, format, .. } = part {
                        let hole_span = self.ast.expr(*expr).span;
                        let ty = self.infer_expr(*expr, None);
                        self.holes.push(HoleCheck {
                            ty,
                            format: *format,
                            span: hole_span,
                        });
                    }
                }
                Ty::Str
            }
            ExprKind::Name(name) => self.infer_name(expr, &name, span, expected),
            ExprKind::Field {
                base,
                name,
                optional,
            } => self.infer_field(expr, base, &name, optional, span),
            ExprKind::MethodCall {
                base,
                name,
                type_args: _,
                args,
                optional,
                access_span,
                open_paren_span,
            } => self.infer_method_call(
                expr,
                base,
                &name,
                &args,
                MethodSyntax {
                    optional,
                    access_span,
                    open_paren_span,
                },
                span,
            ),
            ExprKind::Call {
                callee,
                type_args: _,
                args,
            } => self.infer_call(expr, callee, &args, span),
            ExprKind::Index { base, index } => self.infer_index(expr, base, index, false, span).0,
            ExprKind::Range { .. } => {
                self.check_range_bounds(expr);
                Ty::Struct(self.world.range, Vec::new())
            }
            ExprKind::Unary { op, operand } => {
                let ty = self.infer_expr(operand, None);
                match op {
                    UnOp::Not => {
                        self.unify_at(&ty, &Ty::Bool, span, "the operand of `!`");
                        Ty::Bool
                    }
                    UnOp::Neg => match self.u.shallow(&ty) {
                        Ty::Int => Ty::Int,
                        Ty::Float => Ty::Float,
                        Ty::Error | Ty::Never => Ty::Error,
                        other => {
                            let shown = display(&self.u.resolve(&other), self.world);
                            self.error(
                                "numeric-op",
                                span,
                                format!("`-` negates Int or Float, not {shown}"),
                            );
                            Ty::Error
                        }
                    },
                }
            }
            ExprKind::Binary { op, lhs, rhs } => self.infer_binary(op, lhs, rhs, span),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let cond_span = self.ast.expr(cond).span;
                let cond_ty = self.infer_expr(cond, None);
                self.unify_at(&cond_ty, &Ty::Bool, cond_span, "an `if` condition");
                let then_ty = self.infer_expr(then_branch, expected);
                match else_branch {
                    Some(else_branch) => {
                        let else_ty = self.infer_expr(else_branch, expected);
                        let else_span = self.ast.expr(else_branch).span;
                        self.unify_at(&else_ty, &then_ty, else_span, "the `else` branch");
                        self.u.join(&then_ty, &else_ty)
                    }
                    None => {
                        let then_span = self.ast.expr(then_branch).span;
                        self.unify_at(
                            &then_ty,
                            &Ty::unit(),
                            then_span,
                            "an `if` without `else` produces no value, so its body",
                        );
                        Ty::unit()
                    }
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.infer_match(scrutinee, &arms, expected, span)
            }
            ExprKind::Block(block) => self.infer_block(&block, expected, span),
            ExprKind::Closure { .. } => self.infer_closure(expr, expected, true),
            ExprKind::Spawn(thunk) => {
                if self.scope_depth == 0 {
                    self.error(
                        "spawn-outside-scope",
                        span,
                        "`spawn` needs an enclosing `scope`".to_string(),
                    );
                }
                // The thunk is an escaping closure: a spawned body outlives the
                // expression that started it, so its captures are copies.
                let ty = self.infer_closure(thunk, None, true);
                match self.u.shallow(&ty) {
                    Ty::Fn(_, ret) => {
                        self.require(&ret, Trait::Data, span, "a spawned task owns its result");
                        Ty::Task(ret)
                    }
                    _ => Ty::Error,
                }
            }
            ExprKind::Scope { body, .. } => {
                self.scope_depth += 1;
                let ty = self.infer_expr(body, expected);
                self.scope_depth -= 1;
                ty
            }
            ExprKind::Try(operand) => {
                let operand_span = self.ast.expr(operand).span;
                let operand_ty = self.infer_expr(operand, None);
                let ok = self.u.fresh();
                let err = self.u.fresh();
                let result_ty = self.world.result_of(ok.clone(), err.clone());
                if self.u.unify(&operand_ty, &result_ty).is_err() {
                    let shown = self.show(&operand_ty);
                    self.error(
                        "try-operand",
                        operand_span,
                        format!("`try` unwraps a Result, but this has type {shown}"),
                    );
                    return Ty::Error;
                }
                let ret = self.bodies.last().expect("body").ret.clone();
                let ret_ok = self.u.fresh();
                let fn_result = self.world.result_of(ret_ok, err);
                if self.u.unify(&ret, &fn_result).is_err() {
                    self.error(
                        "try-needs-result",
                        span,
                        "`try` propagates the error, so the enclosing function must return \
                         Result with the same error type",
                    );
                }
                ok
            }
            ExprKind::List(elems) => {
                let elem = self.u.fresh();
                let ty = Ty::List(Box::new(elem.clone()));
                if let Some(exp) = expected {
                    let _ = self.u.unify(&ty, exp);
                }
                for e in elems {
                    self.infer_expr(e, Some(&elem));
                }
                ty
            }
            ExprKind::MapLit(entries) => {
                let key = self.u.fresh();
                let value = self.u.fresh();
                let ty = Ty::Map(Box::new(key.clone()), Box::new(value.clone()));
                if let Some(exp) = expected {
                    let _ = self.u.unify(&ty, exp);
                }
                let written = !entries.is_empty();
                for (k, v) in entries {
                    self.infer_expr(k, Some(&key));
                    self.infer_expr(v, Some(&value));
                }
                // An empty literal writes no key: its type comes entirely from
                // what was expected of it, and that was checked where it was
                // written. One mistake, one error.
                if written {
                    self.hash_members.push((HashMember::MapKey, span, key));
                }
                ty
            }
            ExprKind::Tuple(elems) => {
                let elem_expects: Vec<Option<Ty>> = match expected.map(|e| self.u.shallow(e)) {
                    Some(Ty::Tuple(exps)) if exps.len() == elems.len() => {
                        exps.into_iter().map(Some).collect()
                    }
                    _ => vec![None; elems.len()],
                };
                Ty::Tuple(
                    elems
                        .iter()
                        .zip(elem_expects)
                        .map(|(&e, exp)| self.infer_expr(e, exp.as_ref()))
                        .collect(),
                )
            }
        }
    }

    fn infer_name(&mut self, expr: ExprId, name: &str, span: Span, expected: Option<&Ty>) -> Ty {
        match self.resolve_name(name) {
            // A default is evaluated where the *caller* stands, before the
            // frame it would belong to exists, so no parameter or local is in
            // scope in one. The names resolve — the parameters are declared
            // before their defaults are checked, so that a default may be
            // written in terms of its own type — and every other const rule
            // let a bare name through, so the checker promised a value the
            // backends then indexed a frame for and did not find.
            Resolved::Value(NameRes::Local(_) | NameRes::Capture(_), _) if self.const_mode => {
                self.error(
                    "const-expr",
                    span,
                    format!(
                        "`{name}` is not in scope here — a default argument is evaluated \
                         before the call, so it cannot read a parameter or a local"
                    ),
                );
                Ty::Error
            }
            Resolved::Value(res, ty) => {
                if let NameRes::Fn(id) = res {
                    let info = self.world.fn_info(id);
                    if info.params.iter().any(|p| p.inout) {
                        self.error(
                            "inout-fn-value",
                            span,
                            format!(
                                "`{name}` has an inout parameter, so it can only be called \
                                 directly, not passed as a value"
                            ),
                        );
                    }
                }
                if !self.allow_fn_param
                    && let Some((_, _, _, true, _)) = self.lookup_local(name)
                {
                    self.error(
                        "escaping-fn-param",
                        span,
                        format!(
                            "`{name}` is a non-escaping function parameter — call it or \
                             pass it along; storing or returning one needs an effect row \
                             in its type, which arrives in v0.3"
                        ),
                    );
                }
                self.insert_name_res(expr, res);
                ty
            }
            Resolved::BareVariants(candidates) => {
                self.resolve_bare_variant_value(expr, name, &candidates, span)
            }
            Resolved::StructVariants(structure, candidates) => self.resolve_struct_variant_value(
                expr,
                name,
                structure,
                &candidates,
                expected,
                span,
            ),
            Resolved::StructType(id) => self.struct_constructor_value(expr, id),
            Resolved::EnumType(id) => {
                let enum_name = &self.world.enum_info(id).name;
                self.error(
                    "type-as-value",
                    span,
                    format!("`{enum_name}` is a type — construct a value with `{enum_name}.Variant(...)`"),
                );
                Ty::Error
            }
            Resolved::Module(_) => {
                self.error(
                    "module-as-value",
                    span,
                    format!("`{name}` is a module — use one of its items, like `{name}.item`"),
                );
                Ty::Error
            }
            Resolved::MarkedImport(_) => Ty::Error,
            Resolved::AmbiguousBuiltin => {
                self.error(
                    "ambiguous-name",
                    span,
                    format!(
                        "`{name}` is several functions, and a value can only be one of them — call it here, or wrap the one you mean: fn(x) {{ {name}(x) }}"
                    ),
                );
                Ty::Error
            }
            Resolved::Unknown => {
                // A reserved word is not a name the author got wrong; it is a
                // name they are not allowed yet, and the parser said so where
                // they wrote it. Saying `cannot find where` on top of that
                // invents a second mistake — and an unknown name stops effect
                // checking, so the invented one hid a real diagnostic.
                if reserved(name) {
                    return Ty::Error;
                }
                let mut message = format!("cannot find `{name}`");
                // A bare variant name is the mistake this language invites:
                // patterns take one, and `Some`, `None`, `Ok` and `Err` are
                // written bare because the prelude exports them. Edit distance
                // answered with whatever was spelled nearest — `Red` suggested
                // the prelude's `get` — which points away from the fix.
                if let Some(help) = absent_value(name) {
                    message.push_str(help);
                } else if let Some(qualified) = self.variant_named(name) {
                    message.push_str(&format!(" — did you mean `{qualified}`?"));
                } else if let Some(suggestion) = self.suggest(name) {
                    message.push_str(&format!(" — did you mean `{suggestion}`?"));
                }
                self.error("unknown-name", span, message);
                Ty::Error
            }
        }
    }

    fn infer_field(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &ast::Name,
        optional: bool,
        span: Span,
    ) -> Ty {
        // `module.item` and `Enum.Variant` read as field syntax; resolve those first.
        if let ExprKind::Name(base_name) = &self.ast.expr(base).kind
            && !optional
        {
            match self.resolve_field_base_name(base_name, &name.text) {
                Resolved::Module(id) | Resolved::MarkedImport(Some(id)) => {
                    return self.module_member(expr, id, name, span);
                }
                Resolved::MarkedImport(None) => return Ty::Error,
                Resolved::EnumType(id) => {
                    return self.variant_value(expr, id, name, span);
                }
                _ => {}
            }
        }
        if !optional && let Some((enm, _)) = self.module_enum_base(base) {
            return self.variant_value(expr, enm, name, span);
        }
        if self.const_mode {
            self.error(
                "const-expr",
                span,
                "compile-time expressions cannot read fields of runtime values",
            );
            return Ty::Error;
        }

        let base_ty = self.infer_expr(base, None);
        if matches!(self.u.shallow(&base_ty), Ty::Error) {
            return Ty::Error;
        }
        let inner = if optional {
            let elem = self.u.fresh();
            let opt = self.world.option_of(elem.clone());
            let base_span = self.ast.expr(base).span;
            self.unify_at(&base_ty, &opt, base_span, "`?.` needs an Option, and this");
            elem
        } else {
            base_ty
        };

        let field_ty = match self.u.shallow(&inner) {
            Ty::Struct(id, args) => {
                if self.sealed_struct(id, name.span) {
                    return Ty::Error;
                }
                let info = self.world.struct_info(id);
                match info.fields.iter().position(|(n, _)| n == &name.text) {
                    Some(idx) => {
                        self.insert_field_res(expr, idx as u32);
                        info.fields[idx].1.instantiate(&args)
                    }
                    None => {
                        let struct_name = &info.name;
                        self.error(
                            "unknown-field",
                            name.span,
                            format!("`{struct_name}` has no field `{}`", name.text),
                        );
                        Ty::Error
                    }
                }
            }
            Ty::Error | Ty::Never => Ty::Error,
            Ty::Var(_) => {
                self.error(
                    "cannot-infer",
                    span,
                    "the type here isn't known yet — add an annotation",
                );
                Ty::Error
            }
            other => {
                let shown = display(&self.u.resolve(&other), self.world);
                self.error(
                    "unknown-field",
                    name.span,
                    format!("{shown} has no fields — functions are called with `()`"),
                );
                Ty::Error
            }
        };

        if optional {
            self.wrap_optional(expr, field_ty)
        } else {
            field_ty
        }
    }

    fn wrap_optional(&mut self, expr: ExprId, member_ty: Ty) -> Ty {
        let flattens = matches!(
            self.u.shallow(&member_ty),
            Ty::Enum(id, _) if id == self.world.option
        );
        self.insert_opt_flatten(expr, flattens);
        if flattens {
            member_ty
        } else {
            self.world.option_of(member_ty)
        }
    }

    /// `base` shaped like `module.EnumName` — the qualified enum for
    /// cross-module variant access.
    fn module_enum_base(&mut self, base: ExprId) -> Option<(EnumId, ModuleId)> {
        let ExprKind::Field {
            base: inner,
            name,
            optional: false,
        } = &self.ast.expr(base).kind
        else {
            return None;
        };
        let ExprKind::Name(module_name) = &self.ast.expr(*inner).kind else {
            return None;
        };
        let module_name = module_name.clone();
        let type_name = name.text.clone();
        let Resolved::Module(module) = self.resolve_name(&module_name) else {
            return None;
        };
        match self.world.declared_type(module, &type_name) {
            Some(TypeDef::Enum(id)) => {
                self.check_type_visibility(
                    TypeDef::Enum(id),
                    &module_name,
                    self.ast.expr(base).span,
                );
                Some((id, module))
            }
            _ => None,
        }
    }

    fn check_type_visibility(&mut self, def: TypeDef, module_name: &str, span: Span) {
        let (is_pub, name) = match def {
            TypeDef::Struct(id) => {
                let info = self.world.struct_info(id);
                (info.is_pub, info.name.clone())
            }
            TypeDef::Enum(id) => {
                let info = self.world.enum_info(id);
                (info.is_pub, info.name.clone())
            }
        };
        if !is_pub {
            self.error(
                "private-item",
                span,
                format!("`{module_name}.{name}` is private — mark it `pub`"),
            );
        }
    }

    fn sealed_struct(&mut self, id: StructId, span: Span) -> bool {
        let info = self.world.struct_info(id);
        if !info.is_pub || !info.is_opaque || info.module == self.module_id {
            return false;
        }
        let module = info.module;
        let name = info.name.clone();
        self.report_sealed(module, &name, OpaqueNominal::Struct(id), span);
        true
    }

    fn sealed_enum(&mut self, id: EnumId, span: Span) -> bool {
        let info = self.world.enum_info(id);
        if !info.is_pub || !info.is_opaque || info.module == self.module_id {
            return false;
        }
        let module = info.module;
        let name = info.name.clone();
        self.report_sealed(module, &name, OpaqueNominal::Enum(id), span);
        true
    }

    fn report_sealed(&mut self, module: ModuleId, name: &str, nominal: OpaqueNominal, span: Span) {
        let module_name = self.world.module(module).name.clone();
        let qualification = self
            .world
            .module(self.module_id)
            .imports
            .iter()
            .filter_map(|(binding, target)| (*target == module).then_some(binding.as_str()))
            .min()
            .map_or_else(|| module_name.clone(), str::to_string);
        let mut operations: Vec<String> = self
            .world
            .fns
            .iter()
            .filter(|function| {
                function.module == module
                    && function.is_pub
                    && contains_nominal(&function.ret, nominal)
            })
            .map(|function| format!("`{qualification}.{}`", function.name))
            .collect();
        operations.sort();
        operations.dedup();
        let guidance = if operations.is_empty() {
            "this module exposes no public operation that returns it yet".to_string()
        } else {
            format!(
                "public operations that return it: {}",
                operations.join(", ")
            )
        };
        self.error(
            "sealed-representation",
            span,
            format!(
                "`{qualification}.{name}` has a sealed representation outside module `{module_name}` — use its public operations; {guidance}"
            ),
        );
    }

    fn module_member(
        &mut self,
        expr: ExprId,
        module: ModuleId,
        name: &ast::Name,
        span: Span,
    ) -> Ty {
        let module_name = self.world.module(module).name.clone();
        match self.world.declared_type(module, &name.text) {
            Some(TypeDef::Struct(id)) => {
                self.check_type_visibility(TypeDef::Struct(id), &module_name, span);
                if self.sealed_struct(id, span) {
                    return Ty::Error;
                }
                self.insert_name_res(expr, NameRes::StructCtor(id));
                let info = self.world.struct_info(id);
                let bounds = info.bounds.clone();
                let what = info.name.clone();
                let args = self.instantiate(&bounds, &what);
                let fields: Vec<Ty> = info
                    .fields
                    .iter()
                    .map(|(_, t)| t.instantiate(&args))
                    .collect();
                return Ty::Fn(fields, Box::new(Ty::Struct(id, args)));
            }
            Some(TypeDef::Enum(_)) => {
                self.error(
                    "type-as-value",
                    span,
                    format!(
                        "`{module_name}.{0}` is an enum — write `{module_name}.{0}.Variant`",
                        name.text
                    ),
                );
                return Ty::Error;
            }
            None => {}
        }
        match self.world.module(module).values.get(&name.text).cloned() {
            Some(def) => {
                let private = match &def {
                    ValueDef::Fns(set) => set.iter().all(|id| !self.world.fn_info(*id).is_pub),
                    ValueDef::Const(id) => !self.world.const_info(*id).is_pub,
                    _ => false,
                };
                if private {
                    self.error(
                        "private-item",
                        span,
                        format!("`{module_name}.{}` is private — mark it `pub`", name.text),
                    );
                }
                match self.value_def_to_resolved(def) {
                    Resolved::Value(res, ty) => {
                        self.insert_name_res(expr, res);
                        ty
                    }
                    _ => Ty::Error,
                }
            }
            None => {
                self.error(
                    "unknown-name",
                    span,
                    format!("module `{module_name}` has no `{}`", name.text),
                );
                Ty::Error
            }
        }
    }
    fn variant_value(&mut self, expr: ExprId, id: EnumId, name: &ast::Name, span: Span) -> Ty {
        if self.sealed_enum(id, span) {
            return Ty::Error;
        }
        let info = self.world.enum_info(id);
        match info.variant(&name.text) {
            Some(idx) => self.resolved_variant_value(expr, id, idx),
            None => {
                let enum_name = &info.name;
                self.error(
                    "unknown-variant",
                    span,
                    format!("`{enum_name}` has no variant `{}`", name.text),
                );
                Ty::Error
            }
        }
    }

    fn resolve_bare_variant_value(
        &mut self,
        expr: ExprId,
        name: &str,
        candidates: &[(EnumId, u32)],
        span: Span,
    ) -> Ty {
        let [candidate] = candidates else {
            return self.ambiguous_variant(name, candidates, span);
        };
        self.resolved_variant_value(expr, candidate.0, candidate.1)
    }

    fn resolve_struct_variant_value(
        &mut self,
        expr: ExprId,
        name: &str,
        structure: StructId,
        candidates: &[(EnumId, u32)],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let [variant] = candidates else {
            return self.ambiguous_variant(name, candidates, span);
        };
        let Some(expected) = expected.filter(|expected| self.u.is_resolved(expected)) else {
            return self.ambiguous_struct_variant(name, structure, *variant, span);
        };
        let structure_fits = self.struct_constructor_fits(structure, expected);
        let variant_fits = self.variant_value_fits(*variant, expected);
        match (structure_fits, variant_fits) {
            (true, false) => self.struct_constructor_value(expr, structure),
            (false, true) => self.resolved_variant_value(expr, variant.0, variant.1),
            _ => self.ambiguous_struct_variant(name, structure, *variant, span),
        }
    }

    fn struct_constructor_value(&mut self, expr: ExprId, id: StructId) -> Ty {
        if self.sealed_struct(id, self.ast.expr(expr).span) {
            return Ty::Error;
        }
        self.insert_name_res(expr, NameRes::StructCtor(id));
        let info = self.world.struct_info(id);
        let bounds = info.bounds.clone();
        let what = info.name.clone();
        let args = self.instantiate(&bounds, &what);
        self.world.struct_value_type(id, &args)
    }

    fn resolved_variant_value(&mut self, expr: ExprId, enm: EnumId, variant: u32) -> Ty {
        if self.sealed_enum(enm, self.ast.expr(expr).span) {
            return Ty::Error;
        }
        self.insert_name_res(expr, NameRes::Variant(enm, variant));
        let info = self.world.enum_info(enm);
        let bounds = info.bounds.clone();
        let what = info.name.clone();
        let args = self.instantiate(&bounds, &what);
        self.world.variant_value_type(enm, variant, &args)
    }

    fn struct_constructor_fits(&self, id: StructId, expected: &Ty) -> bool {
        let info = self.world.struct_info(id);
        let mut probe = Unifier::default();
        let args = probe.fresh_many(info.generics as usize);
        let fields = info
            .fields
            .iter()
            .map(|(_, ty)| ty.instantiate(&args))
            .collect();
        let candidate = Ty::Fn(fields, Box::new(Ty::Struct(id, args)));
        probe.unify(&candidate, &self.u.resolve(expected)).is_ok()
    }

    fn variant_value_fits(&self, candidate: (EnumId, u32), expected: &Ty) -> bool {
        let (enm, variant) = candidate;
        let info = self.world.enum_info(enm);
        let mut probe = Unifier::default();
        let args = probe.fresh_many(info.generics as usize);
        let candidate = self.world.variant_value_type(enm, variant, &args);
        probe.unify(&candidate, &self.u.resolve(expected)).is_ok()
    }

    fn ambiguous_variant(&mut self, name: &str, candidates: &[(EnumId, u32)], span: Span) -> Ty {
        let mut choices = candidates
            .iter()
            .map(|(enm, _)| format!("{}.{name}", self.enum_qualifier(*enm)))
            .collect::<Vec<_>>();
        choices.sort();
        choices.dedup();
        self.error(
            "ambiguous-variant",
            span,
            format!(
                "`{name}` is declared by more than one enum; write {}",
                choices.join(" or ")
            ),
        );
        Ty::Error
    }

    fn enum_qualifier(&self, enm: EnumId) -> &str {
        self.world
            .module(self.module_id)
            .types
            .iter()
            .filter_map(|(name, definition)| match definition {
                TypeDef::Enum(id) if *id == enm => Some(name.as_str()),
                _ => None,
            })
            .min()
            .unwrap_or(&self.world.enum_info(enm).name)
    }

    fn ambiguous_struct_variant(
        &mut self,
        name: &str,
        structure: StructId,
        variant: (EnumId, u32),
        span: Span,
    ) -> Ty {
        let structure = &self.world.struct_info(structure).name;
        let enm = &self.world.enum_info(variant.0).name;
        self.error(
            "ambiguous-variant",
            span,
            format!(
                "`{name}` could mean the struct constructor `{structure}` or `{enm}.{name}`; qualify the variant or add a constraining type"
            ),
        );
        Ty::Error
    }

    // ---- calls ----

    fn infer_call(&mut self, expr: ExprId, callee: ExprId, args: &[ast::Arg], span: Span) -> Ty {
        if let ExprKind::Name(name) = self.ast.expr(callee).kind.clone() {
            match self.resolve_call_name(&name) {
                Resolved::Value(NameRes::Fn(id), _) => {
                    if self.const_mode {
                        return self.const_call_error(span);
                    }
                    // Overloads are distinguished by their first argument. A
                    // zero-parameter local has no such argument and therefore
                    // cannot overlap a prelude function that does: the local
                    // name is the only callable meaning of `f()`.
                    if self.world.fn_info(id).params.is_empty() {
                        return self.check_fn_call(expr, CallTarget::Fn(id), args, None, span);
                    }
                    // A local definition shadows the prelude, but only when it
                    // *fits*: `fn map(p: Pixel)` beside `[1, 2].map(f)` is one
                    // name over two shapes, and a dot-call resolves it that
                    // way. A direct call has to agree.
                    if self.shares_name_with_prelude(&name) {
                        return self.check_builtin_overload(expr, &name, args, None, span);
                    }
                    return self.check_fn_call(expr, CallTarget::Fn(id), args, None, span);
                }
                Resolved::Value(NameRes::Variant(enm, idx), _) => {
                    return self.check_variant_call(expr, enm, idx, args, span);
                }
                Resolved::BareVariants(candidates) => {
                    let [candidate] = candidates.as_slice() else {
                        let ty = self.ambiguous_variant(&name, &candidates, span);
                        for arg in args {
                            self.infer_arg(arg.value, None, false);
                        }
                        return ty;
                    };
                    return self.check_variant_call(expr, candidate.0, candidate.1, args, span);
                }
                Resolved::StructVariants(structure, candidates) => {
                    return self.check_struct_variant_call(
                        expr,
                        &name,
                        structure,
                        &candidates,
                        args,
                        span,
                    );
                }
                Resolved::Value(NameRes::Builtin(id), _) => {
                    if self.const_mode {
                        return self.const_call_error(span);
                    }
                    return self.check_fn_call(expr, CallTarget::Builtin(id), args, None, span);
                }
                Resolved::AmbiguousBuiltin => {
                    if self.const_mode {
                        return self.const_call_error(span);
                    }
                    return self.check_builtin_overload(expr, &name, args, None, span);
                }
                Resolved::StructType(id) => {
                    return self.check_struct_call(expr, id, args, span);
                }
                Resolved::EnumType(id) => {
                    let enum_name = self.world.enum_info(id).name.clone();
                    self.error(
                        "type-as-value",
                        span,
                        format!("`{enum_name}` is constructed with `{enum_name}.Variant(...)`"),
                    );
                    return Ty::Error;
                }
                _ => {}
            }
        }
        if self.const_mode {
            // Only constructors remain valid in const position; those were
            // handled above (variants) or arrive as method calls (Enum.Variant).
            if !matches!(
                self.ast.expr(callee).kind,
                ExprKind::Name(_) | ExprKind::Field { .. }
            ) {
                return self.const_call_error(span);
            }
        }
        // Anything else: the callee is a value of function type.
        let saved = std::mem::replace(&mut self.allow_fn_param, true);
        let callee_ty = self.infer_expr(callee, None);
        self.allow_fn_param = saved;
        self.check_value_call(expr, callee_ty, args, span)
    }

    fn check_value_call(
        &mut self,
        expr: ExprId,
        callee_ty: Ty,
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        if !self.call_type_args(expr).is_empty() {
            self.error(
                "type-application-value",
                span,
                "explicit type arguments apply to a directly resolved generic callable, not a stored function value",
            );
        }
        match self.u.shallow(&callee_ty) {
            Ty::Fn(params, ret) => {
                let sources = self.check_value_args(&params, args, span);
                self.insert_call_res(
                    expr,
                    CallRes {
                        target: CallTarget::Value,
                        args: sources,
                    },
                );

                (*ret).clone()
            }
            // An unresolved callee is a mark, not a wall: the arguments were
            // still written and the mistakes in them are still mistakes
            // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
            // `g(1, zzz)` reported only the missing `g`, so removing the whole
            // call produced the same diagnostics.
            Ty::Error | Ty::Never => {
                for arg in args {
                    self.infer_arg(arg.value, None, false);
                }
                Ty::Error
            }
            other => {
                let shown = display(&self.u.resolve(&other), self.world);
                self.error(
                    "not-callable",
                    span,
                    format!("this has type {shown}, which is not callable"),
                );
                for arg in args {
                    self.infer_arg(arg.value, None, false);
                }
                Ty::Error
            }
        }
    }

    fn check_value_args(&mut self, params: &[Ty], args: &[ast::Arg], span: Span) -> Vec<ArgSource> {
        if args.len() != params.len() {
            self.error(
                "arity",
                span,
                format!(
                    "this function takes {} argument{}, found {}",
                    params.len(),
                    if params.len() == 1 { "" } else { "s" },
                    args.len()
                ),
            );
        }
        let mut sources = Vec::new();
        for (i, (arg, param)) in args.iter().zip(params).enumerate() {
            if arg.label.is_some() {
                self.error(
                    "unexpected-label",
                    self.ast.expr(arg.value).span,
                    "function values take positional arguments",
                );
            }
            if arg.is_ref {
                self.error(
                    "unexpected-ref",
                    self.ast.expr(arg.value).span,
                    "`&` marks inout parameters; function values have none",
                );
            }
            self.infer_arg(arg.value, Some(param), false);
            sources.push(ArgSource::Given(i as u32));
        }
        for arg in args.iter().skip(params.len()) {
            self.infer_arg(arg.value, None, false);
        }
        sources
    }

    fn check_variant_call(
        &mut self,
        expr: ExprId,
        enm: EnumId,
        idx: u32,
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        if self.sealed_enum(enm, span) {
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let info = self.world.enum_info(enm);
        let variant_name = info.variants[idx as usize].0.clone();
        let bounds = info.bounds.clone();
        let generic_args = self.instantiate_for_call(expr, &bounds, &variant_name, span);
        let payload: Vec<Ty> = info.variants[idx as usize]
            .1
            .iter()
            .map(|t| t.instantiate(&generic_args))
            .collect();
        if payload.is_empty() {
            self.error(
                "variant-arity",
                span,
                format!(
                    "`{variant_name}` carries no values and is already a value; write `{variant_name}` without `()`"
                ),
            );
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Enum(enm, generic_args);
        }
        if args.len() != payload.len() {
            self.error(
                "arity",
                span,
                format!(
                    "`{variant_name}` carries {} value{}, found {}",
                    payload.len(),
                    if payload.len() == 1 { "" } else { "s" },
                    args.len()
                ),
            );
        }
        let mut sources = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            if arg.label.is_some() {
                self.error(
                    "unexpected-label",
                    self.ast.expr(arg.value).span,
                    "enum variants take positional values",
                );
            }
            self.infer_arg(arg.value, payload.get(i), false);
            sources.push(ArgSource::Given(i as u32));
        }
        self.insert_call_res(
            expr,
            CallRes {
                target: CallTarget::Variant(enm, idx),
                args: sources,
            },
        );
        Ty::Enum(enm, generic_args)
    }

    fn check_struct_variant_call(
        &mut self,
        expr: ExprId,
        name: &str,
        structure: StructId,
        candidates: &[(EnumId, u32)],
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        let [variant] = candidates else {
            let ty = self.ambiguous_variant(name, candidates, span);
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return ty;
        };
        let info = self.world.struct_info(structure);
        let fields: Vec<String> = info.fields.iter().map(|(name, _)| name.clone()).collect();
        let struct_shape = args.is_empty() && fields.is_empty()
            || args.iter().any(|arg| {
                arg.label.is_some()
                    || matches!(
                        &self.ast.expr(arg.value).kind,
                        ExprKind::Name(argument) if fields.contains(argument)
                    )
            });
        if struct_shape {
            self.check_struct_call(expr, structure, args, span)
        } else {
            self.check_variant_call(expr, variant.0, variant.1, args, span)
        }
    }
    fn check_struct_call(
        &mut self,
        expr: ExprId,
        id: StructId,
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        if self.sealed_struct(id, span) {
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let info = self.world.struct_info(id);
        let struct_name = info.name.clone();
        let bounds = info.bounds.clone();
        let generic_args = self.instantiate_for_call(expr, &bounds, &struct_name, span);
        let fields: Vec<(String, Ty)> = info
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), t.instantiate(&generic_args)))
            .collect();

        let mut sources: Vec<Option<ArgSource>> = vec![None; fields.len()];
        for (i, arg) in args.iter().enumerate() {
            let arg_span = self.ast.expr(arg.value).span;
            let label = arg
                .label
                .as_ref()
                .map(|label| (label.text.as_str(), label.span))
                .or_else(|| {
                    let ExprKind::Name(name) = &self.ast.expr(arg.value).kind else {
                        return None;
                    };
                    fields
                        .iter()
                        .any(|(field, _)| field == name)
                        .then_some((name.as_str(), arg_span))
                });
            let Some((label, label_span)) = label else {
                self.error(
                    "labels-required",
                    arg_span,
                    format!("`{struct_name}` construction labels every field — `{struct_name}(field: value)`"),
                );
                self.infer_arg(arg.value, None, false);
                continue;
            };
            match fields.iter().position(|(n, _)| n == label) {
                Some(idx) => {
                    if sources[idx].is_some() {
                        self.error(
                            "duplicate-arg",
                            label_span,
                            format!("field `{label}` is given twice"),
                        );
                    }
                    self.infer_arg(arg.value, Some(&fields[idx].1.clone()), false);
                    sources[idx] = Some(ArgSource::Given(i as u32));
                }
                None => {
                    self.error(
                        "unknown-field",
                        label_span,
                        format!("`{struct_name}` has no field `{label}`"),
                    );
                    self.infer_arg(arg.value, None, false);
                }
            }
        }
        let missing: Vec<&str> = fields
            .iter()
            .zip(&sources)
            .filter(|(_, s)| s.is_none())
            .map(|((n, _), _)| n.as_str())
            .collect();
        if !missing.is_empty() {
            self.error(
                "missing-fields",
                span,
                format!("`{struct_name}` is missing: {}", missing.join(", ")),
            );
        }
        self.insert_call_res(
            expr,
            CallRes {
                target: CallTarget::StructCtor(id),
                args: sources.into_iter().flatten().collect(),
            },
        );
        Ty::Struct(id, generic_args)
    }

    /// Calls where the target has named parameters: user functions and builtins.
    /// `receiver` is the dot-form base, filling the first parameter.
    fn check_fn_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: &[ast::Arg],
        receiver: Option<CallReceiver>,
        span: Span,
    ) -> Ty {
        struct ParamView {
            name: Option<String>,
            inout: bool,
            ty: Ty,
            default: Option<ExprId>,
            nonescaping: bool,
        }
        let params: Vec<ParamView>;
        let ret: Ty;
        let generic_args: Vec<Ty>;
        match target {
            CallTarget::Fn(id) => {
                let info = self.world.fn_info(id);
                if info.module != self.module_id && !info.is_pub {
                    self.error(
                        "private-item",
                        span,
                        format!("`{}` is private to its module — mark it `pub`", info.name),
                    );
                }
                let bounds = info.bounds.clone();
                let what = info.name.clone();
                generic_args = self.instantiate_for_call(expr, &bounds, &what, span);
                params = info
                    .params
                    .iter()
                    .map(|p| ParamView {
                        name: p.label.clone(),
                        inout: p.inout,
                        ty: p.ty.instantiate(&generic_args),
                        default: p.default,
                        nonescaping: p.nonescaping,
                    })
                    .collect();
                ret = info.ret.instantiate(&generic_args);
            }
            CallTarget::Builtin(id) => {
                let sig = self.world.builtin(id);
                let bounds = self.builtin_bounds(id);
                generic_args = self.instantiate_for_call(expr, &bounds, sig.name, span);
                match sig.kind {
                    Builtin::MapNew => {
                        self.hash_members
                            .push((HashMember::MapKey, span, generic_args[0].clone()))
                    }
                    Builtin::SetNew => self.hash_members.push((
                        HashMember::SetElement,
                        span,
                        generic_args[0].clone(),
                    )),
                    _ => {}
                }
                params = sig
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, t)| ParamView {
                        name: None,
                        inout: i == 0 && sig.first_inout,
                        ty: t.instantiate(&generic_args),
                        default: None,
                        // No builtin takes a closure; every one that looks like
                        // it does is the Wizzy prelude.
                        nonescaping: false,
                    })
                    .collect();
                ret = sig.ret.instantiate(&generic_args);
            }
            _ => unreachable!("check_fn_call handles fns and builtins"),
        }

        // Map arguments to parameters: positional first, then labeled in any order.
        let offset = usize::from(receiver.is_some());
        let mut filled: Vec<Option<ArgSource>> = vec![None; params.len()];
        if let Some(receiver) = &receiver {
            if params.is_empty() {
                self.error("arity", span, "this function takes no arguments");
            } else {
                match receiver {
                    CallReceiver::Known(recv_expr, recv_ty) => {
                        let recv_span = self.ast.expr(*recv_expr).span;
                        self.unify_at(recv_ty, &params[0].ty.clone(), recv_span, "the receiver");
                    }
                    CallReceiver::Contextual(recv_expr) => {
                        let param = &params[0];
                        let recv_span = self.ast.expr(*recv_expr).span;
                        if param.inout {
                            let place_ty = self.check_place(*recv_expr, true);
                            self.unify_at(&place_ty, &param.ty, recv_span, "the receiver");
                        } else {
                            self.infer_arg(*recv_expr, Some(&param.ty), param.nonescaping);
                        }
                    }
                }
                filled[0] = Some(ArgSource::Receiver);
            }
        }
        let mut seen_label = false;
        for (i, arg) in args.iter().enumerate() {
            let arg_span = self.ast.expr(arg.value).span;
            let param_idx = match &arg.label {
                None => {
                    if seen_label {
                        self.error(
                            "positional-after-label",
                            arg_span,
                            "positional arguments go before labeled ones",
                        );
                    }
                    let idx = i + offset;
                    if idx >= params.len() {
                        // How many it takes, because "too many" leaves the
                        // reader counting — and the count is the whole of what
                        // they need to see the mistake.
                        let takes = params.len();
                        self.error(
                            "arity",
                            arg_span,
                            format!(
                                "this takes {takes} argument{}, and there {} {}",
                                if takes == 1 { "" } else { "s" },
                                if args.len() + offset == 1 {
                                    "is"
                                } else {
                                    "are"
                                },
                                args.len() + offset
                            ),
                        );
                        let extra = self.infer_arg(arg.value, None, false);
                        // No parameter checked this argument, because there is
                        // no parameter — so nothing will ever settle its type,
                        // and every unsettled part would be reported again as a
                        // type nobody can infer. A closure argument costs four
                        // such reports. One mistake, one diagnostic.
                        self.u.mark(&extra);
                        continue;
                    }
                    idx
                }
                Some(label) => {
                    seen_label = true;
                    match params
                        .iter()
                        .position(|p| p.name.as_deref() == Some(&label.text))
                    {
                        Some(idx) => idx,
                        None => {
                            let mut message = format!("no parameter named `{}`", label.text);
                            let names: Vec<&str> =
                                params.iter().filter_map(|p| p.name.as_deref()).collect();
                            if params.iter().all(|p| p.name.is_none()) {
                                message =
                                    "built-in functions take positional arguments".to_string();
                            } else if !names.is_empty() {
                                message
                                    .push_str(&format!(" — parameters are: {}", names.join(", ")));
                            }
                            self.error("unknown-label", label.span, message);
                            self.infer_arg(arg.value, None, false);
                            continue;
                        }
                    }
                }
            };
            if filled[param_idx].is_some() {
                self.error("duplicate-arg", arg_span, "this parameter is already given");
                self.infer_arg(arg.value, None, false);
                continue;
            }
            let param = &params[param_idx];
            if param.inout && !arg.is_ref {
                self.error(
                    "inout-needs-ref",
                    arg_span,
                    "this parameter is inout — pass it as `&name` so the mutation is visible",
                );
            }
            if !param.inout && arg.is_ref {
                self.error(
                    "ref-not-inout",
                    arg_span,
                    "`&` is only for inout parameters",
                );
            }
            let expected = param.ty.clone();
            let nonescaping = param.nonescaping;
            if arg.is_ref {
                let place_ty = self.check_place(arg.value, true);
                self.unify_at(&place_ty, &expected, arg_span, "this inout argument");
            } else {
                self.infer_arg(arg.value, Some(&expected), nonescaping);
            }
            filled[param_idx] = Some(ArgSource::Given(i as u32));
        }

        let mut sources = Vec::new();
        for (i, (param, slot)) in params.iter().zip(&filled).enumerate() {
            match slot {
                Some(source) => sources.push(*source),
                None => match param.default {
                    Some(default) => sources.push(ArgSource::Default(default)),
                    None => {
                        // A builtin's parameters are types rather than
                        // names, so there is nothing to put in backticks:
                        // `#3` reads like a name the caller could have
                        // written, and there is no such name.
                        let message = match &param.name {
                            Some(name) => format!("missing argument `{name}`"),
                            None => format!(
                                "missing the {} argument, which is {}",
                                ordinal(i + 1),
                                self.show(&param.ty)
                            ),
                        };
                        self.error("missing-arg", span, message);
                        sources.push(ArgSource::Given(u32::MAX));
                    }
                },
            }
        }

        // Only an `inout` receiver is storage the call takes; a receiver by
        // value is an ordinary read like any other argument.
        let held_receiver = receiver
            .as_ref()
            .filter(|_| params.first().is_some_and(|p| p.inout))
            .map(|receiver| match receiver {
                CallReceiver::Known(expr, _) | CallReceiver::Contextual(expr) => *expr,
            });
        self.check_exclusivity(args, held_receiver, span);
        self.insert_call_res(
            expr,
            CallRes {
                target,
                args: sources,
            },
        );
        self.call_type_args.push((expr, generic_args));
        // A call is the only expression whose result can be larger than its
        // parts by more than a constant: `fn pair<T>(x: T) -> (T, T)` doubles
        // whatever it is handed, so nesting it doubles per level from source
        // that grows by five characters ([ADR-0121]). Charging the ceiling here
        // stops the growth at the call that crossed it, before the next one
        // copies it.
        self.bounded_type(ret, span, "this call's result")
    }

    /// Picks among the functions one module offers under a name.
    ///
    /// A qualified call names the module it means, so the candidates are that
    /// module's and nothing else — not the caller's, not the prelude's, not a
    /// builtin's.
    fn check_named_overload(
        &mut self,
        expr: ExprId,
        name: &str,
        set: &[FnId],
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        let first = args.first().filter(|arg| arg.label.is_none()).or_else(|| {
            let mut found = args.iter().filter(|arg| {
                arg.label.as_ref().is_some_and(|label| {
                    set.iter().any(|id| {
                        self.world
                            .fn_info(*id)
                            .params
                            .first()
                            .and_then(|param| param.label.as_deref())
                            == Some(label.text.as_str())
                    })
                })
            });
            let first = found.next();
            first.filter(|_| found.next().is_none())
        });
        let Some(first) = first else {
            self.error(
                "ambiguous-call",
                span,
                format!("`{name}` is several functions here, and they are told apart by their first argument"),
            );
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        };
        let first_ty = if first.is_ref {
            self.check_place(first.value, true)
        } else {
            self.infer_arg(first.value, None, false)
        };
        if matches!(self.u.shallow(&first_ty), Ty::Error) {
            for arg in args.iter().filter(|arg| !std::ptr::eq(*arg, first)) {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        if !self.u.is_resolved(&first_ty) {
            self.error(
                "cannot-infer",
                span,
                format!(
                    "the type here isn't known yet, so `{name}` can't be resolved — annotate it"
                ),
            );
            for arg in args.iter().filter(|arg| !std::ptr::eq(*arg, first)) {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let known_first = self.u.known(&first_ty);
        let label_fits: Vec<FnId> = set
            .iter()
            .copied()
            .filter(|id| {
                first.label.as_ref().is_none_or(|label| {
                    self.world
                        .fn_info(*id)
                        .params
                        .first()
                        .and_then(|param| param.label.as_deref())
                        == Some(label.text.as_str())
                })
            })
            .collect();
        let fits = self
            .world
            .function_candidates(
                self.module_id,
                &label_fits,
                &known_first,
                &self.param_bounds,
            )
            .for_checking()
            .functions;
        match fits.as_slice() {
            [id] => self.check_fn_call(expr, CallTarget::Fn(*id), args, None, span),
            [] => {
                let shown = self.show(&first_ty);
                self.error(
                    "no-overload",
                    span,
                    format!("no `{name}` in that module takes {shown} first"),
                );
                for arg in args.iter().filter(|arg| !std::ptr::eq(*arg, first)) {
                    self.infer_arg(arg.value, None, false);
                }
                Ty::Error
            }
            _ => {
                self.error(
                    "ambiguous-call",
                    span,
                    format!("`{name}` matches more than one function in that module"),
                );
                Ty::Error
            }
        }
    }

    /// Whether the prelude also offers something under this name.
    ///
    /// When it does, a call resolves on its first argument rather than taking
    /// whatever the module happens to define — otherwise a direct call and a
    /// dot-call answer differently.
    fn shares_name_with_prelude(&self, name: &str) -> bool {
        self.world.prelude_fns.contains_key(name)
            || matches!(
                self.world.prelude_values.get(name),
                Some(ValueDef::Builtins(set)) if !set.is_empty()
            )
    }

    /// The argument that fills the first parameter, when it was written with
    /// a label rather than by position.
    ///
    /// Which parameter that is depends on the candidate, so this asks every
    /// function under the name what it calls its first parameter and takes
    /// the argument labelled with any of those names. Candidates that happen
    /// to agree on the name are still told apart by the type, as always.
    fn labelled_first<'args>(
        &self,
        name: &str,
        args: &'args [ast::Arg],
    ) -> Result<Option<&'args ast::Arg>, ()> {
        let mut ids: Vec<FnId> = self
            .world
            .module(self.module_id)
            .values
            .get(name)
            .map(|def| def.fns().to_vec())
            .unwrap_or_default();
        if let Some(prelude) = self.world.prelude_fns.get(name) {
            ids.extend(prelude.iter().copied());
        }
        let firsts: Vec<&str> = ids
            .iter()
            .filter_map(|id| self.world.fn_info(*id).params.first())
            .filter_map(|param| param.label.as_deref())
            .collect();
        // A label names one candidate's first parameter. Two *different*
        // such names in one call name two candidates equally, and taking the
        // one written first made `f(a: 1, b: true)` and `f(b: true, a: 1)` —
        // the same call, since a label may be written anywhere — mean
        // different functions, silently. Candidates that happen to agree on
        // the name are still told apart by the type, below.
        let mut named: Vec<&'args ast::Arg> = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for arg in args {
            let Some(label) = arg.label.as_ref() else {
                continue;
            };
            let text = label.text.as_str();
            if firsts.contains(&text) && !seen.contains(&text) {
                seen.push(text);
                named.push(arg);
            }
        }
        match named.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one)),
            _ => Err(()),
        }
    }

    fn checkpoint(&mut self) -> Checkpoint {
        self.transactions += 1;
        Checkpoint {
            u: self.u.checkpoint(),
            body_depth: self.bodies.len(),
            body_locals: self.bodies.iter().map(|body| body.locals.len()).collect(),
            body_captures: self.bodies.iter().map(|body| body.captures.len()).collect(),
            body_scopes: self
                .bodies
                .iter()
                .map(|body| body.scopes.iter().map(Vec::len).collect())
                .collect(),
            body_loops: self.bodies.iter().map(|body| body.loop_depth).collect(),
            diagnostics: self.tables.diagnostics.len(),
            bindings: self.tables.bindings.len(),
            table_holes: self.tables.holes.len(),
            table_undo: self.table_undo.len(),
            body_undo: self.body_undo.len(),
            bound_checks: self.bound_checks.len(),
            span_hint: self.span_hint,
            audit: self.audit.len(),
            expr_tys: self.expr_tys.len(),
            pat_tys: self.pat_tys.len(),
            scope_spans: self.scope_spans.len(),
            holes_found: self.holes_found.len(),
            visible_from: self.visible_from,
            holes: self.holes.len(),
            stmt_results: self.stmt_results.len(),
            hash_members: self.hash_members.len(),
            call_type_args: self.call_type_args.len(),
            const_mode: self.const_mode,
            allow_fn_param: self.allow_fn_param,
            scope_depth: self.scope_depth,
            candidate_probe: self
                .candidate_probe
                .as_ref()
                .map(CandidateProbe::checkpoint),
        }
    }

    fn restore(&mut self, checkpoint: Checkpoint) {
        while self.table_undo.len() > checkpoint.table_undo {
            match self.table_undo.pop().expect("a table write to undo") {
                TableUndo::Name(expr, old, old_storage) => {
                    restore_entry(&mut self.tables.name_res, expr, old);
                    restore_entry(&mut self.tables.storage_roots, expr, old_storage);
                }
                TableUndo::Call(expr, old) => restore_entry(&mut self.tables.call_res, expr, old),
                TableUndo::Field(expr, old) => restore_entry(&mut self.tables.field_res, expr, old),
                TableUndo::Index(expr, old) => {
                    restore_entry(&mut self.tables.index_kind, expr, old)
                }
                TableUndo::Pattern(pat, old) => restore_entry(&mut self.tables.pat_res, pat, old),
                TableUndo::Body(expr, old) => restore_entry(&mut self.tables.bodies, expr, old),
                TableUndo::Closure(expr, old) => {
                    restore_entry(&mut self.tables.closures, expr, old)
                }
                TableUndo::Optional(expr, old) => {
                    restore_entry(&mut self.tables.opt_flatten, expr, old)
                }
            }
        }
        while self.body_undo.len() > checkpoint.body_undo {
            match self.body_undo.pop().expect("a body write to undo") {
                BodyUndo::Used(body, local, old) if body < checkpoint.body_depth => {
                    let binding = self.bodies[body].locals[local]
                        .binding
                        .expect("a scoped local has a binding");
                    let declaration = self.tables.bindings[binding].decl;
                    self.bodies[body].locals[local].used =
                        old || self.recovered_binding_uses.contains(&declaration);
                }
                BodyUndo::Cell(body, slot) if body < checkpoint.body_depth => {
                    self.bodies[body].cells.remove(&slot);
                }
                BodyUndo::CaptureCell(body, slot) if body < checkpoint.body_depth => {
                    self.bodies[body].capture_cells.remove(&slot);
                }
                BodyUndo::Used(..) | BodyUndo::Cell(..) | BodyUndo::CaptureCell(..) => {}
            }
        }
        debug_assert!(self.bodies.len() >= checkpoint.body_depth);
        self.bodies.truncate(checkpoint.body_depth);
        for ((((body, locals), captures), scopes), loop_depth) in self
            .bodies
            .iter_mut()
            .zip(checkpoint.body_locals)
            .zip(checkpoint.body_captures)
            .zip(checkpoint.body_scopes)
            .zip(checkpoint.body_loops)
        {
            debug_assert_eq!(body.scopes.len(), scopes.len());
            debug_assert_eq!(body.loop_depth, loop_depth);
            for (scope, entries) in body.scopes.iter_mut().zip(scopes) {
                scope.truncate(entries);
            }
            body.locals.truncate(locals);
            body.captures.truncate(captures);
        }
        self.tables.diagnostics.truncate(checkpoint.diagnostics);
        self.tables.bindings.truncate(checkpoint.bindings);
        self.tables.holes.truncate(checkpoint.table_holes);
        self.bound_checks.truncate(checkpoint.bound_checks);
        self.span_hint = checkpoint.span_hint;
        self.audit.truncate(checkpoint.audit);
        self.expr_tys.truncate(checkpoint.expr_tys);
        self.pat_tys.truncate(checkpoint.pat_tys);
        self.scope_spans.truncate(checkpoint.scope_spans);
        self.holes_found.truncate(checkpoint.holes_found);
        self.visible_from = checkpoint.visible_from;
        self.holes.truncate(checkpoint.holes);
        self.stmt_results.truncate(checkpoint.stmt_results);
        self.hash_members.truncate(checkpoint.hash_members);
        self.call_type_args.truncate(checkpoint.call_type_args);
        self.const_mode = checkpoint.const_mode;
        self.allow_fn_param = checkpoint.allow_fn_param;
        self.scope_depth = checkpoint.scope_depth;
        match checkpoint.candidate_probe {
            Some(candidate) => self
                .candidate_probe
                .get_or_insert_with(CandidateProbe::default)
                .restore(candidate),
            None => self.candidate_probe = None,
        }
        self.u.rollback(checkpoint.u);
        self.transactions -= 1;
        debug_assert!(
            self.transactions > 0 || (self.table_undo.is_empty() && self.body_undo.is_empty())
        );
    }

    fn commit(&mut self, checkpoint: Checkpoint) {
        self.u.commit(checkpoint.u);
        debug_assert!(self.transactions > 0);
        self.transactions -= 1;
        if self.transactions == 0 {
            debug_assert_eq!(checkpoint.table_undo, 0);
            debug_assert_eq!(checkpoint.body_undo, 0);
            self.table_undo.clear();
            self.body_undo.clear();
        }
    }

    fn probe_start(&self) -> ProbeStart {
        ProbeStart {
            diagnostics: self.tables.diagnostics.len(),
            audit: self.audit.len(),
            holes_found: self.holes_found.len(),
            holes: self.holes.len(),
            stmt_results: self.stmt_results.len(),
            hash_members: self.hash_members.len(),
            bound_checks: self.bound_checks.len(),
            expr_tys: self.expr_tys.len(),
        }
    }

    fn used_since(&self, checkpoint: &Checkpoint) -> Vec<(usize, usize)> {
        let mut used: Vec<_> = self.body_undo[checkpoint.body_undo..]
            .iter()
            .filter_map(|undo| match undo {
                BodyUndo::Used(body, local, false)
                    if *body < checkpoint.body_depth && *local < checkpoint.body_locals[*body] =>
                {
                    Some((*body, *local))
                }
                _ => None,
            })
            .collect();
        used.sort_unstable();
        used.dedup();
        used
    }

    fn apply_used(&mut self, used: &[(usize, usize)]) {
        for &(body, local) in used {
            self.mark_used(body, local);
        }
    }

    fn probe_call(&mut self, check: impl FnOnce(&mut Self)) -> ProbeOutcome {
        debug_assert!(self.candidate_probe.is_none());
        let checkpoint = self.checkpoint();
        let start = self.probe_start();
        self.candidate_probe = Some(CandidateProbe::default());
        check(self);
        let probe = self
            .candidate_probe
            .take()
            .expect("an open candidate probe");
        let viability = if probe.missing {
            ProbeViability::Invalid
        } else if self.probe_is_viable(start, &probe) {
            if probe.potential {
                ProbeViability::Potential
            } else {
                ProbeViability::Viable
            }
        } else {
            ProbeViability::Invalid
        };
        let used = self.used_since(&checkpoint);
        self.restore(checkpoint);
        self.apply_used(&used);
        ProbeOutcome {
            viability,
            missing: probe.missing,
            used,
        }
    }

    fn recover_call_inputs(&mut self, expr: ExprId, args: &[ast::Arg]) -> bool {
        if let Some(missing) = self.recovered_inputs.get(&expr) {
            return *missing;
        }
        let (mut bindings, slots) = self.recovery_bindings();
        let mut uses = HashSet::new();
        let mut missing = false;
        for arg in args {
            missing |= self.recover_input_expr(arg.value, &mut bindings, &mut uses);
        }
        self.recovered_inputs.insert(expr, missing);
        let mut used_slots: Vec<_> = uses
            .iter()
            .filter_map(|span| slots.get(span).copied())
            .collect();
        used_slots.sort_unstable();
        used_slots.dedup();
        self.recovered_binding_uses.extend(uses);
        for (body, local) in used_slots {
            if !self.bodies[body].locals[local].used {
                self.mark_used(body, local);
            }
        }
        missing
    }

    fn recovery_bindings(&self) -> (RecoveryBindings, HashMap<Span, (usize, usize)>) {
        let mut recovered = RecoveryBindings::default();
        let mut slots = HashMap::new();
        recovered.push_scope();
        for (body, context) in self.bodies.iter().enumerate() {
            for scope in &context.scopes {
                for (name, slot) in scope {
                    let local = *slot as usize;
                    let binding = context.locals[local]
                        .binding
                        .expect("a scoped local has a binding");
                    let declaration = self.tables.bindings[binding].decl;
                    recovered.bind(name.clone(), vec![declaration]);
                    slots.insert(declaration, (body, local));
                }
            }
        }
        (recovered, slots)
    }

    fn recover_input_expr(
        &mut self,
        expr: ExprId,
        bindings: &mut RecoveryBindings,
        uses: &mut HashSet<Span>,
    ) -> bool {
        let cut_short = self.ast.cut_short(expr);
        let missing = match self.ast.expr(expr).kind.clone() {
            ExprKind::Missing => true,
            ExprKind::Name(name) => {
                if let Some(declarations) = bindings.resolve(&name) {
                    uses.extend(declarations.iter().copied());
                }
                false
            }
            ExprKind::Field { base, .. } => self.recover_input_expr(base, bindings, uses),
            ExprKind::MethodCall {
                base,
                type_args,
                args,
                ..
            } => {
                let mut missing = self.recover_input_expr(base, bindings, uses);
                for ty in type_args {
                    missing |= self.recovery_type_missing(ty);
                }
                let mut args_missing = false;
                for arg in &args {
                    args_missing |= self.recover_input_expr(arg.value, bindings, uses);
                }
                self.recovered_inputs.insert(expr, args_missing);
                missing |= args_missing;
                missing
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                let mut missing = self.recover_input_expr(callee, bindings, uses);
                for ty in type_args {
                    missing |= self.recovery_type_missing(ty);
                }
                for arg in &args {
                    missing |= self.recover_input_expr(arg.value, bindings, uses);
                }
                missing
            }
            ExprKind::Index { base, index } => {
                let mut missing = self.recover_input_expr(base, bindings, uses);
                missing |= self.recover_input_expr(index, bindings, uses);
                missing
            }
            ExprKind::Range { start, end, .. } => {
                let mut missing = self.recover_input_expr(start, bindings, uses);
                missing |= self.recover_input_expr(end, bindings, uses);
                missing
            }
            ExprKind::Unary { operand, .. } | ExprKind::Try(operand) => {
                self.recover_input_expr(operand, bindings, uses)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                let mut missing = self.recover_input_expr(lhs, bindings, uses);
                missing |= self.recover_input_expr(rhs, bindings, uses);
                missing
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let mut missing = self.recover_input_expr(cond, bindings, uses);
                missing |= self.recover_input_expr(then_branch, bindings, uses);
                if let Some(other) = else_branch {
                    missing |= self.recover_input_expr(other, bindings, uses);
                }
                missing
            }
            ExprKind::Match { scrutinee, arms } => {
                let mut missing = self.recover_input_expr(scrutinee, bindings, uses);
                for arm in arms {
                    bindings.push_scope();
                    missing |= self.recovery_pattern_missing(arm.pat);
                    self.bind_recovery_match_pattern(arm.pat, bindings);
                    if let Some(guard) = arm.guard {
                        missing |= self.recover_input_expr(guard, bindings, uses);
                    }
                    missing |= self.recover_input_expr(arm.body, bindings, uses);
                    bindings.pop_scope();
                }
                missing
            }
            ExprKind::Block(block) => {
                bindings.push_scope();
                let mut missing = false;
                for stmt in &block.stmts {
                    missing |= self.recover_input_stmt(stmt, bindings, uses);
                }
                if let Some(tail) = block.tail {
                    missing |= self.recover_input_expr(tail, bindings, uses);
                }
                bindings.pop_scope();
                missing
            }
            ExprKind::Closure { params, ret, body } => {
                let mut missing = ret.is_some_and(|ty| self.recovery_type_missing(ty));
                bindings.push_scope();
                for param in params {
                    if let Some(ty) = param.ty {
                        missing |= self.recovery_type_missing(ty);
                    }
                    self.bind_recovery_let_pattern(param.pattern, bindings);
                }
                missing |= self.recover_input_expr(body, bindings, uses);
                bindings.pop_scope();
                missing
            }
            ExprKind::Spawn(body) | ExprKind::Scope { body, .. } => {
                self.recover_input_expr(body, bindings, uses)
            }
            ExprKind::Str(parts) => {
                let mut missing = false;
                for part in parts {
                    if let StrPart::Hole { expr, .. } = part {
                        missing |= self.recover_input_expr(expr, bindings, uses);
                    }
                }
                missing
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                let mut missing = false;
                for item in items {
                    missing |= self.recover_input_expr(item, bindings, uses);
                }
                missing
            }
            ExprKind::MapLit(entries) => {
                let mut missing = false;
                for (key, value) in entries {
                    missing |= self.recover_input_expr(key, bindings, uses);
                    missing |= self.recover_input_expr(value, bindings, uses);
                }
                missing
            }
            ExprKind::Return(Some(value)) => self.recover_input_expr(value, bindings, uses),
            ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Return(None)
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => false,
        };
        cut_short || missing
    }

    fn recover_input_stmt(
        &mut self,
        stmt: &ast::Stmt,
        bindings: &mut RecoveryBindings,
        uses: &mut HashSet<Span>,
    ) -> bool {
        match stmt.kind.clone() {
            ast::StmtKind::Let {
                target, ty, value, ..
            } => {
                let mut missing = ty.is_some_and(|ty| self.recovery_type_missing(ty));
                missing |= self.recover_input_expr(value, bindings, uses);
                missing |= self.recovery_pattern_missing(target);
                self.bind_recovery_let_pattern(target, bindings);
                missing
            }
            ast::StmtKind::Assign { target, value, .. } => {
                let mut missing = self.recover_input_expr(target, bindings, uses);
                missing |= self.recover_input_expr(value, bindings, uses);
                missing
            }
            ast::StmtKind::Expr(expr) => self.recover_input_expr(expr, bindings, uses),
            ast::StmtKind::Loop(loop_) => match loop_ {
                ast::LoopKind::Iter {
                    pat,
                    iterable,
                    body,
                    ..
                } => {
                    let mut missing = self.recover_input_expr(iterable, bindings, uses);
                    missing |= self.recovery_pattern_missing(pat);
                    bindings.push_scope();
                    self.bind_recovery_let_pattern(pat, bindings);
                    missing |= self.recover_input_expr(body, bindings, uses);
                    bindings.pop_scope();
                    missing
                }
                ast::LoopKind::While {
                    condition: cond,
                    body,
                } => {
                    let mut missing = self.recover_input_expr(cond, bindings, uses);
                    missing |= self.recover_input_expr(body, bindings, uses);
                    missing
                }
                ast::LoopKind::Infinite { body } => self.recover_input_expr(body, bindings, uses),
            },
            ast::StmtKind::Assert { cond, message } => {
                let mut missing = self.recover_input_expr(cond, bindings, uses);
                if let Some(message) = message {
                    missing |= self.recover_input_expr(message, bindings, uses);
                }
                missing
            }
        }
    }

    fn bind_recovery_let_pattern(&self, pat: PatId, bindings: &mut RecoveryBindings) {
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Wildcard(refused) => {
                for pat in refused {
                    self.bind_recovery_mark_pattern(pat, bindings);
                }
            }
            ast::PatKind::Path {
                segments,
                args: None,
            } if segments.len() == 1 => {
                bindings.bind(segments[0].text.clone(), vec![self.ast.pat(pat).span]);
            }
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                for part in parts {
                    self.bind_recovery_let_pattern(part, bindings);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in args.args {
                    self.bind_recovery_let_pattern(arg.pat, bindings);
                }
            }
            ast::PatKind::Missing
            | ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. }
            | ast::PatKind::Path { .. } => {}
        }
    }

    fn bind_recovery_mark_pattern(&self, pat: PatId, bindings: &mut RecoveryBindings) {
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Tuple(refused) => {
                for pat in refused {
                    self.bind_recovery_mark_pattern(pat, bindings);
                }
            }
            ast::PatKind::Path { segments, args } => match args {
                Some(args) => {
                    for arg in args.args {
                        self.bind_recovery_mark_pattern(arg.pat, bindings);
                    }
                }
                None if segments.len() == 1 => {
                    bindings.bind(segments[0].text.clone(), vec![self.ast.pat(pat).span]);
                }
                None => {}
            },
            ast::PatKind::Missing
            | ast::PatKind::Wildcard(_)
            | ast::PatKind::Or(_)
            | ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. } => {}
        }
    }

    fn bind_recovery_match_pattern(&self, pat: PatId, bindings: &mut RecoveryBindings) {
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Wildcard(refused) => {
                for pat in refused {
                    self.bind_recovery_mark_pattern(pat, bindings);
                }
            }
            ast::PatKind::Tuple(refused) => {
                for pat in refused {
                    self.bind_recovery_match_pattern(pat, bindings);
                }
            }
            ast::PatKind::Path { segments, args } => match args {
                Some(args) => {
                    for arg in args.args {
                        self.bind_recovery_match_pattern(arg.pat, bindings);
                    }
                }
                None if segments.len() == 1 => {
                    let name = segments[0].text.clone();
                    let mut declarations = vec![self.ast.pat(pat).span];
                    if !self.world.bare_variants(self.module_id, &name).is_empty()
                        && let Some(outer) = bindings.resolve(&name)
                    {
                        declarations.extend_from_slice(outer);
                    }
                    bindings.bind(name, declarations);
                }
                None => {}
            },
            ast::PatKind::Or(alternatives) => {
                if let Some(first) = alternatives.first() {
                    self.bind_recovery_match_pattern(*first, bindings);
                }
            }
            ast::PatKind::Missing
            | ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. } => {}
        }
    }

    fn recovery_pattern_missing(&self, pat: PatId) -> bool {
        match &self.ast.pat(pat).kind {
            ast::PatKind::Missing => true,
            ast::PatKind::Wildcard(parts)
            | ast::PatKind::Tuple(parts)
            | ast::PatKind::Or(parts) => {
                let mut missing = false;
                for &part in parts {
                    missing |= self.recovery_pattern_missing(part);
                }
                missing
            }
            ast::PatKind::Path { args, .. } => {
                let mut missing = false;
                if let Some(args) = args {
                    for arg in &args.args {
                        missing |= self.recovery_pattern_missing(arg.pat);
                    }
                }
                missing
            }
            ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. } => false,
        }
    }

    fn recovery_type_missing(&self, ty: ast::TypeId) -> bool {
        match &self.ast.ty(ty).kind {
            ast::TypeRefKind::Missing => true,
            ast::TypeRefKind::Path { args, .. } | ast::TypeRefKind::Tuple(args) => {
                let mut missing = false;
                for &arg in args {
                    missing |= self.recovery_type_missing(arg);
                }
                missing
            }
            ast::TypeRefKind::Optional(inner) => self.recovery_type_missing(*inner),
            ast::TypeRefKind::Fn { params, ret, .. } => {
                let mut missing = false;
                for &param in params {
                    missing |= self.recovery_type_missing(param);
                }
                if let Some(ret) = ret {
                    missing |= self.recovery_type_missing(*ret);
                }
                missing
            }
        }
    }

    fn probe_is_viable(&mut self, start: ProbeStart, probe: &CandidateProbe) -> bool {
        if self.expr_tys[start.expr_tys..]
            .iter()
            .enumerate()
            .any(|(offset, (_, ty))| {
                matches!(self.u.shallow(ty), Ty::Error)
                    && probe
                        .tainted_expr_tys
                        .binary_search(&(start.expr_tys + offset))
                        .is_err()
            })
        {
            return false;
        }
        let found_holes: Vec<Ty> = self.holes_found[start.holes_found..]
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect();
        for ty in &found_holes {
            self.u.mark(ty);
        }

        let display_holes: Vec<_> = self.holes[start.holes..]
            .iter()
            .map(|hole| (hole.ty.clone(), hole.format, hole.span))
            .collect();
        for (hole_ty, format, span) in display_holes {
            let ty = self.u.resolve(&hole_ty);
            if !traits::holds_from(
                self.world,
                self.module_id,
                &ty,
                Trait::Show,
                &self.param_bounds,
            ) {
                return false;
            }
            if let Some(spec) = format {
                self.check_format(&ty, &spec, span);
            }
        }
        if self.tables.diagnostics[start.diagnostics..]
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            return false;
        }
        if self.audit[start.audit..]
            .iter()
            .enumerate()
            .any(|(offset, (_, ty))| {
                !self.u.is_resolved(ty)
                    && probe
                        .tainted_audit
                        .binary_search(&(start.audit + offset))
                        .is_err()
            })
        {
            return false;
        }
        if self.stmt_results[start.stmt_results..]
            .iter()
            .any(|(_, ty)| {
                let ty = self.u.resolve(ty);
                !(ty.is_unit() || matches!(ty, Ty::Never | Ty::Error))
            })
        {
            return false;
        }
        for (kind, span, ty) in &self.hash_members[start.hash_members..] {
            let mut diagnostics = Vec::new();
            let ty = self.u.resolve(ty);
            match kind {
                HashMember::MapKey => self.world.require_hashable_key(
                    self.module_id,
                    &ty,
                    &self.param_bounds,
                    &self.generic_names,
                    *span,
                    &mut diagnostics,
                ),
                HashMember::SetElement => self.world.require_hashable_set_element(
                    self.module_id,
                    &ty,
                    &self.param_bounds,
                    &self.generic_names,
                    *span,
                    &mut diagnostics,
                ),
            }
            if diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error)
            {
                return false;
            }
        }
        if self.bound_checks[start.bound_checks..].iter().any(|check| {
            let ty = self.u.resolve(&check.ty);
            !traits::holds_from(
                self.world,
                self.module_id,
                &ty,
                check.wanted,
                &self.param_bounds,
            )
        }) {
            return false;
        }
        true
    }

    fn record_ambiguous_holes(&mut self, args: &[ast::Arg]) {
        let mut holes = Vec::new();
        let mut missing = false;
        for arg in args {
            collect_recovery_marks(self.ast, arg.value, &mut holes, &mut missing);
        }
        holes.sort_unstable_by_key(|expr| expr.0);
        holes.dedup();
        for expr in holes {
            let ty = self.u.fresh();
            self.holes_found.push((expr, ty.clone()));
            self.audit.push((self.ast.expr(expr).span, ty.clone()));
            self.expr_tys.push((expr, ty));
        }
    }

    /// Every function and builtin whose first parameter takes this receiver.
    fn dot_candidates(&self, name: &str, recv_ty: &Ty) -> Vec<CallTarget> {
        self.dot_candidates_for_use(name, recv_ty, ReceiverUse::Any)
    }

    fn dot_candidates_for_use(
        &self,
        name: &str,
        recv_ty: &Ty,
        receiver_use: ReceiverUse,
    ) -> Vec<CallTarget> {
        let receiver = self.u.known(recv_ty);
        let found = self
            .world
            .ufcs_candidates_for_use(
                self.module_id,
                name,
                &receiver,
                receiver_use,
                &self.param_bounds,
            )
            .for_checking();
        found
            .functions
            .into_iter()
            .map(CallTarget::Fn)
            .chain(found.builtins.into_iter().map(CallTarget::Builtin))
            .collect()
    }

    fn contextual_receiver_expected(&mut self, target: CallTarget) -> Option<(Ty, bool, bool)> {
        match target {
            CallTarget::Fn(id) => {
                let info = self.world.fn_info(id);
                let first = info.params.first()?;
                let args = self.u.fresh_many(info.bounds.len());
                Some((first.ty.instantiate(&args), first.nonescaping, first.inout))
            }
            CallTarget::Builtin(id) => {
                let sig = self.world.builtin(id);
                let first = sig.params.first()?;
                let args = self.u.fresh_many(sig.generics as usize);
                Some((first.instantiate(&args), false, sig.first_inout))
            }
            _ => None,
        }
    }

    fn contextual_receiver_selects(
        &mut self,
        target: CallTarget,
        base: ExprId,
        name: &str,
    ) -> bool {
        self.probe_call(|checker| {
            let Some((expected, nonescaping, inout)) = checker.contextual_receiver_expected(target)
            else {
                return;
            };
            let receiver = if inout {
                let receiver = checker.check_place(base, true);
                checker.unify_at(
                    &receiver,
                    &expected,
                    checker.ast.expr(base).span,
                    "the receiver",
                );
                receiver
            } else {
                checker.infer_arg(base, Some(&expected), nonescaping)
            };
            let receiver = checker.u.known(&receiver);
            let found = checker
                .world
                .ufcs_candidates(checker.module_id, name, &receiver, &checker.param_bounds)
                .for_checking();
            let selected = match target {
                CallTarget::Fn(id) => found.functions.contains(&id),
                CallTarget::Builtin(id) => found.builtins.contains(&id),
                _ => false,
            };
            if !selected {
                checker.error(
                    "unknown-method",
                    checker.ast.expr(base).span,
                    "receiver mismatch",
                );
            }
        })
        .is_possible()
    }

    fn try_contextual_method_call(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &str,
        args: &[ast::Arg],
        span: Span,
    ) -> Option<Ty> {
        let pool = self.world.ufcs_candidate_pool(self.module_id, name);
        let targets: Vec<_> = pool
            .functions
            .into_iter()
            .map(CallTarget::Fn)
            .chain(pool.builtins.into_iter().map(CallTarget::Builtin))
            .collect();
        let selected: Vec<_> = targets
            .into_iter()
            .filter(|target| self.contextual_receiver_selects(*target, base, name))
            .collect();
        let [target] = selected.as_slice() else {
            return None;
        };
        Some(self.check_fn_call(
            expr,
            *target,
            args,
            Some(CallReceiver::Contextual(base)),
            span,
        ))
    }

    fn probe_method_candidates(
        &mut self,
        expr: ExprId,
        args: &[ast::Arg],
        receiver: &MethodReceiver,
        span: Span,
        candidates: &[CallTarget],
    ) -> Vec<(CallTarget, ProbeOutcome)> {
        candidates
            .iter()
            .copied()
            .map(|target| {
                let probe = self.probe_call(|checker| {
                    checker.check_method_ufcs_call(
                        expr,
                        target,
                        args,
                        MethodReceiver {
                            expr: receiver.expr,
                            ty: receiver.ty.clone(),
                            optional: receiver.optional,
                        },
                        span,
                    );
                });
                (target, probe)
            })
            .collect()
    }

    /// [ADR-0092] gives the name to a *fitting* local function. When the tier that
    /// won shadowing cannot accept this call, the tiers it hid get their turn, so a
    /// wrapper like `fn get(xs: List<Int>, i: Int, fallback: Int)` does not make the
    /// prelude's `get` unreachable from inside its own body.
    #[allow(clippy::too_many_arguments)]
    fn shadowed_fallback(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &ast::Name,
        recv_ty: &Ty,
        optional: bool,
        args: &[ast::Arg],
        span: Span,
        candidates: &[CallTarget],
    ) -> Option<CallTarget> {
        if candidates.is_empty() || !self.u.is_resolved(recv_ty) {
            return None;
        }
        // A tier that won on a bound-rejected candidate keeps the name: the author
        // wrote that function for this receiver, so `missing-bound` is the answer,
        // not a silent fall-through to something that satisfies the bound.
        if self
            .world
            .ufcs_candidates(
                self.module_id,
                &name.text,
                &self.u.known(recv_ty),
                &self.param_bounds,
            )
            .is_empty()
        {
            return None;
        }
        let receiver = MethodReceiver {
            expr: base,
            ty: recv_ty.clone(),
            optional,
        };
        let hidden = self
            .world
            .shadowed_dot_candidates(
                self.module_id,
                &name.text,
                &self.u.known(recv_ty),
                ReceiverUse::Any,
                &self.param_bounds,
            )
            .for_checking();
        if hidden.is_empty() {
            return None;
        }
        if self
            .probe_method_candidates(expr, args, &receiver, span, candidates)
            .iter()
            .any(|(_, probe)| probe.is_possible())
        {
            return None;
        }
        let hidden: Vec<CallTarget> = hidden
            .functions
            .into_iter()
            .map(CallTarget::Fn)
            .chain(hidden.builtins.into_iter().map(CallTarget::Builtin))
            .collect();
        let viable: Vec<CallTarget> = self
            .probe_method_candidates(expr, args, &receiver, span, &hidden)
            .into_iter()
            .filter(|(_, probe)| probe.is_possible())
            .map(|(target, _)| target)
            .collect();
        match viable.as_slice() {
            [target] => Some(*target),
            _ => None,
        }
    }

    /// The direct form of [`Self::shadowed_fallback`]. Both spellings resolve to
    /// the same function, so a call the winning tier cannot accept has to fall
    /// through here too or `get(xs, i)` and `xs.get(i)` stop agreeing.
    #[allow(clippy::too_many_arguments)]
    fn shadowed_direct_fallback(
        &mut self,
        expr: ExprId,
        name: &str,
        args: &[ast::Arg],
        receiver: &Option<(ExprId, Ty)>,
        known_first: &Ty,
        span: Span,
        found: &UfcsCandidates,
    ) -> Option<UfcsCandidates> {
        if found.is_empty() || !self.u.is_resolved(known_first) {
            return None;
        }
        let raw = if receiver.is_some() {
            self.world
                .ufcs_candidates(self.module_id, name, known_first, &self.param_bounds)
        } else {
            self.world.direct_receiver_candidates(
                self.module_id,
                name,
                known_first,
                &self.param_bounds,
            )
        };
        if raw.is_empty() {
            return None;
        }
        let hidden = self
            .world
            .shadowed_direct_candidates(self.module_id, name, known_first, &self.param_bounds)
            .for_checking();
        if hidden.is_empty() {
            return None;
        }
        let targets = |set: &UfcsCandidates| -> Vec<CallTarget> {
            set.functions
                .iter()
                .copied()
                .map(CallTarget::Fn)
                .chain(set.builtins.iter().copied().map(CallTarget::Builtin))
                .collect()
        };
        if targets(found)
            .into_iter()
            .any(|target| self.probe_direct_call(expr, target, args, receiver, span))
        {
            return None;
        }
        let viable: Vec<CallTarget> = targets(&hidden)
            .into_iter()
            .filter(|target| self.probe_direct_call(expr, *target, args, receiver, span))
            .collect();
        match viable.as_slice() {
            [target] => match *target {
                CallTarget::Fn(id) => Some(UfcsCandidates::just_function(id)),
                CallTarget::Builtin(id) => Some(UfcsCandidates::just_builtin(id)),
                _ => None,
            },
            _ => None,
        }
    }

    fn probe_direct_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: &[ast::Arg],
        receiver: &Option<(ExprId, Ty)>,
        span: Span,
    ) -> bool {
        let receiver = receiver
            .as_ref()
            .map(|(expr, ty)| CallReceiver::Known(*expr, ty.clone()));
        self.probe_call(|checker| {
            checker.check_fn_call(expr, target, args, receiver, span);
        })
        .is_possible()
    }

    /// An overloaded name resolves on the type of its first argument, whether
    /// the candidates are builtins or written in Wizzy.
    fn check_builtin_overload(
        &mut self,
        expr: ExprId,
        name: &str,
        args: &[ast::Arg],
        receiver: Option<(ExprId, Ty)>,
        span: Span,
    ) -> Ty {
        let first = match args.first() {
            Some(arg) if arg.label.is_none() => Some(arg),
            // A label is the parameter's real name and may be written
            // anywhere, so a labelled first argument is not a missing one.
            _ => match self.labelled_first(name, args) {
                Ok(found) => found,
                Err(()) => {
                    self.error(
                        "ambiguous-call",
                        span,
                        format!(
                            "`{name}` is several functions, and these labels name more than one of them first"
                        ),
                    );
                    for arg in args {
                        self.infer_arg(arg.value, None, false);
                    }
                    return Ty::Error;
                }
            },
        };
        let before = receiver.is_none().then(|| self.checkpoint());
        let first_ty = match &receiver {
            Some((_, ty)) => ty.clone(),
            None => match first {
                Some(arg) => {
                    if arg.is_ref {
                        self.check_place(arg.value, true)
                    } else {
                        self.infer_arg(arg.value, None, false)
                    }
                }
                None => {
                    self.error(
                        "ambiguous-name",
                        span,
                        format!(
                            "`{name}` is several functions, and which one this is depends on its first argument"
                        ),
                    );
                    if let Some(before) = before {
                        self.commit(before);
                    }
                    return Ty::Error;
                }
            },
        };
        // Functions under this name are candidates on the same footing —
        // the module's own, then the prelude's. A builtin and a function can
        // share a name (`map` is a builtin on `Option` and a prelude function
        // on `List`), and only the first argument tells them apart.
        // Nearer definitions shadow further ones — a module's own before the
        // prelude's, and both before a builtin. Ambiguity is only ever among
        // candidates at the same distance, which is what keeps it reportable:
        // there is no name for "the prelude" to qualify a call with.
        // A first argument that is already a mark tells us nothing about
        // which function this is, and saying so is a second complaint about a
        // mistake the reader has been told about
        // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
        if matches!(self.u.shallow(&first_ty), Ty::Error) {
            let done = first.map(|arg| arg.value);
            for arg in args.iter().filter(|arg| Some(arg.value) != done) {
                self.infer_arg(arg.value, None, false);
            }
            if let Some(before) = before {
                self.commit(before);
            }
            return Ty::Error;
        }
        let unresolved_first = !self.u.is_resolved(&first_ty);
        let known_first = self.u.known(&first_ty);
        let found = if receiver.is_some() {
            self.world
                .ufcs_candidates(self.module_id, name, &known_first, &self.param_bounds)
        } else {
            self.world.direct_receiver_candidates(
                self.module_id,
                name,
                &known_first,
                &self.param_bounds,
            )
        }
        .for_checking();
        let found = self
            .shadowed_direct_fallback(expr, name, args, &receiver, &known_first, span, &found)
            .unwrap_or(found);
        let fn_matches = found.functions;
        let matches = found.builtins;
        if let [id] = fn_matches.as_slice() {
            // Asking what the first argument is, to find out which function
            // this is, is not checking it: `check_fn_call` infers it again
            // against the parameter it landed on, and reports there with the
            // expected type in hand. Keeping both said every mistake inside
            // that argument twice.
            if let Some(before) = before {
                self.restore(before);
            }
            return self.check_fn_call(
                expr,
                CallTarget::Fn(*id),
                args,
                receiver.map(|(expr, ty)| CallReceiver::Known(expr, ty)),
                span,
            );
        }
        if fn_matches.len() > 1 {
            self.error(
                if unresolved_first {
                    "cannot-infer"
                } else {
                    "ambiguous-call"
                },
                span,
                if unresolved_first {
                    format!(
                        "the type here isn't known yet, so `{name}` can't be resolved — annotate it"
                    )
                } else {
                    format!(
                        "`{name}` is several functions here, and more than one takes {} first",
                        self.show(&first_ty)
                    )
                },
            );
            if let Some(before) = before {
                self.commit(before);
            }
            return Ty::Error;
        }
        let result = match matches.as_slice() {
            [] => {
                let shown = self.show(&first_ty);
                self.error(
                    "no-overload",
                    span,
                    format!("`{name}` does not accept {shown}"),
                );
                // Every argument but the one already inferred. Skipping
                // `args[0]` assumed that was the one, which stopped being
                // true when a label could pick a later argument instead —
                // and an undefined name inside `args[0]` then went
                // unreported because nothing ever looked at it.
                let done = first.map(|arg| arg.value);
                for arg in args.iter().filter(|arg| Some(arg.value) != done) {
                    self.infer_arg(arg.value, None, false);
                }
                Ty::Error
            }
            [id] => {
                let id = *id;
                match receiver {
                    Some(r) => self.check_fn_call(
                        expr,
                        CallTarget::Builtin(id),
                        args,
                        Some(CallReceiver::Known(r.0, r.1)),
                        span,
                    ),
                    None => {
                        // First argument is already inferred; re-run mapping with the rest.
                        let sig = self.world.builtin(id);
                        let bounds = self.builtin_bounds(id);
                        let generic_args = self.instantiate_for_call(expr, &bounds, sig.name, span);
                        let params: Vec<Ty> = sig
                            .params
                            .iter()
                            .map(|t| t.instantiate(&generic_args))
                            .collect();
                        if sig.first_inout {
                            match args.first() {
                                Some(arg) if arg.is_ref => {}
                                Some(arg) => {
                                    self.error(
                                        "inout-needs-ref",
                                        self.ast.expr(arg.value).span,
                                        "this parameter is inout — pass it as `&name`",
                                    );
                                }
                                None => {}
                            }
                        } else if args.first().is_some_and(|a| a.is_ref) {
                            self.error(
                                "ref-not-inout",
                                self.ast.expr(args[0].value).span,
                                "`&` is only for inout parameters",
                            );
                        }
                        if let Some(p) = params.first() {
                            self.unify_at(&first_ty, &p.clone(), span, "the first argument");
                        }
                        if args.len() != params.len() {
                            self.error(
                                "arity",
                                span,
                                format!(
                                    "`{name}` takes {} argument{}, found {}",
                                    params.len(),
                                    if params.len() == 1 { "" } else { "s" },
                                    args.len()
                                ),
                            );
                        }
                        let mut sources = vec![ArgSource::Given(0)];
                        for (i, (arg, param)) in args.iter().zip(&params).enumerate().skip(1) {
                            if arg.label.is_some() {
                                self.error(
                                    "unknown-label",
                                    self.ast.expr(arg.value).span,
                                    "built-in functions take positional arguments",
                                );
                            }
                            self.infer_arg(arg.value, Some(param), false);
                            sources.push(ArgSource::Given(i as u32));
                        }
                        for arg in args.iter().skip(params.len().max(1)) {
                            self.infer_arg(arg.value, None, false);
                        }
                        self.check_exclusivity(args, None, span);
                        self.insert_call_res(
                            expr,
                            CallRes {
                                target: CallTarget::Builtin(id),
                                args: sources,
                            },
                        );
                        sig.ret.instantiate(&generic_args)
                    }
                }
            }
            _ => {
                self.error(
                    if unresolved_first {
                        "cannot-infer"
                    } else {
                        "ambiguous-call"
                    },
                    span,
                    if unresolved_first {
                        format!(
                            "the type here isn't known yet, so `{name}` can't be resolved — annotate it"
                        )
                    } else {
                        format!("`{name}` is ambiguous here — qualify or annotate the argument")
                    },
                );
                Ty::Error
            }
        };
        if let Some(before) = before {
            self.commit(before);
        }
        result
    }

    fn infer_method_call(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &ast::Name,
        args: &[ast::Arg],
        syntax: MethodSyntax,
        span: Span,
    ) -> Ty {
        let MethodSyntax {
            optional,
            access_span,
            open_paren_span,
        } = syntax;
        // `module.f(...)`, `module.Type(...)`, and `Enum.Variant(...)` first.
        if let ExprKind::Name(base_name) = self.ast.expr(base).kind.clone()
            && !optional
        {
            match self.resolve_field_base_name(&base_name, &name.text) {
                Resolved::Module(module) | Resolved::MarkedImport(Some(module)) => {
                    let module_name = self.world.module(module).name.clone();
                    match self.world.declared_type(module, &name.text) {
                        Some(TypeDef::Struct(id)) => {
                            self.check_type_visibility(TypeDef::Struct(id), &module_name, span);
                            return self.check_struct_call(expr, id, args, span);
                        }
                        Some(TypeDef::Enum(_)) => {
                            self.error(
                                "type-as-value",
                                span,
                                format!(
                                    "`{module_name}.{0}` is an enum — construct it with \
                                         `{module_name}.{0}.Variant(...)`",
                                    name.text
                                ),
                            );
                            return Ty::Error;
                        }
                        None => {}
                    }
                    if self.const_mode {
                        return self.const_call_error(span);
                    }
                    match self.world.module(module).values.get(&name.text).cloned() {
                        Some(ValueDef::Fns(set)) if set.len() == 1 => {
                            return self.check_fn_call(
                                expr,
                                CallTarget::Fn(set[0]),
                                args,
                                None,
                                span,
                            );
                        }
                        Some(ValueDef::Fns(set)) => {
                            return self.check_named_overload(expr, &name.text, &set, args, span);
                        }
                        Some(ValueDef::Builtins(set)) if set.len() == 1 => {
                            return self.check_fn_call(
                                expr,
                                CallTarget::Builtin(set[0]),
                                args,
                                None,
                                span,
                            );
                        }
                        Some(_) => {
                            self.error(
                                "not-callable",
                                span,
                                format!("`{module_name}.{}` is not a function", name.text),
                            );
                            return Ty::Error;
                        }
                        None => {
                            self.error(
                                "unknown-name",
                                span,
                                format!("module `{module_name}` has no `{}`", name.text),
                            );
                            return Ty::Error;
                        }
                    }
                }
                Resolved::EnumType(id) => {
                    let info = self.world.enum_info(id);
                    match info.variant(&name.text) {
                        Some(idx) => return self.check_variant_call(expr, id, idx, args, span),
                        None => {
                            let enum_name = info.name.clone();
                            self.error(
                                "unknown-variant",
                                name.span,
                                format!("`{enum_name}` has no variant `{}`", name.text),
                            );
                            return Ty::Error;
                        }
                    }
                }
                _ => {}
            }
        }
        // `module.Enum.Variant(...)`.
        if let Some((enm, _)) = self.module_enum_base(base) {
            let info = self.world.enum_info(enm);
            match info.variant(&name.text) {
                Some(idx) => return self.check_variant_call(expr, enm, idx, args, span),
                None => {
                    let enum_name = info.name.clone();
                    self.error(
                        "unknown-variant",
                        name.span,
                        format!("`{enum_name}` has no variant `{}`", name.text),
                    );
                    return Ty::Error;
                }
            }
        }
        if self.const_mode {
            return self.const_call_error(span);
        }

        // UFCS: candidates are in-scope functions whose first parameter fits.
        let map_place = (!optional)
            .then(|| self.map_place_receiver_type(base))
            .flatten();
        let place_only = map_place
            .as_ref()
            .is_some_and(|(_, direct_entry)| !direct_entry);
        let contextual_receiver =
            self.candidate_probe.is_none() && !optional && map_place.is_none();
        let base_diagnostics = self.tables.diagnostics.len();
        let mut base_checkpoint = contextual_receiver.then(|| self.checkpoint());
        let base_ty = if place_only {
            map_place
                .as_ref()
                .map(|(ty, _)| ty.clone())
                .unwrap_or(Ty::Error)
        } else {
            self.infer_expr(base, None)
        };
        if matches!(self.u.shallow(&base_ty), Ty::Error) {
            if let Some(checkpoint) = base_checkpoint {
                self.restore(checkpoint);
                if let Some(result) =
                    self.try_contextual_method_call(expr, base, &name.text, args, span)
                {
                    return result;
                }
                self.infer_expr(base, None);
            }
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let recv_ty = if optional {
            let elem = self.u.fresh();
            let opt = self.world.option_of(elem.clone());
            let base_span = self.ast.expr(base).span;
            self.unify_at(&base_ty, &opt, base_span, "`?.` needs an Option, and this");
            elem
        } else {
            base_ty
        };

        if matches!(self.u.shallow(&recv_ty), Ty::Error) {
            if let Some(checkpoint) = base_checkpoint.take() {
                self.commit(checkpoint);
            }
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let mut recv_ty = recv_ty;
        let mut field_allowed = true;
        let mut candidates = if let Some((place_ty, direct_entry)) = map_place.clone() {
            if direct_entry {
                let read = self.dot_candidates_for_use(&name.text, &recv_ty, ReceiverUse::Read);
                let place = self.dot_candidates_for_use(&name.text, &place_ty, ReceiverUse::Inout);
                if !read.is_empty() && !place.is_empty() {
                    if let Some(probe) = &mut self.candidate_probe {
                        probe.potential = true;
                        probe.potential_events += 1;
                        return Ty::Error;
                    }
                    if self.recover_call_inputs(expr, args) {
                        return Ty::Error;
                    }
                    let read_probes = self.probe_method_candidates(
                        expr,
                        args,
                        &MethodReceiver {
                            expr: base,
                            ty: recv_ty.clone(),
                            optional,
                        },
                        span,
                        &read,
                    );
                    let place_probes = self.probe_method_candidates(
                        expr,
                        args,
                        &MethodReceiver {
                            expr: base,
                            ty: place_ty.clone(),
                            optional,
                        },
                        span,
                        &place,
                    );
                    if read_probes.iter().any(|(_, probe)| probe.missing)
                        || place_probes.iter().any(|(_, probe)| probe.missing)
                    {
                        let mut used = read_probes
                            .iter()
                            .chain(&place_probes)
                            .flat_map(|(_, probe)| probe.used.iter().copied())
                            .collect::<Vec<_>>();
                        used.sort_unstable();
                        used.dedup();
                        self.apply_used(&used);
                        return Ty::Error;
                    }
                    if read_probes.iter().any(|(_, probe)| probe.is_possible()) {
                        read
                    } else if place_probes.iter().any(|(_, probe)| probe.is_possible()) {
                        recv_ty = place_ty;
                        field_allowed = false;
                        place
                    } else {
                        read
                    }
                } else if !read.is_empty() {
                    read
                } else if !place.is_empty() {
                    recv_ty = place_ty;
                    field_allowed = false;
                    place
                } else {
                    Vec::new()
                }
            } else {
                recv_ty = place_ty;
                field_allowed = false;
                self.dot_candidates_for_use(&name.text, &recv_ty, ReceiverUse::Inout)
            }
        } else {
            self.dot_candidates(&name.text, &recv_ty)
        };

        let receiver_needs_context =
            !self.u.is_resolved(&recv_ty) || self.tables.diagnostics.len() > base_diagnostics;
        if candidates.len() == 1
            && receiver_needs_context
            && !self.method_receiver_is_inout(candidates[0])
            && let Some(checkpoint) = base_checkpoint.take()
        {
            let target = candidates[0];
            self.restore(checkpoint);
            // No first parameter means no receiver context to infer against.
            recv_ty = match self.contextual_receiver_expected(target) {
                Some((expected, _, true)) => {
                    let receiver = self.check_place(base, true);
                    self.unify_at(
                        &receiver,
                        &expected,
                        self.ast.expr(base).span,
                        "the receiver",
                    );
                    receiver
                }
                Some((expected, nonescaping, false)) => {
                    self.infer_arg(base, Some(&expected), nonescaping)
                }
                None => self.infer_expr(base, None),
            };
            candidates = self.dot_candidates(&name.text, &recv_ty);
        }
        if let Some(checkpoint) = base_checkpoint.take() {
            self.commit(checkpoint);
        }

        if candidates.len() > 1 && !self.u.is_resolved(&recv_ty) {
            self.error(
                "cannot-infer",
                span,
                format!(
                    "the receiver's type isn't known yet, so `{}` can't be resolved — annotate it",
                    name.text
                ),
            );
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }

        let field = field_allowed
            .then(|| self.fn_field(&recv_ty, &name.text))
            .flatten();
        if field.is_some()
            && !candidates.is_empty()
            && let Some(probe) = &mut self.candidate_probe
        {
            probe.potential = true;
            probe.potential_events += 1;
            return Ty::Error;
        }

        if field.is_some()
            && !candidates.is_empty()
            && self.candidate_probe.is_none()
            && self.recover_call_inputs(expr, args)
        {
            return Ty::Error;
        }

        let field_probe = if candidates.is_empty() {
            None
        } else {
            field.as_ref().map(|(index, field_ty)| {
                let field_ty = field_ty.clone();
                self.probe_call(|checker| {
                    checker.check_method_field_call(expr, *index, field_ty, args, span);
                })
            })
        };
        let field_viable = field_probe.as_ref().is_some_and(ProbeOutcome::is_possible);
        let candidate_probes: Vec<(CallTarget, ProbeOutcome)> = if field.is_some() {
            self.probe_method_candidates(
                expr,
                args,
                &MethodReceiver {
                    expr: base,
                    ty: recv_ty.clone(),
                    optional,
                },
                span,
                &candidates,
            )
        } else {
            Vec::new()
        };
        let viable_candidates: Vec<CallTarget> = candidate_probes
            .iter()
            .filter(|(_, probe)| probe.is_possible())
            .map(|(target, _)| *target)
            .collect();
        if field_probe.as_ref().is_some_and(|probe| probe.missing)
            || candidate_probes.iter().any(|(_, probe)| probe.missing)
        {
            let mut used = field_probe
                .iter()
                .flat_map(|probe| probe.used.iter().copied())
                .collect::<Vec<_>>();
            used.extend(
                candidate_probes
                    .iter()
                    .flat_map(|(_, probe)| probe.used.iter().copied()),
            );
            used.sort_unstable();
            used.dedup();
            self.apply_used(&used);
            return Ty::Error;
        }
        if let Some((_, field_ty)) = &field
            && field_viable
            && !viable_candidates.is_empty()
        {
            let mut used = field_probe
                .iter()
                .flat_map(|probe| probe.used.iter().copied())
                .collect::<Vec<_>>();
            used.extend(
                candidate_probes
                    .iter()
                    .filter(|(_, probe)| probe.is_possible())
                    .flat_map(|(_, probe)| probe.used.iter().copied()),
            );
            used.sort_unstable();
            used.dedup();
            self.apply_used(&used);
            let shown = self.show(&recv_ty);
            let shown_field = self.show(field_ty);
            let base_span = self.ast.expr(base).span;
            let mut diagnostic = Diagnostic::error(
                "ambiguous-call",
                name.span,
                format!(
                    "`{}` is both a field of {shown} holding `{shown_field}` and an in-scope \
                     function taking {shown} first",
                    name.text
                ),
            );
            if optional {
                diagnostic
                    .message
                    .push_str(" — choose one inside a `match` so `None` still short-circuits");
            } else {
                diagnostic = diagnostic.with_fixit(
                    "call the field",
                    vec![
                        TextEdit {
                            span: Span::new(base_span.start, base_span.start),
                            replacement: "(".into(),
                        },
                        TextEdit {
                            span: Span::new(name.span.end, name.span.end),
                            replacement: ")".into(),
                        },
                    ],
                    Applicability::MaybeIncorrect,
                );
                if let [target] = viable_candidates.as_slice()
                    && let (Some(access_span), Some(open_paren_span)) =
                        (access_span, open_paren_span)
                    && base_span.end <= access_span.start
                    && access_span.end <= name.span.start
                    && name.span.end <= open_paren_span.start
                {
                    let separator = match args.first() {
                        None => "",
                        Some(arg) if open_paren_span.end == self.ast.expr(arg.value).span.start => {
                            ", "
                        }
                        Some(_) => ",",
                    };
                    diagnostic = diagnostic.with_fixit(
                        "call the function",
                        vec![
                            TextEdit {
                                span: Span::new(base_span.start, base_span.start),
                                replacement: format!(
                                    "{}({}",
                                    name.text,
                                    if self.method_receiver_is_inout(*target) {
                                        "&"
                                    } else {
                                        ""
                                    }
                                ),
                            },
                            TextEdit {
                                span: access_span,
                                replacement: separator.into(),
                            },
                            TextEdit {
                                span: name.span,
                                replacement: String::new(),
                            },
                            TextEdit {
                                span: open_paren_span,
                                replacement: String::new(),
                            },
                        ],
                        Applicability::MaybeIncorrect,
                    );
                }
            }
            self.tables.diagnostics.push(diagnostic);
            self.record_ambiguous_holes(args);
            return Ty::Error;
        }

        if field.is_some() {
            match (field_viable, viable_candidates.is_empty()) {
                (true, true) => candidates.clear(),
                (false, false) => candidates = viable_candidates,
                _ => {}
            }
        }

        let shadowed = self.shadowed_fallback(
            expr,
            base,
            name,
            &recv_ty,
            optional,
            args,
            span,
            &candidates,
        );
        if let Some(target) = shadowed {
            candidates = vec![target];
        }

        let result_ty = match candidates.as_slice() {
            [] => {
                if let Some((index, field_ty)) = field {
                    self.check_method_field_call(expr, index, field_ty, args, span)
                } else {
                    let shown = self.show(&recv_ty);
                    let mut message =
                        format!("no in-scope function `{}` takes {shown} first", name.text);
                    // Naming only the failed identity leaves the reader looking at
                    // a signature that matches.
                    match &map_place {
                        Some((place_ty, true)) => {
                            let place = self.show(place_ty);
                            message.push_str(&format!(
                                " — a map entry reads as {shown}, and only an `inout` first parameter takes its {place}"
                            ));
                        }
                        Some((_, false)) => message.push_str(
                            " — a nested map entry is a place, so it needs an `inout` first parameter",
                        ),
                        None => {
                            if let Some(suggestion) = self.suggest_for(&name.text, &recv_ty) {
                                message.push_str(&format!(" — did you mean `{suggestion}`?"));
                            }
                        }
                    }
                    self.error("unknown-method", name.span, message);
                    for arg in args {
                        self.infer_arg(arg.value, None, false);
                    }
                    return Ty::Error;
                }
            }
            [target] => self.check_method_ufcs_call(
                expr,
                *target,
                args,
                MethodReceiver {
                    expr: base,
                    ty: recv_ty,
                    optional,
                },
                span,
            ),
            _ => {
                self.error(
                    "ambiguous-call",
                    name.span,
                    format!(
                        "`{}` matches more than one in-scope function — qualify the call",
                        name.text
                    ),
                );
                return Ty::Error;
            }
        };

        self.finish_method_result(expr, optional, result_ty)
    }

    fn finish_method_result(&mut self, expr: ExprId, optional: bool, result: Ty) -> Ty {
        if optional {
            self.wrap_optional(expr, result)
        } else {
            result
        }
    }

    fn method_receiver_is_inout(&self, target: CallTarget) -> bool {
        match target {
            CallTarget::Fn(id) => self
                .world
                .fn_info(id)
                .params
                .first()
                .is_some_and(|param| param.inout),
            CallTarget::Builtin(id) => self.world.builtin(id).first_inout,
            _ => false,
        }
    }

    fn check_method_field_call(
        &mut self,
        expr: ExprId,
        field: u32,
        field_ty: Ty,
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        self.insert_field_res(expr, field);
        self.check_value_call(expr, field_ty, args, span)
    }

    fn check_method_ufcs_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: &[ast::Arg],
        receiver: MethodReceiver,
        span: Span,
    ) -> Ty {
        let MethodReceiver {
            expr: base,
            ty: recv_ty,
            optional,
        } = receiver;
        if self.method_receiver_is_inout(target) {
            if optional {
                self.error(
                    "inout-through-optional",
                    span,
                    "`?.` cannot mutate through an Option — match on it first",
                );
            } else {
                self.check_place(base, true);
            }
        }
        self.check_fn_call(
            expr,
            target,
            args,
            Some(CallReceiver::Known(base, recv_ty)),
            span,
        )
    }

    /// Infers an argument, given whether a closure written here dies with the
    /// call.
    ///
    /// A non-escaping closure captures enclosing `var`s as cells it can still
    /// reach, which is sound exactly when it cannot outlive them
    /// ([spec/05](../../../../docs/spec/05-functions.md)). Whether it can is
    /// the callee's property, computed by [escape](super::escape) — so it is
    /// passed in rather than assumed. Every position that does not know the
    /// callee says `false`: a struct field and an enum payload are stores, a
    /// call through a function value has no body to inspect, and a surplus
    /// argument has no parameter at all.
    fn infer_arg(&mut self, expr: ExprId, expected: Option<&Ty>, nonescaping: bool) -> Ty {
        if matches!(self.ast.expr(expr).kind, ExprKind::Closure { .. }) {
            let potential_events = self
                .candidate_probe
                .as_ref()
                .map_or(0, |probe| probe.potential_events);
            let ty = self.infer_closure(expr, expected, !nonescaping);
            if let Some(exp) = expected {
                self.unify_at(&ty, exp, self.ast.expr(expr).span, "this closure");
            }
            let audit = self.audit.len();
            self.audit.push((self.ast.expr(expr).span, ty.clone()));
            let expr_ty = self.expr_tys.len();
            self.expr_tys.push((expr, ty.clone()));
            if let Some(probe) = &mut self.candidate_probe
                && probe.potential_events > potential_events
            {
                probe.tainted_audit.push(audit);
                probe.tainted_expr_tys.push(expr_ty);
            }
            return ty;
        }
        let saved = std::mem::replace(&mut self.allow_fn_param, true);
        let ty = self.infer_expr(expr, expected);
        self.allow_fn_param = saved;
        ty
    }

    fn infer_closure(&mut self, expr: ExprId, expected: Option<&Ty>, escaping: bool) -> Ty {
        let ExprKind::Closure { params, ret, body } = self.ast.expr(expr).kind.clone() else {
            return Ty::Error;
        };
        let span = self.ast.expr(expr).span;

        let expected_sig = expected.map(|e| self.u.shallow(e));
        let (expected_params, expected_ret) = match &expected_sig {
            Some(Ty::Fn(ps, r)) => (Some(ps.clone()), Some((**r).clone())),
            _ => (None, None),
        };
        if let Some(ps) = &expected_params
            && ps.len() != params.len()
        {
            self.error(
                "arity",
                span,
                format!(
                    "this closure takes {} parameter{}, but {} expected here",
                    params.len(),
                    if params.len() == 1 { "" } else { "s" },
                    ps.len()
                ),
            );
        }

        let param_tys: Vec<Ty> = params
            .iter()
            .enumerate()
            .map(|(i, p)| match p.ty {
                Some(t) => self.lower_type(t),
                None => match expected_params.as_ref().and_then(|ps| ps.get(i)) {
                    Some(t) => t.clone(),
                    None => self.u.fresh(),
                },
            })
            .collect();
        let ret_ty = match ret {
            Some(t) => self.lower_type(t),
            None => expected_ret.unwrap_or_else(|| self.u.fresh()),
        };

        self.push_body(expr, ret_ty.clone(), escaping);
        let roots: Vec<u32> = param_tys
            .iter()
            .map(|ty| self.reserve_param(false, ty.clone()))
            .collect();
        for ((p, ty), root) in params.iter().zip(&param_tys).zip(roots) {
            self.bind_binder_pattern(p.pattern, ty, false, true, Some(root));
        }
        // A closure body is its own place to run: the scopes around where it
        // was written say nothing about where it is called.
        let outer_scopes = std::mem::take(&mut self.scope_depth);
        let body_ty = self.infer_expr(body, None);
        self.scope_depth = outer_scopes;
        let body_span = self.ast.expr(body).span;
        self.unify_at(&body_ty, &ret_ty.clone(), body_span, "this closure's body");
        self.pop_body();

        Ty::Fn(param_tys, Box::new(ret_ty))
    }

    // ---- operators, indexing ----

    fn infer_binary(&mut self, op: BinOp, lhs: ExprId, rhs: ExprId, span: Span) -> Ty {
        use BinOp::*;
        match op {
            Add | Sub | Mul | Div | Rem => {
                let lhs_ty = self.infer_expr(lhs, None);
                self.infer_expr(rhs, Some(&lhs_ty));
                match self.u.shallow(&lhs_ty) {
                    Ty::Int => Ty::Int,
                    Ty::Float => Ty::Float,
                    Ty::Str if op == Add => {
                        self.error(
                            "no-string-plus",
                            span,
                            "`+` is numeric — combine strings with interpolation: \"{a}{b}\"",
                        );
                        Ty::Error
                    }
                    Ty::Error | Ty::Never => Ty::Error,
                    Ty::Var(_) => {
                        self.error(
                            "cannot-infer",
                            span,
                            "the operand types aren't known yet — add an annotation",
                        );
                        Ty::Error
                    }
                    other => {
                        let shown = display(&self.u.resolve(&other), self.world);
                        // The mixing clause is only about mixing. On a `Result`
                        // it sent a reader looking for a numeric conversion,
                        // which is not the problem they have.
                        let aside = if matches!(other, Ty::Int | Ty::Float) {
                            " — Int and Float never mix implicitly"
                        } else {
                            ""
                        };
                        self.error(
                            "numeric-op",
                            span,
                            format!("arithmetic works on Int or Float, not {shown}{aside}"),
                        );
                        Ty::Error
                    }
                }
            }
            Eq | Ne => {
                let lhs_ty = self.infer_expr(lhs, None);
                self.infer_expr(rhs, Some(&lhs_ty));
                self.require(&lhs_ty, Trait::Eq, span, "`==` is structural equality");
                Ty::Bool
            }
            Lt | Le | Gt | Ge => {
                let lhs_ty = self.infer_expr(lhs, None);
                self.infer_expr(rhs, Some(&lhs_ty));
                let written = match op {
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    _ => ">=",
                };
                self.require(
                    &lhs_ty,
                    Trait::Ord,
                    span,
                    format!("`{written}` needs a total order"),
                );
                Ty::Bool
            }
            And | Or => {
                let lhs_span = self.ast.expr(lhs).span;
                let rhs_span = self.ast.expr(rhs).span;
                let l = self.infer_expr(lhs, None);
                self.unify_at(&l, &Ty::Bool, lhs_span, "the left side");
                let r = self.infer_expr(rhs, None);
                self.unify_at(&r, &Ty::Bool, rhs_span, "the right side");
                Ty::Bool
            }
            OrElse => {
                let inner = self.u.fresh();
                let opt = self.world.option_of(inner.clone());
                let lhs_span = self.ast.expr(lhs).span;
                let lhs_ty = self.infer_expr(lhs, None);
                self.unify_at(&lhs_ty, &opt, lhs_span, "`??` unwraps an Option, and this");
                self.infer_expr(rhs, Some(&inner));
                inner
            }
        }
    }

    fn infer_index(
        &mut self,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        write: bool,
        span: Span,
    ) -> (Ty, bool) {
        let base_ty = self.infer_expr(base, None);
        self.infer_index_with_base(expr, base_ty, index, write, span)
    }

    fn infer_index_with_base(
        &mut self,
        expr: ExprId,
        base_ty: Ty,
        index: ExprId,
        write: bool,
        span: Span,
    ) -> (Ty, bool) {
        match self.u.shallow(&base_ty) {
            Ty::List(elem) => {
                let idx_span = self.ast.expr(index).span;
                let idx_ty = self.infer_expr(index, None);
                if matches!(
                    self.u.shallow(&idx_ty),
                    Ty::Struct(id, _) if id == self.world.range
                ) {
                    self.insert_index_kind(expr, IndexKind::ListSlice);
                    (Ty::List(elem), true)
                } else {
                    self.unify_at(&idx_ty, &Ty::Int, idx_span, "a list index");
                    self.insert_index_kind(expr, IndexKind::ListIndex);
                    ((*elem).clone(), true)
                }
            }
            Ty::Map(key, value) => {
                self.infer_expr(index, Some(&key));
                self.insert_index_kind(expr, IndexKind::MapKey);
                if write {
                    ((*value).clone(), true)
                } else {
                    (self.world.option_of((*value).clone()), true)
                }
            }
            Ty::Str => {
                let idx_ty = self.infer_expr(index, None);
                let is_range = matches!(
                    self.u.shallow(&idx_ty),
                    Ty::Struct(id, _) if id == self.world.range
                );
                if write {
                    self.error(
                        "no-string-position-write",
                        span,
                        "String positions are not assignable — named slices return values; build a replacement String and assign the whole variable",
                    );
                } else if is_range {
                    self.error(
                        "no-string-slice",
                        span,
                        "a bracket does not say whether its unit is code points or bytes — use `text.slice(range)` or `text.byte_slice(range)`",
                    );
                } else {
                    self.error(
                        "no-string-index",
                        span,
                        "strings aren't bracket-indexable — iterate `chars()` or use `s.slice(range)` / `s.byte_slice(range)`",
                    );
                }
                (Ty::Error, false)
            }
            Ty::Error | Ty::Never => (Ty::Error, false),
            Ty::Var(_) => {
                self.error(
                    "cannot-infer",
                    span,
                    "the type here isn't known yet — add an annotation",
                );
                (Ty::Error, false)
            }
            other => {
                let shown = display(&self.u.resolve(&other), self.world);
                self.error("bad-index", span, format!("{shown} is not indexable"));
                (Ty::Error, false)
            }
        }
    }

    fn check_range_bounds(&mut self, range: ExprId) {
        if let ExprKind::Range { start, end, .. } = self.ast.expr(range).kind.clone() {
            let start_span = self.ast.expr(start).span;
            let end_span = self.ast.expr(end).span;
            let s = self.infer_expr(start, None);
            self.unify_at(&s, &Ty::Int, start_span, "a range bound");
            let e = self.infer_expr(end, None);
            self.unify_at(&e, &Ty::Int, end_span, "a range bound");
        }
    }

    // ---- match ----

    fn infer_match(
        &mut self,
        scrutinee: ExprId,
        arms: &[ast::MatchArm],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let scrut_ty = self.infer_expr(scrutinee, None);
        let scrut_resolved = self.u.resolve(&scrut_ty);

        let mut result = Ty::Never;
        let mut first = true;
        for arm in arms {
            self.push_scope(self.ast.expr(arm.body).span);
            self.bind_pattern(arm.pat, &scrut_ty, None);
            if let Some(guard) = arm.guard {
                let guard_span = self.ast.expr(guard).span;
                let g = self.infer_expr(guard, None);
                self.unify_at(&g, &Ty::Bool, guard_span, "a match guard");
            }
            let body_ty = self.infer_expr(arm.body, expected);
            if first {
                result = body_ty;
                first = false;
            } else {
                let body_span = self.ast.expr(arm.body).span;
                self.unify_at(&body_ty, &result, body_span, "this arm");
                result = self.u.join(&result, &body_ty);
            }
            self.pop_scope();
        }

        if arms.is_empty() {
            self.error("empty-match", span, "match needs at least one arm");
            return Ty::Error;
        }

        if !matches!(scrut_resolved, Ty::Error) {
            exhaust::check_match(
                self.world,
                self.module_id,
                self.ast,
                &self.tables.pat_res,
                exhaust::MatchInput {
                    scrutinee: &scrut_resolved,
                    arms,
                    span,
                },
                &mut self.tables.diagnostics,
            );
        }
        result
    }

    fn bind_pattern(&mut self, pat: PatId, expected: &Ty, shared: Option<&[(String, u32)]>) {
        // Every pattern's type is recorded, not only the ones that bind: a `_`
        // over a resource is a value nobody will ever consume.
        self.pat_tys.push((pat, expected.clone()));
        let span = self.ast.pat(pat).span;
        let kind = self.ast.pat(pat).kind.clone();
        match kind {
            ast::PatKind::Missing => {}
            // The arguments `_` does not take, which lowering has already
            // refused. Their names are still in scope as far as the author is
            // concerned, and nothing is known about them.
            ast::PatKind::Wildcard(refused) => {
                let slot = self.reserve_hidden(expected.clone());
                self.insert_pat_res(pat, PatRes::Binding(slot));
                for arg in refused {
                    self.mark_pattern(arg, shared);
                }
            }
            ast::PatKind::LitInt(_) => {
                self.refutable_binder(span);
                self.unify_at(&Ty::Int, expected, span, "this pattern");
            }
            ast::PatKind::LitBool(_) => {
                self.refutable_binder(span);
                self.unify_at(&Ty::Bool, expected, span, "this pattern");
            }
            ast::PatKind::LitStr(_) => {
                self.refutable_binder(span);
                self.unify_at(&Ty::Str, expected, span, "this pattern");
            }
            ast::PatKind::Range { .. } => {
                self.refutable_binder(span);
                self.unify_at(&Ty::Int, expected, span, "a range pattern");
            }
            ast::PatKind::Tuple(elems) => {
                // Say what is wrong with the *shape* before unification says it
                // with fresh variables, which renders as `({error}, {error})`
                // and tells nobody anything.
                let shown = display(&self.u.resolve(expected), self.world);
                match self.u.shallow(expected) {
                    Ty::Tuple(parts) if parts.len() != elems.len() => {
                        self.error(
                            "pattern-arity",
                            span,
                            format!(
                                "this pattern takes {} apart, but `{shown}` has {}",
                                plural(elems.len(), "piece"),
                                parts.len()
                            ),
                        );
                        for (p, ty) in elems.iter().zip(&parts) {
                            self.bind_pattern(*p, ty, shared);
                        }
                        return;
                    }
                    Ty::Var(_) | Ty::Error | Ty::Tuple(_) | Ty::Never => {}
                    _ => {
                        self.error(
                            "pattern-type",
                            span,
                            format!("`{shown}` is not a tuple, so it cannot be taken apart here"),
                        );
                        for p in elems.iter() {
                            self.bind_pattern(*p, &Ty::Error, shared);
                        }
                        return;
                    }
                }
                let elem_tys = self.u.fresh_many(elems.len());
                let tuple = Ty::Tuple(elem_tys.clone());
                self.unify_at(&tuple, expected, span, "this tuple pattern");
                for (p, t) in elems.iter().zip(&elem_tys) {
                    self.bind_pattern(*p, t, shared);
                }
            }
            ast::PatKind::Or(alts) => {
                self.refutable_binder(span);
                let mut first_bindings: Vec<(String, u32)> = Vec::new();
                for (i, alt) in alts.iter().enumerate() {
                    if i == 0 {
                        let before: Vec<(String, u32)> = self.current_scope_bindings();
                        self.bind_pattern(*alt, expected, shared);
                        let after = self.current_scope_bindings();
                        first_bindings =
                            after.into_iter().filter(|b| !before.contains(b)).collect();
                    } else {
                        self.bind_pattern(*alt, expected, Some(&first_bindings));
                    }
                }
            }
            ast::PatKind::Path { segments, args } => {
                self.bind_path_pattern(pat, &segments, args.as_ref(), expected, shared, span);
            }
        }
    }

    fn refutable_binder(&mut self, span: Span) {
        if self.binder.is_some() {
            self.error(
                "refutable-binder",
                span,
                "this pattern can fail to match — binders accept only names, `_`, tuples, and structs",
            );
        }
    }

    fn bind_binder_pattern(
        &mut self,
        pat: PatId,
        ty: &Ty,
        mutable: bool,
        is_param: bool,
        root: Option<u32>,
    ) {
        let direct_name = match &self.ast.pat(pat).kind {
            ast::PatKind::Path {
                segments,
                args: None,
            } if segments.len() == 1
                && !segments[0]
                    .text
                    .chars()
                    .next()
                    .is_some_and(char::is_uppercase) =>
            {
                Some((segments[0].text.clone(), segments[0].span))
            }
            _ => None,
        };
        if let (Some(root), Some((name, span))) = (root, direct_name) {
            self.pat_tys.push((pat, ty.clone()));
            self.attach_param_name(root, &name, span);
            self.insert_pat_res(pat, PatRes::Binding(root));
            return;
        }
        let previous = self.binder.replace((mutable, is_param));
        self.bind_pattern(pat, ty, None);
        self.binder = previous;
    }

    /// Binds every name a pattern introduces, with nothing known about it.
    ///
    /// Used where the value's type is already marked: the pattern cannot be
    /// checked, but the names it writes are still in scope for the body, and
    /// a body full of `cannot find x` is a cascade rather than a diagnosis.
    fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) {
        let span = self.ast.pat(pat).span;
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Tuple(elems) => {
                for elem in elems {
                    self.mark_pattern(elem, shared);
                }
            }
            ast::PatKind::Path { segments, args } => {
                match args {
                    Some(args) => {
                        for arg in &args.args {
                            self.mark_pattern(arg.pat, shared);
                        }
                    }
                    // A bare lowercase path is a binding; a qualified one names
                    // a variant, and binds nothing.
                    None if segments.len() == 1
                        && !segments[0]
                            .text
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_uppercase()) =>
                    {
                        let name = segments[0].text.clone();
                        self.bind_name(pat, &name, &Ty::Error, shared, span);
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn current_scope_bindings(&mut self) -> Vec<(String, u32)> {
        self.body().scopes.last().cloned().unwrap_or_default()
    }

    fn bind_name(
        &mut self,
        pat: PatId,
        name: &str,
        ty: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
        match shared {
            Some(bindings) => match bindings.iter().find(|(n, _)| n == name) {
                Some((_, slot)) => {
                    let slot_ty = self.body().locals[*slot as usize].ty.clone();
                    self.unify_at(ty, &slot_ty, span, "this or-pattern binding");
                    self.insert_pat_res(pat, PatRes::Binding(*slot));
                }
                None => {
                    self.error(
                        "or-pattern-bindings",
                        span,
                        format!("`{name}` is not bound by every alternative of this or-pattern"),
                    );
                }
            },
            None => {
                let (mutable, is_param) = self.binder.unwrap_or((false, false));
                let slot = self.declare(name, mutable, is_param, ty.clone(), span);
                self.insert_pat_res(pat, PatRes::Binding(slot));
            }
        }
    }

    fn bind_path_pattern(
        &mut self,
        pat: PatId,
        segments: &[ast::Name],
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
        if self.binder.is_some()
            && segments.len() == 1
            && args.is_none()
            && segments[0]
                .text
                .chars()
                .next()
                .is_some_and(char::is_uppercase)
        {
            self.refutable_binder(span);
            return;
        }
        if self.binder.is_some()
            && (segments.len() != 1
                || (args.is_some() && matches!(self.u.shallow(expected), Ty::Enum(..))))
        {
            self.refutable_binder(span);
        }
        let scrut = self.u.shallow(expected);

        // Qualified local variant: `Shape.Circle(...)`.
        if segments.len() == 2 {
            let candidate = self
                .world
                .field_type_qualifier(self.module_id, &segments[0].text);
            if let Some(TypeDef::Enum(enm)) = candidate {
                self.bind_selected_variant_pattern(pat, enm, &segments[1], args, expected, shared);
                return;
            }
            let imported = self
                .world
                .module(self.module_id)
                .imports
                .get(&segments[0].text)
                .and_then(|module| self.world.declared_type(*module, &segments[1].text));
            if let Some(TypeDef::Struct(structure)) = imported {
                self.check_type_visibility(
                    TypeDef::Struct(structure),
                    &segments[0].text,
                    segments[1].span,
                );
                if self.sealed_struct(structure, span) {
                    self.mark_pattern(pat, shared);
                } else if let Some(args) = args {
                    self.bind_selected_struct_pattern(pat, structure, args, expected, shared, span);
                } else {
                    self.error(
                        "pattern-type",
                        span,
                        format!(
                            "`{}.{}` is a struct pattern and needs `(...)`",
                            segments[0].text, segments[1].text
                        ),
                    );
                }
                return;
            }
            self.error(
                "pattern-type",
                segments[0].span,
                format!(
                    "`{}` is neither a local enum nor an imported module with struct `{}`",
                    segments[0].text, segments[1].text
                ),
            );
            self.mark_pattern(pat, shared);
            return;
        }

        // Imported variant: `binding.Enum.Variant(...)`.
        if segments.len() == 3 {
            let binding = &segments[0];
            let enum_name = &segments[1];
            let variant = &segments[2];
            let module = self
                .world
                .module(self.module_id)
                .imports
                .get(&binding.text)
                .copied();
            let candidate =
                module.and_then(|module| self.world.declared_type(module, &enum_name.text));
            let Some(TypeDef::Enum(enm)) = candidate else {
                self.error(
                    "pattern-type",
                    enum_name.span,
                    format!(
                        "`{}.{}` is not an imported enum",
                        binding.text, enum_name.text
                    ),
                );
                self.mark_pattern(pat, shared);
                return;
            };
            self.check_type_visibility(TypeDef::Enum(enm), &binding.text, enum_name.span);
            self.bind_selected_variant_pattern(pat, enm, variant, args, expected, shared);
            return;
        }
        if segments.len() > 3 {
            self.error(
                "pattern-type",
                span,
                "variant patterns are `Name`, `Enum.Variant`, or `binding.Enum.Variant`",
            );
            self.mark_pattern(pat, shared);
            return;
        }

        let name = &segments[0];
        let uppercase = name
            .text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase());
        let variants = if uppercase {
            self.world.bare_variants(self.module_id, &name.text)
        } else {
            Vec::new()
        };
        let structure = self
            .world
            .module(self.module_id)
            .types
            .get(&name.text)
            .and_then(|definition| match definition {
                TypeDef::Struct(id) => Some(*id),
                TypeDef::Enum(_) => None,
            });
        if variants.len() > 1 {
            self.ambiguous_variant(&name.text, &variants, name.span);
            self.mark_pattern(pat, shared);
            return;
        }
        if uppercase {
            if let Some(pat_args) = args
                && let Some(structure) = structure
                && (variants.is_empty() || self.struct_pattern_shape(structure, pat_args))
            {
                self.bind_selected_struct_pattern(pat, structure, pat_args, expected, shared, span);
                return;
            }
            if let [variant] = variants.as_slice() {
                self.bind_selected_variant_pattern(pat, variant.0, name, args, expected, shared);
                return;
            }
        }
        match (&scrut, args, uppercase) {
            // Bare name, no args: a variant of the scrutinee's enum, else a binding.
            (Ty::Enum(id, _), None, false) if self.binder.is_none() => {
                let info = self.world.enum_info(*id);
                if let Some((variant, _)) = info
                    .variants
                    .iter()
                    .find(|(variant, _)| variant.eq_ignore_ascii_case(&name.text))
                {
                    let qualified = self.variant_qualification(*id, variant);
                    self.error(
                        "variant-case",
                        name.span,
                        format!(
                            "`{}` is lowercase, so it binds a new name; match `{qualified}` to name the variant",
                            name.text
                        ),
                    );
                }
                self.bind_name(pat, &name.text, expected, shared, span);
            }
            (Ty::Error | Ty::Never, _, _) | (Ty::Var(_), _, true) => {
                self.mark_pattern(pat, shared);
            }
            (_, None, false) => self.bind_name(pat, &name.text, expected, shared, span),
            (_, None, true) => {
                let shown = self.show(&scrut);
                self.error(
                    "pattern-type",
                    span,
                    format!(
                        "`{}` is a variant pattern, but the value is {shown}",
                        name.text
                    ),
                );
            }
            // With args: the scrutinee struct destructured.
            (Ty::Struct(id, targs), Some(pat_args), _) => {
                let (id, targs) = (*id, targs.clone());
                let info = self.world.struct_info(id);
                if info.name != name.text {
                    self.error(
                        "pattern-type",
                        name.span,
                        format!("the value here is `{}`, not `{}`", info.name, name.text),
                    );
                    return;
                }
                self.bind_struct_pattern(pat, id, &targs, pat_args, shared, span);
            }
            // Nothing is known about the value, and that was already
            // reported where it became unknown. The pattern still binds its
            // names — marked — so the arm's body is checked rather than
            // complaining about names the reader can plainly see
            // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
            (other, Some(_), _) => {
                let shown = self.show(other);
                self.error(
                    "pattern-type",
                    span,
                    format!("this pattern destructures, but the value is {shown}"),
                );
                self.mark_pattern(pat, shared);
            }
        }
    }

    fn variant_qualification(&self, enm: EnumId, variant: &str) -> String {
        let info = self.world.enum_info(enm);
        let mut type_bindings: Vec<&str> = self
            .world
            .module(self.module_id)
            .types
            .iter()
            .filter_map(|(binding, definition)| match definition {
                TypeDef::Enum(id) if *id == enm => Some(binding.as_str()),
                _ => None,
            })
            .collect();
        type_bindings.sort_unstable();
        if let Some(binding) = type_bindings.first() {
            return format!("{binding}.{variant}");
        }
        if info.module == self.module_id || Some(info.module) == self.world.prelude_module {
            return format!("{}.{variant}", info.name);
        }
        let mut bindings: Vec<&str> = self
            .world
            .module(self.module_id)
            .imports
            .iter()
            .filter_map(|(binding, module)| (*module == info.module).then_some(binding.as_str()))
            .collect();
        bindings.sort_unstable();
        match bindings.first() {
            Some(binding) => format!("{binding}.{}.{variant}", info.name),
            None => format!("{}.{variant}", info.name),
        }
    }

    fn bind_variant_pattern(
        &mut self,
        pat: PatId,
        enm: EnumId,
        enum_args: &[Ty],
        variant_name: &ast::Name,
        args: Option<&ast::PatArgs>,
        shared: Option<&[(String, u32)]>,
    ) {
        let span = variant_name.span;
        let info = self.world.enum_info(enm);
        let Some(idx) = info.variant(&variant_name.text) else {
            let enum_name = info.name.clone();
            self.error(
                "unknown-variant",
                variant_name.span,
                format!("`{enum_name}` has no variant `{}`", variant_name.text),
            );
            return;
        };
        let payload: Vec<Ty> = info.variants[idx as usize]
            .1
            .iter()
            .map(|t| t.instantiate(enum_args))
            .collect();
        self.insert_pat_res(pat, PatRes::Variant { enm, variant: idx });

        let Some(pat_args) = args else {
            if !payload.is_empty() {
                self.error(
                    "variant-arity",
                    span,
                    format!("`{}` carries {} value(s)", variant_name.text, payload.len()),
                );
            }
            return;
        };
        if payload.is_empty() {
            self.error(
                "variant-arity",
                span,
                format!(
                    "`{}` carries no values; match it as `{}` without `()`",
                    variant_name.text, variant_name.text
                ),
            );
            for arg in &pat_args.args {
                self.bind_pattern(arg.pat, &Ty::Error, shared);
            }
            return;
        }
        if pat_args.has_rest {
            self.error(
                "rest-in-variant",
                span,
                "`..` is for struct patterns — variant payloads are positional",
            );
        }
        if pat_args.args.iter().any(|a| a.label.is_some()) {
            self.error(
                "label-in-variant",
                span,
                "variant payloads are positional — labels are for struct patterns",
            );
        }
        if pat_args.args.len() != payload.len() {
            self.error(
                "variant-arity",
                span,
                format!(
                    "`{}` carries {} value{}, this pattern has {}",
                    variant_name.text,
                    payload.len(),
                    if payload.len() == 1 { "" } else { "s" },
                    pat_args.args.len()
                ),
            );
        }
        for (arg, ty) in pat_args.args.iter().zip(&payload) {
            self.bind_pattern(arg.pat, ty, shared);
        }
        for arg in pat_args.args.iter().skip(payload.len()) {
            self.bind_pattern(arg.pat, &Ty::Error, shared);
        }
    }

    fn bind_selected_variant_pattern(
        &mut self,
        pat: PatId,
        enm: EnumId,
        variant: &ast::Name,
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
    ) {
        if self.sealed_enum(enm, variant.span) {
            self.mark_pattern(pat, shared);
            return;
        }
        match self.u.shallow(expected) {
            Ty::Enum(found, targs) if found == enm => {
                self.bind_variant_pattern(pat, enm, &targs, variant, args, shared);
            }
            Ty::Error | Ty::Never => self.mark_pattern(pat, shared),
            other => {
                let wanted = self.world.enum_info(enm).name.clone();
                let shown = display(&self.u.resolve(&other), self.world);
                self.error(
                    "pattern-type",
                    variant.span,
                    format!(
                        "`{wanted}.{}` matches `{wanted}`, but the value is {shown}",
                        variant.text
                    ),
                );
                self.mark_pattern(pat, shared);
            }
        }
    }

    fn bind_selected_struct_pattern(
        &mut self,
        pat: PatId,
        structure: StructId,
        args: &ast::PatArgs,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
        if self.sealed_struct(structure, span) {
            self.mark_pattern(pat, shared);
            return;
        }
        match self.u.shallow(expected) {
            Ty::Struct(found, targs) if found == structure => {
                self.bind_struct_pattern(pat, structure, &targs, args, shared, span);
            }
            Ty::Error | Ty::Never => self.mark_pattern(pat, shared),
            other => {
                let wanted = self.world.struct_info(structure).name.clone();
                let shown = display(&self.u.resolve(&other), self.world);
                self.error(
                    "pattern-type",
                    span,
                    format!("`{wanted}(...)` matches `{wanted}`, but the value is {shown}"),
                );
                self.mark_pattern(pat, shared);
            }
        }
    }

    fn struct_pattern_shape(&self, structure: StructId, args: &ast::PatArgs) -> bool {
        let fields: Vec<&str> = self
            .world
            .struct_info(structure)
            .fields
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        args.has_rest
            || args.args.is_empty() && fields.is_empty()
            || args.args.iter().any(|arg| {
                arg.label.is_some()
                    || matches!(
                        &self.ast.pat(arg.pat).kind,
                        ast::PatKind::Path { segments, args: None }
                            if matches!(segments.as_slice(), [name] if fields.contains(&name.text.as_str()))
                    )
            })
    }

    fn bind_struct_pattern(
        &mut self,
        pat: PatId,
        id: StructId,
        targs: &[Ty],
        pat_args: &ast::PatArgs,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
        if self.sealed_struct(id, span) {
            self.mark_pattern(pat, shared);
            return;
        }
        let info = self.world.struct_info(id);
        let struct_name = info.name.clone();
        let fields: Vec<(String, Ty)> = info
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), t.instantiate(targs)))
            .collect();

        let mut mapping: Vec<(u32, PatId)> = Vec::new();
        let mut covered: HashSet<usize> = HashSet::new();
        for arg in &pat_args.args {
            let field_name = match &arg.label {
                Some(label) => label.text.clone(),
                None => match &self.ast.pat(arg.pat).kind {
                    ast::PatKind::Path {
                        segments,
                        args: None,
                    } if segments.len() == 1 => segments[0].text.clone(),
                    _ => {
                        let arg_span = self.ast.pat(arg.pat).span;
                        self.error(
                            "struct-pattern-field",
                            arg_span,
                            "struct patterns take `field` or `field: pattern`",
                        );
                        continue;
                    }
                },
            };
            match fields.iter().position(|(n, _)| n == &field_name) {
                Some(idx) => {
                    if !covered.insert(idx) {
                        self.error(
                            "duplicate-field",
                            self.ast.pat(arg.pat).span,
                            format!("field `{field_name}` matched twice"),
                        );
                        continue;
                    }
                    self.bind_pattern(arg.pat, &fields[idx].1.clone(), shared);
                    mapping.push((idx as u32, arg.pat));
                }
                None => {
                    self.error(
                        "unknown-field",
                        self.ast.pat(arg.pat).span,
                        format!("`{struct_name}` has no field `{field_name}`"),
                    );
                }
            }
        }
        if !pat_args.has_rest {
            let missing: Vec<&str> = fields
                .iter()
                .enumerate()
                .filter(|(i, _)| !covered.contains(i))
                .map(|(_, (n, _))| n.as_str())
                .collect();
            if !missing.is_empty() {
                self.error(
                    "missing-fields",
                    span,
                    format!(
                        "pattern for `{struct_name}` is missing: {} — or add `..`",
                        missing.join(", ")
                    ),
                );
            }
        }
        self.insert_pat_res(
            pat,
            PatRes::Struct {
                id,
                fields: mapping,
            },
        );
    }

    // ---- blocks and statements ----

    fn infer_block(&mut self, block: &ast::Block, expected: Option<&Ty>, over: Span) -> Ty {
        self.push_scope(over);
        let mut diverged = false;
        for stmt in &block.stmts {
            let d = self.check_stmt(stmt);
            diverged = diverged || d;
        }
        let ty = match block.tail {
            Some(tail) => self.infer_expr(tail, expected),
            None if diverged => Ty::Never,
            None => Ty::unit(),
        };
        self.pop_scope();
        ty
    }

    /// Returns whether the statement diverges.
    fn check_stmt(&mut self, stmt: &ast::Stmt) -> bool {
        match &stmt.kind {
            ast::StmtKind::Let {
                mutable,
                target,
                ty,
                value,
            } => {
                let annotation = ty.map(|t| self.lower_type(t));
                let value_ty = self.infer_expr(*value, annotation.as_ref());
                let bind_ty = annotation.unwrap_or(value_ty.clone());
                let bind_ty = self.bounded_binding_type(bind_ty, stmt.span);
                // A name comes into scope after the statement that makes it, not
                // before: `let y = y` is an unknown name, and a query has to
                // agree with the checker about that.
                self.visible_from = Some(stmt.span.end);
                self.bind_binder_pattern(*target, &bind_ty, *mutable, false, None);
                self.visible_from = None;
                matches!(self.u.shallow(&value_ty), Ty::Never)
            }
            ast::StmtKind::Assign { target, op, value } => {
                self.check_assign(*target, *op, *value, stmt.span);
                false
            }
            ast::StmtKind::Expr(expr) => {
                let ty = self.infer_expr(*expr, None);
                if !self.ast.cut_short(*expr) {
                    let span = self.ast.expr(*expr).span;
                    self.stmt_results.push((span, ty.clone()));
                }
                matches!(self.u.shallow(&ty), Ty::Never)
            }
            ast::StmtKind::Loop(loop_kind) => {
                self.check_loop(loop_kind);
                false
            }
            ast::StmtKind::Assert { cond, message } => {
                let cond_span = self.ast.expr(*cond).span;
                let c = self.infer_expr(*cond, None);
                self.unify_at(&c, &Ty::Bool, cond_span, "an `assert` condition");
                if let Some(message) = message {
                    self.infer_expr(*message, Some(&Ty::Str));
                }
                false
            }
        }
    }

    /// A name is where an inferred type can double. `let v = (u, u)` makes a type
    /// twice the size of what `u` names, so `n` such lines infer a type of size
    /// `2^n` from a file that stays small. Refusing at the name keeps the growth
    /// from ever compounding, and the refusal is a mark, so the rest of the
    /// function still checks ([ADR-0029]).
    fn bounded_binding_type(&mut self, ty: Ty, span: Span) -> Ty {
        self.bounded_type(ty, span, "this name's type")
    }

    fn bounded_type(&mut self, ty: Ty, span: Span, what: &str) -> Ty {
        if !self.u.size_exceeds(&ty, MAX_TYPE_NODES) {
            return ty;
        }
        if self.reported_type_size {
            return Ty::Error;
        }
        self.reported_type_size = true;
        self.error(
            "type-size-limit",
            span,
            format!(
                "{what} is larger than Wizzy will infer — name the shape with a `struct` or an `enum`"
            ),
        );
        Ty::Error
    }

    fn check_loop(&mut self, loop_kind: &ast::LoopKind) {
        match loop_kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                let span = self.ast.expr(*iterable).span;
                let ty = if *inout {
                    self.check_place(*iterable, true)
                } else {
                    self.infer_expr(*iterable, None)
                };
                let elem_ty = match (*inout, self.u.shallow(&ty)) {
                    (true, Ty::List(elem)) => (*elem).clone(),
                    (true, Ty::Error | Ty::Never) => Ty::Error,
                    (true, other) => {
                        let shown = display(&self.u.resolve(&other), self.world);
                        self.error(
                            "inout-for-list",
                            span,
                            format!("mutating iteration needs a mutable List place, not {shown}"),
                        );
                        Ty::Error
                    }
                    (false, Ty::List(elem)) => (*elem).clone(),
                    (false, Ty::Map(k, v)) => Ty::Tuple(vec![(*k).clone(), (*v).clone()]),
                    (false, Ty::Set(elem) | Ty::Deque(elem)) => (*elem).clone(),
                    (false, Ty::Struct(id, _)) if id == self.world.range => Ty::Int,
                    (false, Ty::Error | Ty::Never) => Ty::Error,
                    (false, other) => {
                        let shown = display(&self.u.resolve(&other), self.world);
                        self.error(
                            "not-iterable",
                            span,
                            format!(
                                "`for` iterates a List, Map, Set, Deque, or Range, not {shown}"
                            ),
                        );
                        Ty::Error
                    }
                };
                if *inout
                    && !matches!(
                        &self.ast.pat(*pat).kind,
                        ast::PatKind::Path { segments, args: None }
                            if segments.len() == 1
                                && !segments[0]
                                    .text
                                    .chars()
                                    .next()
                                    .is_some_and(char::is_uppercase)
                    )
                {
                    self.error(
                        "inout-loop-pattern",
                        self.ast.pat(*pat).span,
                        "a mutating iteration binder must be one plain name so each element has one place to write back to",
                    );
                }
                let held = (*inout)
                    .then(|| access_path(self.ast, self.tables, *iterable))
                    .flatten();
                if !*inout {
                    let slot = self.reserve_hidden(self.u.resolve(&ty));
                    self.tables.iter_slots.insert(*iterable, slot);
                }
                self.push_scope(self.ast.expr(*body).span);
                self.bind_binder_pattern(*pat, &elem_ty, *inout, false, None);
                self.check_loop_body(*body);
                self.pop_scope();
                if let Some(held) = held {
                    self.check_no_read(
                        *body,
                        std::slice::from_ref(&held),
                        None,
                        self.ast.expr(*body).span,
                        ExclusiveContext::Loop,
                    );
                }
            }
            ast::LoopKind::While {
                condition: cond,
                body,
            } => {
                let span = self.ast.expr(*cond).span;
                let c = self.infer_expr(*cond, None);
                self.unify_at(&c, &Ty::Bool, span, "a `while` condition");
                self.check_loop_body(*body);
            }
            ast::LoopKind::Infinite { body } => {
                self.check_loop_body(*body);
            }
        }
    }

    fn check_loop_body(&mut self, body: ExprId) {
        self.body().loop_depth += 1;
        let ty = self.infer_expr(body, None);
        if let ExprKind::Block(block) = &self.ast.expr(body).kind
            && let Some(tail) = block.tail
            && !self.ast.cut_short(tail)
        {
            let resolved = self.u.shallow(&ty);
            if !(resolved.is_unit() || matches!(resolved, Ty::Never | Ty::Error)) {
                let span = self.ast.expr(tail).span;
                self.stmt_results.push((span, ty));
            }
        }
        self.body().loop_depth -= 1;
    }

    fn check_assign(&mut self, target: ExprId, op: Option<BinOp>, value: ExprId, span: Span) {
        let target_ty = self.check_assign_target(target, op.is_some());
        if op.is_some() {
            match self.u.shallow(&target_ty) {
                Ty::Int | Ty::Float | Ty::Error | Ty::Never => {}
                other => {
                    let shown = display(&self.u.resolve(&other), self.world);
                    self.error(
                        "numeric-op",
                        span,
                        format!("compound assignment is numeric — this target is {shown}"),
                    );
                }
            }
        }
        self.infer_expr(value, Some(&target_ty));
    }

    fn check_assign_target(&mut self, target: ExprId, compound: bool) -> Ty {
        let span = self.ast.expr(target).span;
        let ty = match self.ast.expr(target).kind.clone() {
            ExprKind::Name(_) => self.check_place(target, true),
            ExprKind::Field { .. } | ExprKind::Index { .. } => {
                let ty = self.check_place(target, true);
                if compound
                    && matches!(self.ast.expr(target).kind, ExprKind::Index { .. })
                    && self.tables.index_kind.get(&target) == Some(&IndexKind::MapKey)
                {
                    self.error(
                        "map-compound",
                        span,
                        "map entries update with `m[k] = ...` — a compound read could find nothing",
                    );
                }
                ty
            }
            ExprKind::Tuple(elems) => {
                if compound {
                    self.error(
                        "tuple-compound",
                        span,
                        "compound assignment needs a single target",
                    );
                }
                Ty::Tuple(
                    elems
                        .iter()
                        .map(|&e| self.check_assign_target(e, false))
                        .collect(),
                )
            }
            ExprKind::Missing => Ty::Error,
            _ => {
                self.error(
                    "invalid-assign-target",
                    span,
                    "only a variable, a field path, an index, or a tuple of those can be assigned",
                );
                Ty::Error
            }
        };
        self.expr_tys.push((target, ty.clone()));
        ty
    }

    /// Types an lvalue path and (optionally) enforces that its root is mutable.
    fn check_place(&mut self, expr: ExprId, need_mut: bool) -> Ty {
        let span = self.ast.expr(expr).span;
        match self.ast.expr(expr).kind.clone() {
            ExprKind::Name(name) => match self.resolve_name(&name) {
                Resolved::Value(res, ty) => {
                    self.insert_name_res(expr, res);
                    if need_mut {
                        let how = match res {
                            NameRes::Local(slot) => {
                                if self.body().locals[slot as usize].assignable {
                                    Mutability::Yes
                                } else {
                                    Mutability::Declared
                                }
                            }
                            NameRes::Capture(idx) => self.body().captures[idx as usize].mutability,
                            _ => Mutability::Declared,
                        };
                        if how != Mutability::Yes {
                            // A closure that outlives the frame holds copies, so
                            // the write would land somewhere nobody can read
                            // ([spec/05](../../../../docs/spec/05-functions.md)).
                            let (code, message) = match (res, how) {
                                (_, Mutability::Copied) => (
                                    "escaping-capture",
                                    format!("`{name}` is captured by value in an escaping closure"),
                                ),
                                (NameRes::Const(_), _) => (
                                    "immutable",
                                    format!("`{name}` is a constant and can never change"),
                                ),
                                (NameRes::Local(_) | NameRes::Capture(_), _) => (
                                    "immutable",
                                    format!(
                                        "`{name}` is immutable — declare it with `var` to mutate it"
                                    ),
                                ),
                                _ => ("immutable", format!("`{name}` is not a variable")),
                            };
                            self.error(code, span, message);
                        }
                    }
                    self.audit.push((span, ty.clone()));
                    ty
                }
                _ => {
                    // The same help the reading side gives. A name misspelled
                    // on the left of an `=` is the same mistake as one
                    // misspelled on the right.
                    let mut message = format!("cannot find `{name}`");
                    if let Some(help) = absent_value(&name) {
                        message.push_str(help);
                    } else if let Some(suggestion) = self.suggest(&name) {
                        message.push_str(&format!(" — did you mean `{suggestion}`?"));
                    }
                    self.error("unknown-name", span, message);
                    Ty::Error
                }
            },
            ExprKind::Field {
                base,
                name,
                optional,
            } => {
                if optional {
                    self.error("optional-place", span, "`?.` paths cannot be mutated");
                }
                let base_ty = self.check_place(base, need_mut);
                let field_ty = match self.u.shallow(&base_ty) {
                    Ty::Struct(id, args) => {
                        let info = self.world.struct_info(id);
                        match info.fields.iter().position(|(n, _)| n == &name.text) {
                            Some(idx) => {
                                self.insert_field_res(expr, idx as u32);
                                info.fields[idx].1.instantiate(&args)
                            }
                            None => {
                                let struct_name = info.name.clone();
                                self.error(
                                    "unknown-field",
                                    name.span,
                                    format!("`{struct_name}` has no field `{}`", name.text),
                                );
                                Ty::Error
                            }
                        }
                    }
                    Ty::Error | Ty::Never => Ty::Error,
                    other => {
                        let shown = display(&self.u.resolve(&other), self.world);
                        self.error("unknown-field", name.span, format!("{shown} has no fields"));
                        Ty::Error
                    }
                };
                self.audit.push((span, field_ty.clone()));
                field_ty
            }
            ExprKind::Index { base, index } => {
                self.check_place(base, need_mut);
                // Re-type the index against the base type computed as a place.
                let (ty, _) = self.infer_index_on_place(expr, base, index, span);
                self.audit.push((span, ty.clone()));
                ty
            }
            _ => {
                self.error(
                    "invalid-place",
                    span,
                    "expected a variable, field path, or index",
                );
                Ty::Error
            }
        }
    }

    fn infer_index_on_place(
        &mut self,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        span: Span,
    ) -> (Ty, bool) {
        // The base was already typed by check_place; look its type up again
        // without re-walking mutability.
        let base_ty = match self.ast.expr(base).kind.clone() {
            ExprKind::Name(name) => match self.resolve_name(&name) {
                Resolved::Value(_, ty) => ty,
                _ => Ty::Error,
            },
            _ => {
                // Field/index chains: retype structurally (no side effects on
                // resolution tables beyond idempotent inserts).
                self.place_type_only(base)
            }
        };
        self.infer_index_with_base(expr, base_ty, index, true, span)
    }

    fn map_place_receiver_type(&mut self, expr: ExprId) -> Option<(Ty, bool)> {
        let checkpoint = self.checkpoint();
        let diagnostics = self.tables.diagnostics.len();
        let ty = self.check_place(expr, false);
        let direct = self.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey)
            && match self.ast.expr(expr).kind {
                ExprKind::Index { base, .. } => !self.place_path_contains_map(base),
                _ => false,
            };
        let derived = self.place_path_contains_map(expr);
        let clean = !self.tables.diagnostics[diagnostics..]
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        if !derived || !clean || !self.u.is_resolved(&ty) || matches!(ty, Ty::Error) {
            self.restore(checkpoint);
            return None;
        }
        let ty = self.u.known(&ty);
        if direct {
            self.restore(checkpoint);
        } else {
            self.commit(checkpoint);
            self.expr_tys.push((expr, ty.clone()));
        }
        Some((ty, direct))
    }

    fn place_path_contains_map(&self, expr: ExprId) -> bool {
        if self.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey) {
            return true;
        }
        match self.ast.expr(expr).kind {
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                self.place_path_contains_map(base)
            }
            _ => false,
        }
    }

    fn place_type_only(&mut self, expr: ExprId) -> Ty {
        match self.ast.expr(expr).kind.clone() {
            ExprKind::Name(name) => match self.resolve_name(&name) {
                Resolved::Value(_, ty) => ty,
                _ => Ty::Error,
            },
            ExprKind::Field {
                base,
                name,
                optional: false,
            } => {
                let base_ty = self.place_type_only(base);
                match self.u.shallow(&base_ty) {
                    Ty::Struct(id, args) => {
                        let info = self.world.struct_info(id);
                        info.fields
                            .iter()
                            .find(|(n, _)| n == &name.text)
                            .map(|(_, t)| t.instantiate(&args))
                            .unwrap_or(Ty::Error)
                    }
                    _ => Ty::Error,
                }
            }
            ExprKind::Index { base, .. } => {
                let base_ty = self.place_type_only(base);
                let kind = self.tables.index_kind.get(&expr).copied();
                super::index_projection(&self.u.shallow(&base_ty), kind)
                    .map_or(Ty::Error, |(ty, _)| ty)
            }
            _ => Ty::Error,
        }
    }

    // ---- exclusivity ----

    fn check_exclusivity(&mut self, args: &[ast::Arg], receiver: Option<ExprId>, span: Span) {
        let path_of =
            |checker: &Checker, expr: ExprId| access_path(checker.ast, checker.tables, expr);

        // Each place, paired with the path it names — an expression that names
        // no path is not one anything here can reason about.
        let mut taken: Vec<(ExprId, AccessPath)> = Vec::new();
        let places = receiver
            .filter(|_| receiver.is_some())
            .into_iter()
            .chain(args.iter().filter(|a| a.is_ref).map(|a| a.value));
        for place in places {
            if let Some(path) = path_of(self, place) {
                taken.push((place, path));
            }
        }
        let refs: Vec<AccessPath> = taken.iter().map(|(_, path)| path.clone()).collect();

        for i in 0..refs.len() {
            for j in i + 1..refs.len() {
                let left = &refs[i];
                let right = &refs[j];
                if left.storage != right.storage {
                    continue;
                }
                if !disjoint(&left.segs, &right.segs) {
                    self.error(
                        "exclusivity",
                        span,
                        format!(
                            "`{}` is passed inout twice with overlapping paths — \
                             two inout paths must be statically disjoint fields",
                            left.name
                        ),
                    );
                }
            }
        }

        // Storage passed inout may not be read elsewhere in the same call —
        // including inside another `&` argument's own path, where `&xs, &ys[xs.len()]`
        // reads `xs` while it is being handed over. A place's *own* path is
        // not such a read: it is evaluated before the call takes anything.
        if refs.is_empty() {
            return;
        }
        for arg in args.iter().filter(|a| !a.is_ref) {
            self.check_no_read(arg.value, &refs, None, span, ExclusiveContext::Call);
        }
        for (place, own) in &taken {
            self.check_no_read(*place, &refs, Some(own), span, ExclusiveContext::Call);
        }
    }

    /// Reports every access in `expr` that overlaps something passed inout.
    ///
    /// `own` is the place this expression *is*, when it is one: its own path
    /// is not a read of itself.
    fn check_no_read(
        &mut self,
        expr: ExprId,
        held: &[AccessPath],
        own: Option<&AccessPath>,
        call_span: Span,
        context: ExclusiveContext,
    ) {
        let mut hits: Vec<(StorageRoot, String)> = Vec::new();
        collect_accesses(self.ast, self.tables, expr, &mut |root, _name, segs| {
            if let Some(taken) = held
                .iter()
                .filter(|taken| {
                    !own.is_some_and(|mine| {
                        mine.storage == taken.storage && mine.segs == taken.segs
                    })
                })
                .find(|taken| taken.storage == root && !disjoint(&taken.segs, segs))
                && !hits.iter().any(|(seen, _)| *seen == root)
            {
                hits.push((root, taken.name.clone()));
            }
        });
        for (_, name) in hits {
            let message = match context {
                ExclusiveContext::Call => {
                    format!("`{name}` is passed inout in this call, so it cannot also be read here")
                }
                ExclusiveContext::Loop => format!(
                    "`{name}` is held for mutating iteration, so its collection cannot be accessed inside the loop body"
                ),
            };
            self.error("exclusivity", call_span, message);
        }
    }

    // ---- type lowering within a body ----

    /// Records a trait a type must have. Inference may not have resolved the
    /// type yet, so the answer is settled once, at the end.
    fn require(&mut self, ty: &Ty, wanted: Trait, span: Span, why: impl Into<String>) {
        self.bound_checks.push(BoundCheck {
            ty: ty.clone(),
            wanted,
            span,
            why: why.into(),
        });
    }

    /// Fresh type arguments for one use of a generic definition, with its
    /// bounds recorded against them.
    fn instantiate(&mut self, bounds: &[BTreeSet<Trait>], what: &str) -> Vec<Ty> {
        let args = self.u.fresh_many(bounds.len());
        let span = self.span_hint;
        for (arg, wanted) in args.iter().zip(bounds) {
            for &t in wanted {
                self.require(arg, t, span, format!("`{what}` needs it"));
            }
        }
        args
    }

    fn call_type_args(&self, expr: ExprId) -> Vec<ast::TypeId> {
        match &self.ast.expr(expr).kind {
            ExprKind::Call { type_args, .. } | ExprKind::MethodCall { type_args, .. } => {
                type_args.clone()
            }
            _ => Vec::new(),
        }
    }

    /// Instantiates one directly resolved call from either inference or the complete
    /// explicit argument list written at that call.
    fn instantiate_for_call(
        &mut self,
        expr: ExprId,
        bounds: &[BTreeSet<Trait>],
        what: &str,
        span: Span,
    ) -> Vec<Ty> {
        let written = self.call_type_args(expr);
        if written.is_empty() {
            return self.instantiate(bounds, what);
        }

        let found = written.len();
        let mut args: Vec<Ty> = written
            .into_iter()
            .map(|arg| self.lower_type(arg))
            .collect();
        if found != bounds.len() {
            self.error(
                "type-arity",
                span,
                format!(
                    "`{what}` takes {} type argument{}, found {found}",
                    bounds.len(),
                    if bounds.len() == 1 { "" } else { "s" }
                ),
            );
            args.truncate(bounds.len());
            args.extend(self.u.fresh_many(bounds.len().saturating_sub(args.len())));
        }
        for (arg, wanted) in args.iter().zip(bounds) {
            for &trait_ in wanted {
                self.require(arg, trait_, span, format!("`{what}` needs it"));
            }
        }
        args
    }

    /// The bounds of one builtin's type parameters, in parameter order.
    fn builtin_bounds(&self, id: BuiltinId) -> Vec<BTreeSet<Trait>> {
        self.world.builtin_param_bounds(id)
    }

    fn verify_bounds(&mut self) {
        let checks = std::mem::take(&mut self.bound_checks);
        for check in checks {
            let ty = self.u.resolve(&check.ty);
            if traits::holds_from(
                self.world,
                self.module_id,
                &ty,
                check.wanted,
                &self.param_bounds,
            ) {
                continue;
            }
            let culprit = traits::blame_from(
                self.world,
                self.module_id,
                &ty,
                check.wanted,
                &self.param_bounds,
            )
            .unwrap_or(ty.clone());
            let shown = self.show(&ty);
            let blamed = self.show(&culprit);
            let detail = match culprit {
                Ty::Param(_) => {
                    let wanted = check.wanted.name();
                    let article = if wanted.starts_with(['A', 'E', 'I', 'O', 'U']) {
                        "an"
                    } else {
                        "a"
                    };
                    format!("`{blamed}` is a type parameter without {article} `{wanted}` bound")
                }
                Ty::Float if check.wanted == Trait::Hash => {
                    "`Float` is deliberately not hashable".to_string()
                }
                Ty::Fn(..) => format!("`{blamed}` is a function"),
                _ => format!("`{blamed}` does not"),
            };
            let requirement = check.wanted.requirement();
            self.error(
                "missing-bound",
                check.span,
                format!(
                    "`{shown}` must {requirement} here — {} — but {detail}",
                    check.why
                ),
            );
        }
    }

    fn lower_type(&mut self, ty: ast::TypeId) -> Ty {
        let mut diags = Vec::new();
        let generics = self.generic_names.clone();
        let lowered = self.world.lower_type(
            self.module_id,
            self.ast,
            &generics,
            &self.param_bounds,
            ty,
            &mut diags,
        );
        self.tables.diagnostics.extend(diags);
        lowered
    }

    /// Whether something inside this span has already been reported.
    ///
    /// A type left unknown by a mistake is not a second mistake. Saying so
    /// where the reader has already been told is the cascade
    /// [ADR-0029](../../../../docs/decisions/0029-marked-core.md) forbids —
    /// and the alternative, pinning the unknown to `Error` when it is made,
    /// silences later mistakes about the same variable instead.
    fn already_failed(&self, span: Span) -> bool {
        // Either way round: an error reported *inside* this span already
        // explains it, and an error whose span *contains* it was reported about
        // the very expression this type came from. `f(a, b)` with one parameter
        // too many is one mistake, and the closure argument nobody checked
        // supplied four more reports about types nothing was ever going to
        // settle.
        let reported = self.tables.diagnostics.iter().any(|d| {
            d.severity == crate::diagnostics::Severity::Error
                && ((span.start <= d.span.start && d.span.end <= span.end)
                    || (d.span.start <= span.start && span.end <= d.span.end))
        });
        // A mark counts too. The parser and the lowerer report where they put
        // one, and their diagnostics are not in this table, so an expression
        // holding a mark has been complained about already even when nothing
        // here has said a word.
        reported || self.holds_a_mark(span)
    }

    /// Whether an expression the compiler could not read sits inside this span.
    fn holds_a_mark(&self, span: Span) -> bool {
        self.ast.exprs.iter().any(|expr| {
            matches!(expr.kind, ExprKind::Missing)
                && span.start <= expr.span.start
                && expr.span.end <= span.end
        })
    }

    fn hole_inside(&self, span: Span) -> bool {
        self.holes_found.iter().any(|(expr, _)| {
            let hole = self.ast.expr(*expr).span;
            span.start <= hole.start && hole.end <= span.end
        })
    }

    // ---- end-of-body validation ----

    fn finish(mut self) {
        assert_eq!(
            self.transactions, 0,
            "an inference transaction was left open"
        );
        assert!(
            self.table_undo.is_empty() && self.body_undo.is_empty(),
            "an inference transaction left rollback entries"
        );
        assert!(
            !self.u.has_open_transaction(),
            "an inference transaction left unifier state"
        );
        assert!(
            self.candidate_probe.is_none(),
            "a candidate probe was left open"
        );
        // Holes first: they answer about themselves, and what they leave open
        // is marked so that nothing below reports it a second time.
        // Not taken: `hole_inside` reads this below, to keep a hole from
        // being reported twice at its own span.
        for (expr, ty) in self.holes_found.clone() {
            let span = self.ast.expr(expr).span;
            // A hole is not an error: it is a question the compiler can answer,
            // and the program still runs until it reaches one. Sometimes the
            // answer is that nothing has pinned it down yet, which is still an
            // answer and still not an error.
            let shown = self.u.known(&ty);
            let resolved = self.u.resolve(&ty);
            let message = if matches!(shown, Ty::Var(_) | Ty::Error) {
                "nothing here says what `???` should be — annotate it, or fill in \
                 enough around it that the compiler can tell"
                    .to_string()
            } else {
                format!("`???` here is {}", display(&shown, self.world))
            };
            let mut diagnostic = Diagnostic::error("hole", span, message);
            diagnostic.severity = crate::diagnostics::Severity::Warning;
            diagnostic.fixits.push(crate::diagnostics::FixIt {
                message: "`wzi serve` and `wzi mcp` answer `fits` with what would go here"
                    .to_string(),
                edits: Vec::new(),
                applicability: crate::diagnostics::Applicability::MaybeIncorrect,
            });
            self.tables.diagnostics.push(diagnostic);
            self.tables.holes.push(crate::check::Hole {
                expr,
                span,
                ty: resolved,
            });
            // Whatever the hole left open is answered now, so nothing below
            // asks again: a free variable reaching another reader becomes
            // "the type here can't be inferred", a second complaint about
            // this `???` and one nobody can act on. Marking the type itself
            // rather than the resolved copy is what actually binds those
            // variables, and doing it after the message keeps
            // `fn(Int) -> _` readable
            // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
            self.u.mark(&ty);
        }

        let mut reported: Vec<Span> = Vec::new();
        let audits = std::mem::take(&mut self.audit);
        for (span, ty) in audits {
            if !self.u.is_resolved(&ty)
                && !reported
                    .iter()
                    .any(|r| span.start <= r.start && r.end <= span.end)
            {
                reported.push(span);
                self.error(
                    "cannot-infer",
                    span,
                    "the type here can't be inferred — add an annotation",
                );
            }
        }

        let results = std::mem::take(&mut self.stmt_results);
        for (span, ty) in results {
            let resolved = self.u.resolve(&ty);
            if !(resolved.is_unit() || matches!(resolved, Ty::Never | Ty::Error)) {
                let shown = display(&resolved, self.world);
                self.error(
                    "unused-result",
                    span,
                    format!(
                        "this {shown} value is unused — a discarded value is written `let _ = ...`{}",
                        if self.world.holds_resource(&ty) {
                            ", except a resource, which has to be consumed"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }

        let holes = std::mem::take(&mut self.holes);
        for hole in holes {
            let ty = self.u.resolve(&hole.ty);
            if !traits::holds_from(
                self.world,
                self.module_id,
                &ty,
                Trait::Show,
                &self.param_bounds,
            ) {
                let shown = display(&ty, self.world);
                let culprit = traits::blame_from(
                    self.world,
                    self.module_id,
                    &ty,
                    Trait::Show,
                    &self.param_bounds,
                )
                .unwrap_or(ty.clone());
                let blamed = display(&culprit, self.world);
                let message = if matches!(culprit, Ty::Param(_)) {
                    format!(
                        "`{shown}` has no text form — `{blamed}` is a type parameter without a `Show` bound"
                    )
                } else if blamed == shown {
                    format!("`{shown}` has no text form")
                } else {
                    format!("`{shown}` has no text form — `{blamed}` inside it has none")
                };
                self.error("not-displayable", hole.span, message);
            }
            if let Some(spec) = hole.format {
                self.check_format(&ty, &spec, hole.span);
            }
        }

        let hash_members = std::mem::take(&mut self.hash_members);
        for (kind, span, ty) in hash_members {
            let resolved = self.u.resolve(&ty);
            let mut diagnostics = Vec::new();
            match kind {
                HashMember::MapKey => self.world.require_hashable_key(
                    self.module_id,
                    &resolved,
                    &self.param_bounds,
                    &self.generic_names,
                    span,
                    &mut diagnostics,
                ),
                HashMember::SetElement => self.world.require_hashable_set_element(
                    self.module_id,
                    &resolved,
                    &self.param_bounds,
                    &self.generic_names,
                    span,
                    &mut diagnostics,
                ),
            }
            self.tables.diagnostics.extend(diagnostics);
        }

        self.verify_bounds();

        for (expr, args) in std::mem::take(&mut self.call_type_args) {
            self.tables.call_type_args.insert(
                expr,
                args.into_iter().map(|ty| self.u.resolve(&ty)).collect(),
            );
        }
        for (expr, ty) in std::mem::take(&mut self.expr_tys) {
            let ty = self.u.resolve(&ty);
            self.tables.expr_tys.insert(expr, ty.clone());
            if matches!(ty, Ty::Float) {
                self.tables.float_exprs.insert(expr);
            }
            if self
                .world
                .is_linear(self.module_id, &ty, &self.param_bounds)
            {
                self.tables.linear_exprs.insert(expr, ty);
            }
        }
        for index in self.bindings_start..self.tables.bindings.len() {
            let ty = self.u.resolve(&self.tables.bindings[index].ty);
            self.tables.bindings[index].ty = ty;
        }
        for (pat, ty) in std::mem::take(&mut self.pat_tys) {
            let ty = self.u.resolve(&ty);
            self.tables.pat_tys.insert(pat, ty.clone());
            if self
                .world
                .is_linear(self.module_id, &ty, &self.param_bounds)
            {
                self.tables.linear_pats.insert(pat, ty);
            }
            // A pattern's type is its initializer's type, and the expression
            // sweep above already reported that — on the literal that puts the
            // resource somewhere it cannot go, which is where the mistake is
            // written. Reporting the binding's name too is the same mistake
            // twice. A pattern with no expression behind it is a parameter,
            // and those are checked against their written types.
        }
    }

    fn check_format(&mut self, ty: &Ty, spec: &ast::FormatSpec, span: Span) {
        let is_int = matches!(ty, Ty::Int);
        let is_float = matches!(ty, Ty::Float);
        let is_num = is_int || is_float;
        if matches!(ty, Ty::Error) {
            return;
        }
        let shown = display(ty, self.world);
        // One diagnostic, not one per rule the spec breaks: `{n:.1%}` on an Int
        // breaks two and is one mistake.
        let wrong = match spec.kind {
            Some(ast::FmtKind::HexLower | ast::FmtKind::HexUpper | ast::FmtKind::Binary)
                if !is_int =>
            {
                format!("hex and binary formats need Int — this is {shown}")
            }
            Some(ast::FmtKind::Scientific | ast::FmtKind::Percent) if !is_float => {
                format!("`e` and `%` formats need Float — this is {shown}")
            }
            // `,` groups decimal digits into thousands, and neither base 16,
            // base 2 nor an exponent has thousands to group. It used to be
            // applied anyway: `{1234567:,x}` was `12d,687`, digits cut into
            // threes that mean nothing, and `{1.5e9:,e}` dropped it in silence.
            Some(kind)
                if spec.comma
                    && matches!(
                        kind,
                        ast::FmtKind::HexLower
                            | ast::FmtKind::HexUpper
                            | ast::FmtKind::Binary
                            | ast::FmtKind::Scientific
                    ) =>
            {
                "`,` groups thousands, which base 16, base 2 and an exponent do not have"
                    .to_string()
            }
            _ if spec.precision.is_some() && !is_float => {
                format!("`.N` fixes decimal digits on Float — this is {shown}")
            }
            _ if (spec.comma || spec.plus || spec.zero) && !is_num => {
                format!("`,`, `+`, and zero-padding are numeric — this is {shown}")
            }
            _ => return,
        };
        self.error("bad-format-for-type", span, wrong);
    }
}

/// One step of an access path. Two paths overlap unless a field says they do not.
#[derive(PartialEq, Clone, Debug)]
pub enum Seg {
    Field(String),
    Index,
}

#[derive(Clone, Debug)]
struct AccessPath {
    storage: StorageRoot,
    name: String,
    segs: Vec<Seg>,
}

#[derive(Clone, Copy)]
enum ExclusiveContext {
    Call,
    Loop,
}

/// Whether two paths into the same root are statically known not to overlap.
fn disjoint(a: &[Seg], b: &[Seg]) -> bool {
    a.iter()
        .zip(b.iter())
        .any(|(a, b)| matches!((a, b), (Seg::Field(x), Seg::Field(y)) if x != y))
}

/// The path an expression names, when it names one at all.
fn access_path(ast: &ast::Module, tables: &ModuleTables, mut expr: ExprId) -> Option<AccessPath> {
    let mut segs = Vec::new();
    loop {
        match &ast.expr(expr).kind {
            ExprKind::Name(name) => {
                segs.reverse();
                return Some(AccessPath {
                    storage: *tables.storage_roots.get(&expr)?,
                    name: name.clone(),
                    segs,
                });
            }
            ExprKind::Field { base, name, .. } => {
                segs.push(Seg::Field(name.text.clone()));
                expr = *base;
            }
            ExprKind::Index { base, .. } => {
                segs.push(Seg::Index);
                expr = *base;
            }
            _ => return None,
        }
    }
}

/// How far a written name is from one that exists, when it is close at all.
///
/// Case is nearly free, because `Prin` is a typo for `print` and not for
/// `join` — but an exact-case match still wins a tie, so `Some` beats `some`.
fn near(candidate: &str, written: &str) -> Option<usize> {
    if candidate == written || written.len() <= 2 {
        return None;
    }
    let folded = edit_distance(&candidate.to_lowercase(), &written.to_lowercase()) * 2;
    let exact = edit_distance(candidate, written) * 2;
    let distance = folded.min(exact) + usize::from(folded < exact);
    (distance <= 4).then_some(distance)
}

/// Every place an expression reads, for [Checker::check_exclusivity].
///
/// This has to be **total**. `f(&x, ...)` moves `x` out of its slot for the
/// duration of the call ([ADR-0003](../../../../docs/decisions/0003-value-semantics-inout.md)),
/// and what is left behind is `()`; nothing may read the place while it is
/// gone, and this walker is what establishes that. A form it does not visit is
/// a form that can read the place unnoticed, so there is no catch-all arm
/// here: adding an `ExprKind` must not compile until it has been considered.
/// A match guard, an `assert` message and the body of a `spawn` or `scope`
/// were each missing, and each let a `List<Int>` end up holding `()`.
/// What a path reads on its way to the place it names.
///
/// `ys[xs.len() - 3].a` names a place under `ys`, and reads `xs` to find it.
/// [access_path] reports the place; the subscripts it walked through are
/// separate accesses, and reporting the place alone left them out — so
/// `take(&xs, ys[xs.len() - 3].a)` was accepted while the identical
/// `take(&xs, ys[0].a + xs.len())` was refused. core.md §4 requires this walk
/// to be total over the term syntax: a form it does not visit is a form that
/// can read storage while a call holds it.
fn collect_in_path(
    ast: &ast::Module,
    tables: &ModuleTables,
    expr: ExprId,
    f: &mut impl FnMut(StorageRoot, &str, &[Seg]),
) {
    match &ast.expr(expr).kind {
        ExprKind::Field { base, .. } => collect_in_path(ast, tables, *base, f),
        ExprKind::Index { base, index } => {
            collect_in_path(ast, tables, *base, f);
            collect_accesses(ast, tables, *index, f);
        }
        _ => {}
    }
}

fn collect_recovery_marks(
    ast: &ast::Module,
    expr: ExprId,
    holes: &mut Vec<ExprId>,
    missing: &mut bool,
) {
    match &ast.expr(expr).kind {
        ExprKind::Hole => holes.push(expr),
        ExprKind::Missing => *missing = true,
        ExprKind::Field { base, .. } => collect_recovery_marks(ast, *base, holes, missing),
        ExprKind::MethodCall { base, args, .. } => {
            collect_recovery_marks(ast, *base, holes, missing);
            for arg in args {
                collect_recovery_marks(ast, arg.value, holes, missing);
            }
        }
        ExprKind::Call { callee, args, .. } => {
            collect_recovery_marks(ast, *callee, holes, missing);
            for arg in args {
                collect_recovery_marks(ast, arg.value, holes, missing);
            }
        }
        ExprKind::Index { base, index } => {
            collect_recovery_marks(ast, *base, holes, missing);
            collect_recovery_marks(ast, *index, holes, missing);
        }
        ExprKind::Range { start, end, .. } => {
            collect_recovery_marks(ast, *start, holes, missing);
            collect_recovery_marks(ast, *end, holes, missing);
        }
        ExprKind::Unary { operand, .. } => collect_recovery_marks(ast, *operand, holes, missing),
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_recovery_marks(ast, *lhs, holes, missing);
            collect_recovery_marks(ast, *rhs, holes, missing);
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_recovery_marks(ast, *cond, holes, missing);
            collect_recovery_marks(ast, *then_branch, holes, missing);
            if let Some(other) = else_branch {
                collect_recovery_marks(ast, *other, holes, missing);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_recovery_marks(ast, *scrutinee, holes, missing);
            for arm in arms {
                if let Some(guard) = arm.guard {
                    collect_recovery_marks(ast, guard, holes, missing);
                }
                collect_recovery_marks(ast, arm.body, holes, missing);
            }
        }
        ExprKind::Block(block) => {
            for stmt in &block.stmts {
                collect_recovery_marks_in_stmt(ast, stmt, holes, missing);
            }
            if let Some(tail) = block.tail {
                collect_recovery_marks(ast, tail, holes, missing);
            }
        }
        ExprKind::Closure { body, .. }
        | ExprKind::Try(body)
        | ExprKind::Spawn(body)
        | ExprKind::Scope { body, .. } => collect_recovery_marks(ast, *body, holes, missing),
        ExprKind::Str(parts) => {
            for part in parts {
                if let StrPart::Hole { expr, .. } = part {
                    collect_recovery_marks(ast, *expr, holes, missing);
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => {
            for item in items {
                collect_recovery_marks(ast, *item, holes, missing);
            }
        }
        ExprKind::MapLit(entries) => {
            for (key, value) in entries {
                collect_recovery_marks(ast, *key, holes, missing);
                collect_recovery_marks(ast, *value, holes, missing);
            }
        }
        ExprKind::Return(Some(value)) => collect_recovery_marks(ast, *value, holes, missing),
        ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Return(None)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_) => {}
    }
}

fn collect_recovery_marks_in_stmt(
    ast: &ast::Module,
    stmt: &ast::Stmt,
    holes: &mut Vec<ExprId>,
    missing: &mut bool,
) {
    use ast::StmtKind as S;
    match &stmt.kind {
        S::Expr(expr) => collect_recovery_marks(ast, *expr, holes, missing),
        S::Assert { cond, message } => {
            collect_recovery_marks(ast, *cond, holes, missing);
            if let Some(message) = message {
                collect_recovery_marks(ast, *message, holes, missing);
            }
        }
        S::Let { value, .. } => collect_recovery_marks(ast, *value, holes, missing),
        S::Assign { target, value, .. } => {
            collect_recovery_marks(ast, *target, holes, missing);
            collect_recovery_marks(ast, *value, holes, missing);
        }
        S::Loop(loop_) => {
            use ast::LoopKind as L;
            match loop_ {
                L::Iter { iterable, body, .. } => {
                    collect_recovery_marks(ast, *iterable, holes, missing);
                    collect_recovery_marks(ast, *body, holes, missing);
                }
                L::While {
                    condition: cond,
                    body,
                } => {
                    collect_recovery_marks(ast, *cond, holes, missing);
                    collect_recovery_marks(ast, *body, holes, missing);
                }
                L::Infinite { body } => collect_recovery_marks(ast, *body, holes, missing),
            }
        }
    }
}

fn collect_accesses(
    ast: &ast::Module,
    tables: &ModuleTables,
    expr: ExprId,
    f: &mut impl FnMut(StorageRoot, &str, &[Seg]),
) {
    match &ast.expr(expr).kind {
        ExprKind::Name(name) => {
            if let Some(root) = tables.storage_roots.get(&expr) {
                f(*root, name, &[]);
            }
        }
        ExprKind::Field { base, .. } => match access_path(ast, tables, expr) {
            Some(path) => {
                f(path.storage, &path.name, &path.segs);
                collect_in_path(ast, tables, expr, f);
            }
            None => collect_accesses(ast, tables, *base, f),
        },
        ExprKind::MethodCall { base, args, .. } => {
            collect_accesses(ast, tables, *base, f);
            for arg in args {
                collect_accesses(ast, tables, arg.value, f);
            }
        }
        ExprKind::Call { callee, args, .. } => {
            collect_accesses(ast, tables, *callee, f);
            for arg in args {
                collect_accesses(ast, tables, arg.value, f);
            }
        }
        ExprKind::Index { base, index } => match access_path(ast, tables, expr) {
            Some(path) => {
                f(path.storage, &path.name, &path.segs);
                collect_in_path(ast, tables, expr, f);
            }
            None => {
                collect_accesses(ast, tables, *base, f);
                collect_accesses(ast, tables, *index, f);
            }
        },
        ExprKind::Range { start, end, .. } => {
            collect_accesses(ast, tables, *start, f);
            collect_accesses(ast, tables, *end, f);
        }
        ExprKind::Unary { operand, .. } => collect_accesses(ast, tables, *operand, f),
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_accesses(ast, tables, *lhs, f);
            collect_accesses(ast, tables, *rhs, f);
        }
        ExprKind::Tuple(elems) | ExprKind::List(elems) => {
            for &e in elems {
                collect_accesses(ast, tables, e, f);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_accesses(ast, tables, *k, f);
                collect_accesses(ast, tables, *v, f);
            }
        }
        ExprKind::Str(parts) => {
            for part in parts {
                if let StrPart::Hole { expr, .. } = part {
                    collect_accesses(ast, tables, *expr, f);
                }
            }
        }
        ExprKind::Try(inner) => collect_accesses(ast, tables, *inner, f),
        // A closure body is an access to everything it captures. A
        // non-escaping one captures an enclosing `var` by *reference*
        // ([spec/05](../../../../docs/spec/05-functions.md) §closure capture), so
        // `f(&x, fn() { x })` reads `x` while the call holds it — which the VM
        // saw as the hole ownership threading leaves behind.
        ExprKind::Closure { body, .. } => collect_accesses(ast, tables, *body, f),
        ExprKind::Block(block) => {
            for stmt in &block.stmts {
                collect_in_stmt(ast, tables, stmt, f);
            }
            if let Some(tail) = block.tail {
                collect_accesses(ast, tables, tail, f);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_accesses(ast, tables, *cond, f);
            collect_accesses(ast, tables, *then_branch, f);
            if let Some(other) = else_branch {
                collect_accesses(ast, tables, *other, f);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_accesses(ast, tables, *scrutinee, f);
            for arm in arms {
                // A guard runs, so a guard is an access. It was the way in.
                if let Some(guard) = arm.guard {
                    collect_accesses(ast, tables, guard, f);
                }
                collect_accesses(ast, tables, arm.body, f);
            }
        }
        ExprKind::Spawn(inner) | ExprKind::Scope { body: inner, .. } => {
            collect_accesses(ast, tables, *inner, f)
        }
        ExprKind::Return(Some(value)) => collect_accesses(ast, tables, *value, f),
        ExprKind::Missing
        | ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Return(None)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_) => {}
    }
}

fn collect_in_stmt(
    ast: &ast::Module,
    tables: &ModuleTables,
    stmt: &ast::Stmt,
    f: &mut impl FnMut(StorageRoot, &str, &[Seg]),
) {
    use ast::StmtKind as S;
    match &stmt.kind {
        S::Expr(expr) => collect_accesses(ast, tables, *expr, f),
        S::Assert { cond, message } => {
            collect_accesses(ast, tables, *cond, f);
            // The message is built when the assert fails, which is while the
            // call still holds the place.
            if let Some(message) = message {
                collect_accesses(ast, tables, *message, f);
            }
        }
        S::Let { value, .. } => collect_accesses(ast, tables, *value, f),
        S::Assign { target, value, .. } => {
            collect_accesses(ast, tables, *target, f);
            collect_accesses(ast, tables, *value, f);
        }
        S::Loop(loop_) => {
            use ast::LoopKind as L;
            match loop_ {
                L::Iter { iterable, body, .. } => {
                    collect_accesses(ast, tables, *iterable, f);
                    collect_accesses(ast, tables, *body, f);
                }
                L::While {
                    condition: cond,
                    body,
                } => {
                    collect_accesses(ast, tables, *cond, f);
                    collect_accesses(ast, tables, *body, f);
                }
                L::Infinite { body } => collect_accesses(ast, tables, *body, f),
            }
        }
    }
}

/// What to say when someone reached for a null.
///
/// Wizzy has no null, which is the kind of absence a compiler has to name
/// rather than leave to a spelling suggestion: edit distance has nothing near
/// `null` to offer, so the answer arrived as `cannot find` and stopped there.
fn absent_value(name: &str) -> Option<&'static str> {
    ["null", "nil", "undefined"]
        .iter()
        .any(|spelling| name.eq_ignore_ascii_case(spelling))
        .then_some(
            " — Wizzy has no null: an absent value is `None`, and a type that may be \
             absent is `Option<T>`",
        )
}

fn contains_nominal(ty: &Ty, wanted: OpaqueNominal) -> bool {
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Struct(id, _) if matches!(wanted, OpaqueNominal::Struct(want) if *id == want) => {
                return true;
            }
            Ty::Enum(id, _) if matches!(wanted, OpaqueNominal::Enum(want) if *id == want) => {
                return true;
            }
            Ty::Struct(_, args) | Ty::Enum(_, args) | Ty::Tuple(args) => pending.extend(args),
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => pending.push(inner),
            Ty::Map(key, value) => {
                pending.push(key);
                pending.push(value);
            }
            Ty::Fn(params, ret) => {
                pending.extend(params);
                pending.push(ret);
            }
            _ => {}
        }
    }
    false
}

/// Whether this name is a word Wizzy is holding for a future version.
fn reserved(name: &str) -> bool {
    matches!(
        crate::syntax::token::keyword(name),
        Some(crate::syntax::token::TokenKind::Reserved)
    )
}

fn const_allowed(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Name(_)
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Range { .. }
            | ExprKind::Tuple(_)
            | ExprKind::List(_)
            | ExprKind::MapLit(_)
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::Missing
    )
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// `1 piece` / `3 pieces`, so a message reads like a sentence.
fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// `1` as `1st`. Used where a parameter has a position but no name.
fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}
