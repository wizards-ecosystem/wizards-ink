use std::collections::HashSet;

use crate::ast::{self, BinOp, ExprId, ExprKind, PatId, StrPart, UnOp};
use crate::check::exhaust;
use crate::check::types::*;
use std::collections::BTreeSet;

use crate::check::traits::{self, Trait};
use crate::check::world::{TypeDef, ValueDef, World};
use crate::check::{
    ArgSource, Binding, BodyInfo, CallRes, CallTarget, CaptureSource, ClosureInfo, IndexKind,
    ModuleTables, NameRes, PatRes,
};
use crate::diagnostics::{Applicability, Diagnostic, TextEdit};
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
    for param in &info.params {
        checker.declare_param(&param.name, param.inout, param.ty.clone(), param.span);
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
    binding: usize,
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

/// A point in the checker's accumulators, for [Checker::rewind].
///
/// Every list the checker appends to and reads at the end belongs here. One
/// that does not is one a probe can leave a duplicate in.
#[derive(Clone, Copy)]
struct Found {
    diagnostics: usize,
    audit: usize,
    holes_found: usize,
    holes: usize,
    map_keys: usize,
    stmt_results: usize,
    bound_checks: usize,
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
    EnumType(EnumId),
    StructType(StructId),
    Module(ModuleId),
    AmbiguousBuiltin,
    Unknown,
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
    /// Where the binding being declared becomes nameable, when that is later
    /// than its own name.
    visible_from: Option<u32>,
    /// How many bindings the module already had, so this body resolves only
    /// its own — a later body's substitution says nothing about an earlier
    /// body's type variables.
    bindings_start: usize,
    holes: Vec<HoleCheck>,
    stmt_results: Vec<(Span, Ty)>,
    map_keys: Vec<(Span, Ty)>,
    /// Resource-nesting shapes already reported in this body.
    nested_resources: HashSet<String>,
    const_mode: bool,
    allow_fn_param: bool,
    /// How many `scope` blocks enclose what is being checked — a `spawn`
    /// outside one would outlive everything.
    scope_depth: u32,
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
            visible_from: None,
            bindings_start,
            holes: Vec::new(),
            stmt_results: Vec::new(),
            map_keys: Vec::new(),
            nested_resources: HashSet::new(),
            scope_depth: 0,
            const_mode: false,
            allow_fn_param: false,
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
            if let Ty::Struct(id, _) = self.u.shallow(&local.ty)
                && self.world.struct_info(id).is_resource
            {
                continue;
            }
            let binding = &self.tables.bindings[local.binding];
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
        self.tables.bodies.insert(
            body.key,
            BodyInfo {
                slots: body.locals.len() as u32,
                cells: body.cells,
            },
        );
        if !self.bodies.is_empty() {
            self.tables.closures.insert(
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

    fn declare_param(&mut self, name: &str, inout: bool, ty: Ty, span: Span) -> u32 {
        self.declare(name, inout, true, ty, span)
    }

    fn declare_local(&mut self, name: &str, mutable: bool, ty: Ty, span: Span) -> u32 {
        self.declare(name, mutable, false, ty, span)
    }

    fn declare(&mut self, name: &str, assignable: bool, is_param: bool, ty: Ty, span: Span) -> u32 {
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
            binding,
            // A parameter is the caller's contract, not the body's choice, so
            // it is never unused in the sense worth reporting. `_` is the
            // spelling for "I do not want this", so it is already answered.
            // And a name bound with nothing known about it is one `mark_pattern`
            // put in scope so the body would not report a name the author did
            // write — whether it is a binding at all is what was not known.
            used: is_param || name.starts_with('_') || nothing_known,
        });
        body.scopes
            .last_mut()
            .expect("scope")
            .push((name.to_string(), slot));
        slot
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
        self.bodies[level].locals[slot as usize].used = true;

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
                                self.bodies[i - 1].cells.insert(s);
                            }
                            CaptureSource::Capture(c) => {
                                self.bodies[i - 1].capture_cells.insert(c);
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
        if let Some((res, ty, _, is_fn_param, _)) = self.lookup_local(name) {
            if is_fn_param && !self.allow_fn_param {
                // Reported at the use site by the caller via Resolved::Value check.
            }
            return Resolved::Value(res, ty);
        }
        let module = self.world.module(self.module_id);
        if let Some(def) = module.values.get(name) {
            return self.value_def_to_resolved(def.clone());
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
        match name {
            "Option" => return Resolved::EnumType(self.world.option),
            "Result" => return Resolved::EnumType(self.world.result),
            "ParseError" => return Resolved::EnumType(self.world.parse_error),
            _ => {}
        }
        if let Some(&id) = module.imports.get(name) {
            return Resolved::Module(id);
        }
        Resolved::Unknown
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
                let payload: Vec<Ty> = info.variants[idx as usize]
                    .1
                    .iter()
                    .map(|t| t.instantiate(&args))
                    .collect();
                let enum_ty = Ty::Enum(enm, args);
                let ty = if payload.is_empty() {
                    enum_ty
                } else {
                    Ty::Fn(payload, Box::new(enum_ty))
                };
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
        for candidate in self.nameable() {
            let Some(distance) = near(&candidate, name) else {
                continue;
            };
            // Nothing is better than a suggestion that does not compile: the
            // message this decorates is *about* the first-parameter test, so
            // the suggestion has to pass it.
            let fits = !self.candidates_for(&candidate, receiver).is_empty()
                || self.builtin_takes_first(&candidate, receiver);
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

    /// Whether a builtin under this name takes such a receiver.
    fn builtin_takes_first(&mut self, name: &str, receiver: &Ty) -> bool {
        let Some(ValueDef::Builtins(set)) = self.world.prelude_values.get(name).cloned() else {
            return false;
        };
        set.iter().any(|id| {
            let sig = self.world.builtin(*id);
            let params = sig.params.clone();
            let generics = sig.generics as usize;
            let args = self.u.fresh_many(generics);
            match params.first() {
                Some(first) => self.u.probe(receiver, &first.instantiate(&args)),
                None => false,
            }
        })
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
        let span = self.ast.expr(expr).span;
        let outer = std::mem::replace(&mut self.span_hint, span);
        let ty = self.infer_expr_inner(expr, expected);
        self.span_hint = outer;
        if let Some(exp) = expected {
            self.unify_at(&ty, exp, span, "this expression");
        }
        self.audit.push((span, ty.clone()));
        self.expr_tys.push((expr, ty.clone()));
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
            ExprKind::Missing => Ty::Error,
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
            ExprKind::Name(name) => self.infer_name(expr, &name, span),
            ExprKind::Field {
                base,
                name,
                optional,
            } => self.infer_field(expr, base, &name, optional, span),
            ExprKind::MethodCall {
                base,
                name,
                args,
                optional,
            } => self.infer_method_call(expr, base, &name, &args, optional, span),
            ExprKind::Call { callee, args } => self.infer_call(expr, callee, &args, span),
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
                    Ty::Fn(_, ret) => Ty::Task(ret),
                    _ => Ty::Error,
                }
            }
            ExprKind::Scope(body) => {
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
            ExprKind::EmptyCollection { kind, types } => {
                let expected_arity = match kind {
                    ast::CollectionKind::List => 1,
                    ast::CollectionKind::Map => 2,
                    ast::CollectionKind::Set | ast::CollectionKind::Deque => 1,
                };
                let name = match kind {
                    ast::CollectionKind::List => "List",
                    ast::CollectionKind::Map => "Map",
                    ast::CollectionKind::Set => "Set",
                    ast::CollectionKind::Deque => "Deque",
                };
                let lowered: Vec<_> = types.into_iter().map(|ty| self.lower_type(ty)).collect();
                if lowered.len() != expected_arity {
                    self.error(
                        "type-arity",
                        span,
                        format!(
                            "`{name}` takes {expected_arity} type argument{}, found {}",
                            if expected_arity == 1 { "" } else { "s" },
                            lowered.len()
                        ),
                    );
                    Ty::Error
                } else {
                    match kind {
                        ast::CollectionKind::List => {
                            Ty::List(Box::new(lowered.into_iter().next().unwrap()))
                        }
                        ast::CollectionKind::Map => {
                            let mut lowered = lowered.into_iter();
                            let key = lowered.next().unwrap();
                            let value = lowered.next().unwrap();
                            self.map_keys.push((span, key.clone()));
                            Ty::Map(Box::new(key), Box::new(value))
                        }
                        ast::CollectionKind::Set => {
                            let elem = lowered.into_iter().next().unwrap();
                            Ty::Set(Box::new(elem))
                        }
                        ast::CollectionKind::Deque => {
                            Ty::Deque(Box::new(lowered.into_iter().next().unwrap()))
                        }
                    }
                }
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
                    self.map_keys.push((span, key));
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

    fn infer_name(&mut self, expr: ExprId, name: &str, span: Span) -> Ty {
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
                self.tables.name_res.insert(expr, res);
                ty
            }
            Resolved::StructType(id) => {
                self.tables.name_res.insert(expr, NameRes::StructCtor(id));
                let info = self.world.struct_info(id);
                let bounds = info.bounds.clone();
                let what = info.name.clone();
                let args = self.instantiate(&bounds, &what);
                let fields: Vec<Ty> = info
                    .fields
                    .iter()
                    .map(|(_, t)| t.instantiate(&args))
                    .collect();
                Ty::Fn(fields, Box::new(Ty::Struct(id, args)))
            }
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
            match self.resolve_name(base_name) {
                Resolved::Module(id) => {
                    return self.module_member(expr, id, name, span);
                }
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
                let info = self.world.struct_info(id);
                match info.fields.iter().position(|(n, _)| n == &name.text) {
                    Some(idx) => {
                        self.tables.field_res.insert(expr, idx as u32);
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
        self.tables.opt_flatten.insert(expr, flattens);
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
        match self.world.module(module).types.get(&type_name).copied() {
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

    fn module_member(
        &mut self,
        expr: ExprId,
        module: ModuleId,
        name: &ast::Name,
        span: Span,
    ) -> Ty {
        let module_name = self.world.module(module).name.clone();
        match self.world.module(module).types.get(&name.text).copied() {
            Some(TypeDef::Struct(id)) => {
                self.check_type_visibility(TypeDef::Struct(id), &module_name, span);
                self.tables.name_res.insert(expr, NameRes::StructCtor(id));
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
                        self.tables.name_res.insert(expr, res);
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
        let info = self.world.enum_info(id);
        match info.variant(&name.text) {
            Some(idx) => {
                self.tables.name_res.insert(expr, NameRes::Variant(id, idx));
                let bounds = info.bounds.clone();
                let what = info.name.clone();
                let args = self.instantiate(&bounds, &what);
                let payload: Vec<Ty> = info.variants[idx as usize]
                    .1
                    .iter()
                    .map(|t| t.instantiate(&args))
                    .collect();
                let enum_ty = Ty::Enum(id, args);
                if payload.is_empty() {
                    enum_ty
                } else {
                    Ty::Fn(payload, Box::new(enum_ty))
                }
            }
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

    // ---- calls ----

    fn infer_call(&mut self, expr: ExprId, callee: ExprId, args: &[ast::Arg], span: Span) -> Ty {
        if let ExprKind::Name(name) = self.ast.expr(callee).kind.clone() {
            match self.resolve_name(&name) {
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
        match self.u.shallow(&callee_ty) {
            Ty::Fn(params, ret) => {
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
                for (i, (arg, param)) in args.iter().zip(&params).enumerate() {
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
                self.tables.call_res.insert(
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

    fn check_variant_call(
        &mut self,
        expr: ExprId,
        enm: EnumId,
        idx: u32,
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        let info = self.world.enum_info(enm);
        let variant_name = info.variants[idx as usize].0.clone();
        let bounds = info.bounds.clone();
        let generic_args = self.instantiate(&bounds, &variant_name);
        let payload: Vec<Ty> = info.variants[idx as usize]
            .1
            .iter()
            .map(|t| t.instantiate(&generic_args))
            .collect();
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
        self.tables.call_res.insert(
            expr,
            CallRes {
                target: CallTarget::Variant(enm, idx),
                args: sources,
            },
        );
        Ty::Enum(enm, generic_args)
    }
    fn check_struct_call(
        &mut self,
        expr: ExprId,
        id: StructId,
        args: &[ast::Arg],
        span: Span,
    ) -> Ty {
        let info = self.world.struct_info(id);
        let struct_name = info.name.clone();
        let bounds = info.bounds.clone();
        let generic_args = self.instantiate(&bounds, &struct_name);
        let fields: Vec<(String, Ty)> = info
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), t.instantiate(&generic_args)))
            .collect();

        let mut sources: Vec<Option<ArgSource>> = vec![None; fields.len()];
        for (i, arg) in args.iter().enumerate() {
            let arg_span = self.ast.expr(arg.value).span;
            let Some(label) = &arg.label else {
                self.error(
                    "labels-required",
                    arg_span,
                    format!("`{struct_name}` construction labels every field — `{struct_name}(field: value)`"),
                );
                self.infer_arg(arg.value, None, false);
                continue;
            };
            match fields.iter().position(|(n, _)| n == &label.text) {
                Some(idx) => {
                    if sources[idx].is_some() {
                        self.error(
                            "duplicate-arg",
                            label.span,
                            format!("field `{}` is given twice", label.text),
                        );
                    }
                    self.infer_arg(arg.value, Some(&fields[idx].1.clone()), false);
                    sources[idx] = Some(ArgSource::Given(i as u32));
                }
                None => {
                    self.error(
                        "unknown-field",
                        label.span,
                        format!("`{struct_name}` has no field `{}`", label.text),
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
        self.tables.call_res.insert(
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
        receiver: Option<(ExprId, Ty)>,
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
                let generic_args = self.instantiate(&bounds, &what);
                params = info
                    .params
                    .iter()
                    .map(|p| ParamView {
                        name: Some(p.name.clone()),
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
                let generic_args = self.instantiate(&bounds, sig.name);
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
        if let Some((recv_expr, recv_ty)) = &receiver {
            if params.is_empty() {
                self.error("arity", span, "this function takes no arguments");
            } else {
                let recv_span = self.ast.expr(*recv_expr).span;
                self.unify_at(recv_ty, &params[0].ty.clone(), recv_span, "the receiver");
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
            .map(|(e, _)| *e);
        self.check_exclusivity(args, held_receiver, span);
        self.tables.call_res.insert(
            expr,
            CallRes {
                target,
                args: sources,
            },
        );
        ret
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
        let Some(first) = args.first().filter(|arg| arg.label.is_none()) else {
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
        if matches!(first_ty, Ty::Error) {
            for arg in args.iter().skip(1) {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let mut fits: Vec<FnId> = Vec::new();
        for id in set {
            if self.fn_takes_first(*id, &first_ty) {
                fits.push(*id);
            }
        }
        match fits.as_slice() {
            [id] => self.check_fn_call(expr, CallTarget::Fn(*id), args, None, span),
            [] => {
                let shown = self.show(&first_ty);
                self.error(
                    "no-overload",
                    span,
                    format!("no `{name}` in that module takes {shown} first"),
                );
                for arg in args.iter().skip(1) {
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

    /// The functions this name could mean, given a first argument.
    ///
    /// A module's own definitions **shadow** the prelude's, the way a local
    /// binding shadows an outer one. Without that rule a direct call and a
    /// dot-call disagreed on the same arguments: the direct one picked the
    /// local function silently while the dot-call called it ambiguous, and the
    /// ambiguity was unqualifiable because there is no name for the prelude.
    fn candidates_for(&mut self, name: &str, first_ty: &Ty) -> Vec<FnId> {
        if matches!(first_ty, Ty::Error) {
            return Vec::new();
        }
        let fits = |checker: &mut Self, set: Vec<FnId>| -> Vec<FnId> {
            let mut out: Vec<FnId> = Vec::new();
            for id in set {
                if checker.fn_takes_first(id, first_ty) && !out.contains(&id) {
                    out.push(id);
                }
            }
            out
        };
        let local = self
            .world
            .module(self.module_id)
            .values
            .get(name)
            .map(|def| def.fns().to_vec())
            .unwrap_or_default();
        let local = fits(self, local);
        if !local.is_empty() {
            return local;
        }
        let prelude = self
            .world
            .prelude_fns
            .get(name)
            .cloned()
            .unwrap_or_default();
        fits(self, prelude)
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
            .map(|param| param.name.as_str())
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

    /// How much has been found so far, so that a probe can be undone.
    ///
    /// Resolving an overloaded name infers its first argument to find out
    /// which function this is, and the call below then checks that same
    /// argument properly and reports there. Everything the probe found is a
    /// duplicate of what the check will find. Rolling back only the
    /// diagnostics left the rest — a `???` in that argument was answered
    /// twice, and so was a value with no text form, because those are
    /// reported at the end from lists nobody rewound.
    fn found_so_far(&self) -> Found {
        Found {
            diagnostics: self.tables.diagnostics.len(),
            audit: self.audit.len(),
            holes_found: self.holes_found.len(),
            holes: self.holes.len(),
            map_keys: self.map_keys.len(),
            stmt_results: self.stmt_results.len(),
            bound_checks: self.bound_checks.len(),
        }
    }

    fn rewind(&mut self, to: Found) {
        self.tables.diagnostics.truncate(to.diagnostics);
        self.audit.truncate(to.audit);
        self.holes_found.truncate(to.holes_found);
        self.holes.truncate(to.holes);
        self.map_keys.truncate(to.map_keys);
        self.stmt_results.truncate(to.stmt_results);
        self.bound_checks.truncate(to.bound_checks);
    }

    /// Every function and builtin whose first parameter takes this receiver.
    fn dot_candidates(&mut self, name: &str, recv_ty: &Ty) -> Vec<CallTarget> {
        let mut candidates: Vec<CallTarget> = Vec::new();
        for id in self.candidates_for(name, recv_ty) {
            candidates.push(CallTarget::Fn(id));
        }
        if let Some(ValueDef::Builtins(set)) = self.world.prelude_values.get(name) {
            for id in set.clone() {
                let sig = self.world.builtin(id);
                if let Some(first) = sig.params.first().cloned() {
                    let generic_args = self.u.fresh_many(sig.generics as usize);
                    if self.u.probe(recv_ty, &first.instantiate(&generic_args)) {
                        candidates.push(CallTarget::Builtin(id));
                    }
                }
            }
        }
        candidates
    }

    /// Whether a function's first parameter accepts this type.
    fn fn_takes_first(&mut self, id: FnId, first_ty: &Ty) -> bool {
        let info = self.world.fn_info(id);
        let generics = info.generics as usize;
        let Some(first) = info.params.first().map(|p| p.ty.clone()) else {
            return false;
        };
        let args = self.u.fresh_many(generics);
        self.u.probe(first_ty, &first.instantiate(&args))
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
        let set: Vec<BuiltinId> = match self.world.prelude_values.get(name) {
            Some(ValueDef::Builtins(set)) => set.clone(),
            _ => Vec::new(),
        };
        // Where everything found so far ends, for the one path below that
        // checks the same argument a second time.
        let before = self.found_so_far();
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
                    return Ty::Error;
                }
            },
        };
        if !self.u.is_resolved(&first_ty) {
            self.error(
                "cannot-infer",
                span,
                format!(
                    "the type here isn't known yet, so `{name}` can't be resolved — annotate it"
                ),
            );
            return Ty::Error;
        }
        let matches: Vec<BuiltinId> = set
            .iter()
            .copied()
            .filter(|id| {
                let sig = self.world.builtin(*id);
                let mut probe_args: Vec<Ty> = Vec::new();
                for _ in 0..sig.generics {
                    probe_args.push(self.u.fresh());
                }
                match sig.params.first() {
                    Some(p) => self.u.probe(&first_ty, &p.instantiate(&probe_args)),
                    None => false,
                }
            })
            .collect();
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
        if matches!(first_ty, Ty::Error) {
            let done = first.map(|arg| arg.value);
            for arg in args.iter().filter(|arg| Some(arg.value) != done) {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        let fn_matches = self.candidates_for(name, &first_ty);
        if let [id] = fn_matches.as_slice() {
            // Asking what the first argument is, to find out which function
            // this is, is not checking it: `check_fn_call` infers it again
            // against the parameter it landed on, and reports there with the
            // expected type in hand. Keeping both said every mistake inside
            // that argument twice.
            self.rewind(before);
            return self.check_fn_call(expr, CallTarget::Fn(*id), args, receiver, span);
        }
        if fn_matches.len() > 1 {
            self.error(
                "ambiguous-call",
                span,
                format!(
                    "`{name}` is several functions here, and more than one takes {} first",
                    self.show(&first_ty)
                ),
            );
            return Ty::Error;
        }
        match matches.as_slice() {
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
                    Some(r) => {
                        self.check_fn_call(expr, CallTarget::Builtin(id), args, Some(r), span)
                    }
                    None => {
                        // First argument is already inferred; re-run mapping with the rest.
                        let sig = self.world.builtin(id);
                        let bounds = self.builtin_bounds(id);
                        let generic_args = self.instantiate(&bounds, sig.name);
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
                        self.tables.call_res.insert(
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
                    "ambiguous-call",
                    span,
                    format!("`{name}` is ambiguous here — qualify or annotate the argument"),
                );
                Ty::Error
            }
        }
    }

    fn infer_method_call(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &ast::Name,
        args: &[ast::Arg],
        optional: bool,
        span: Span,
    ) -> Ty {
        // `module.f(...)`, `module.Type(...)`, and `Enum.Variant(...)` first.
        if let ExprKind::Name(base_name) = self.ast.expr(base).kind.clone()
            && !optional
        {
            match self.resolve_name(&base_name) {
                Resolved::Module(module) => {
                    let module_name = self.world.module(module).name.clone();
                    match self.world.module(module).types.get(&name.text).copied() {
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
                Resolved::StructType(_) => {
                    self.error(
                        "type-as-value",
                        span,
                        format!("`{base_name}` is a struct type — construct it with labels"),
                    );
                    return Ty::Error;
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
        let base_ty = self.infer_expr(base, None);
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
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }
        if !self.u.is_resolved(&recv_ty) {
            self.error(
                "cannot-infer",
                span,
                "the receiver's type isn't known yet — add an annotation",
            );
            return Ty::Error;
        }

        let mut candidates = self.dot_candidates(&name.text, &recv_ty);
        // `m[k]` denotes two things, and the spec says both: a lookup, which
        // is `Option<V>`, and a place, which is the `V`. Reading it only as
        // the lookup broke the identity `a.f(b)` is `f(a, b)` — `push(&m[k], 1)`
        // worked and `m[k].push(1)` did not — so when nothing takes what it
        // reads as, the place is asked. `m[k].unwrap()` still finds the
        // `Option`, because the lookup is asked first.
        let mut recv_ty = recv_ty;
        if candidates.is_empty() && !optional {
            let as_place = self.place_type_only(base);
            if !matches!(as_place, Ty::Error) && as_place != recv_ty {
                let found = self.dot_candidates(&name.text, &as_place);
                if !found.is_empty() {
                    candidates = found;
                    recv_ty = as_place;
                }
            }
        }

        let field = self.fn_field(&recv_ty, &name.text);
        if let Some((_, field_ty)) = &field
            && !candidates.is_empty()
        {
            let shown = self.show(&recv_ty);
            let field = self.show(field_ty);
            let base_span = self.ast.expr(base).span;
            let function_tail_start = args
                .first()
                .map(|arg| self.ast.expr(arg.value).span.start)
                .unwrap_or(span.end - 1);
            let mut diagnostic = Diagnostic::error(
                "ambiguous-call",
                name.span,
                format!(
                    "`{}` is both a field of {shown} holding `{field}` and an in-scope \
                     function taking {shown} first",
                    name.text
                ),
            );
            if optional {
                diagnostic
                    .message
                    .push_str(" â€” choose one inside a `match` so `None` still short-circuits");
            } else {
                diagnostic = diagnostic
                    .with_fixit(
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
                        Applicability::MachineApplicable,
                    )
                    .with_fixit(
                        "call the function",
                        vec![
                            TextEdit {
                                span: Span::new(base_span.start, base_span.start),
                                replacement: format!("{}(", name.text),
                            },
                            TextEdit {
                                span: Span::new(base_span.end, function_tail_start),
                                replacement: if args.is_empty() { "" } else { ", " }.into(),
                            },
                        ],
                        Applicability::MachineApplicable,
                    );
            }
            self.tables.diagnostics.push(diagnostic);
            for arg in args {
                self.infer_arg(arg.value, None, false);
            }
            return Ty::Error;
        }

        let result_ty = match candidates.as_slice() {
            [] => {
                if let Some((index, field_ty)) = field {
                    self.tables.field_res.insert(expr, index);
                    self.check_value_call(expr, field_ty, args, span)
                } else {
                    let shown = self.show(&recv_ty);
                    let mut message =
                        format!("no in-scope function `{}` takes {shown} first", name.text);
                    if let Some(suggestion) = self.suggest_for(&name.text, &recv_ty) {
                        message.push_str(&format!(" — did you mean `{suggestion}`?"));
                    }
                    self.error("unknown-method", name.span, message);
                    for arg in args {
                        self.infer_arg(arg.value, None, false);
                    }
                    return Ty::Error;
                }
            }
            [target] => {
                let target = *target;
                let inout_first = match target {
                    CallTarget::Fn(id) => self
                        .world
                        .fn_info(id)
                        .params
                        .first()
                        .is_some_and(|p| p.inout),
                    CallTarget::Builtin(id) => self.world.builtin(id).first_inout,
                    _ => false,
                };
                if inout_first {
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
                self.check_fn_call(expr, target, args, Some((base, recv_ty)), span)
            }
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

        if optional {
            self.wrap_optional(expr, result_ty)
        } else {
            result_ty
        }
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
            let ty = self.infer_closure(expr, expected, !nonescaping);
            if let Some(exp) = expected {
                self.unify_at(&ty, exp, self.ast.expr(expr).span, "this closure");
            }
            self.audit.push((self.ast.expr(expr).span, ty.clone()));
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
        for (p, ty) in params.iter().zip(&param_tys) {
            self.declare_param(&p.name.text, false, ty.clone(), p.name.span);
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
        let is_range = matches!(self.ast.expr(index).kind, ExprKind::Range { .. });

        match self.u.shallow(&base_ty) {
            Ty::List(elem) => {
                if is_range {
                    self.check_range_bounds(index);
                    self.tables.index_kind.insert(expr, IndexKind::ListSlice);
                    (Ty::List(elem), true)
                } else {
                    let idx_span = self.ast.expr(index).span;
                    let idx_ty = self.infer_expr(index, None);
                    self.unify_at(&idx_ty, &Ty::Int, idx_span, "a list index");
                    self.tables.index_kind.insert(expr, IndexKind::ListIndex);
                    ((*elem).clone(), true)
                }
            }
            Ty::Map(key, value) => {
                if is_range {
                    self.error("bad-index", span, "maps are indexed by key, not by range");
                    return (Ty::Error, false);
                }
                self.infer_expr(index, Some(&key));
                self.tables.index_kind.insert(expr, IndexKind::MapKey);
                if write {
                    ((*value).clone(), true)
                } else {
                    (self.world.option_of((*value).clone()), true)
                }
            }
            Ty::Str => {
                if is_range && !write {
                    self.check_range_bounds(index);
                    self.tables.index_kind.insert(expr, IndexKind::StrSlice);
                    (Ty::Str, true)
                } else if write {
                    self.error("bad-index", span, "strings are immutable");
                    (Ty::Error, false)
                } else {
                    self.error(
                        "no-string-index",
                        span,
                        "strings aren't indexable by position — iterate `chars()` or slice `s[a..b]`",
                    );
                    (Ty::Error, false)
                }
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
                self.ast,
                &self.tables.pat_res,
                &scrut_resolved,
                arms,
                span,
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
                for arg in refused {
                    self.mark_pattern(arg, shared);
                }
            }
            ast::PatKind::LitInt(_) => {
                self.unify_at(&Ty::Int, expected, span, "this pattern");
            }
            ast::PatKind::LitBool(_) => {
                self.unify_at(&Ty::Bool, expected, span, "this pattern");
            }
            ast::PatKind::LitStr(_) => {
                self.unify_at(&Ty::Str, expected, span, "this pattern");
            }
            ast::PatKind::Range { .. } => {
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
                    None if segments.len() == 1 => {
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
                    self.tables.pat_res.insert(pat, PatRes::Binding(*slot));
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
                let slot = self.declare_local(name, false, ty.clone(), span);
                self.tables.pat_res.insert(pat, PatRes::Binding(slot));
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
        let scrut = self.u.shallow(expected);

        // Qualified variant: `Shape.Circle(...)`.
        if segments.len() == 2 {
            let (enm, enum_args) = match &scrut {
                Ty::Enum(id, targs) => (*id, targs.clone()),
                Ty::Error | Ty::Never => return,
                other => {
                    let shown = display(&self.u.resolve(other), self.world);
                    self.error(
                        "pattern-type",
                        span,
                        format!("this pattern names an enum variant, but the value is {shown}"),
                    );
                    return;
                }
            };
            let info = self.world.enum_info(enm);
            if info.name != segments[0].text {
                self.error(
                    "pattern-type",
                    segments[0].span,
                    format!(
                        "the value here is `{}`, not `{}`",
                        info.name, segments[0].text
                    ),
                );
                return;
            }
            self.bind_variant_pattern(pat, enm, &enum_args, &segments[1], args, shared);
            return;
        }
        if segments.len() > 2 {
            self.error(
                "pattern-type",
                span,
                "patterns are `Name` or `Enum.Variant`",
            );
            return;
        }

        let name = &segments[0];
        match (&scrut, args) {
            // Bare name, no args: a variant of the scrutinee's enum, else a binding.
            (Ty::Enum(id, _), None) => {
                let info = self.world.enum_info(*id);
                match info.variant(&name.text) {
                    Some(idx) => {
                        if !info.variants[idx as usize].1.is_empty() {
                            let n = info.variants[idx as usize].1.len();
                            self.error(
                                "variant-arity",
                                span,
                                format!(
                                    "`{}` carries {n} value{} — match `{}(...)`",
                                    name.text,
                                    if n == 1 { "" } else { "s" },
                                    name.text
                                ),
                            );
                        }
                        self.tables.pat_res.insert(
                            pat,
                            PatRes::Variant {
                                enm: *id,
                                variant: idx,
                            },
                        );
                    }
                    None => self.bind_name(pat, &name.text, expected, shared, span),
                }
            }
            (_, None) => self.bind_name(pat, &name.text, expected, shared, span),
            // With args: a variant, or the scrutinee struct destructured.
            (Ty::Enum(id, targs), Some(_)) => {
                let (id, targs) = (*id, targs.clone());
                self.bind_variant_pattern(pat, id, &targs, name, args, shared);
            }
            (Ty::Struct(id, targs), Some(pat_args)) => {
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
            (Ty::Error | Ty::Never | Ty::Var(_), _) => self.mark_pattern(pat, shared),
            (other, Some(_)) => {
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
        self.tables
            .pat_res
            .insert(pat, PatRes::Variant { enm, variant: idx });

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

    fn bind_struct_pattern(
        &mut self,
        pat: PatId,
        id: StructId,
        targs: &[Ty],
        pat_args: &ast::PatArgs,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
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
        self.tables.pat_res.insert(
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
                // A name comes into scope after the statement that makes it, not
                // before: `let y = y` is an unknown name, and a query has to
                // agree with the checker about that.
                self.visible_from = Some(stmt.span.end);
                self.bind_let_pattern(*target, &bind_ty, *mutable);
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
            ast::StmtKind::For(for_loop) => {
                self.check_for(for_loop);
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

    fn bind_let_pattern(&mut self, pat: PatId, ty: &Ty, mutable: bool) {
        self.pat_tys.push((pat, ty.clone()));
        let span = self.ast.pat(pat).span;
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Missing => {}
            ast::PatKind::Wildcard(refused) => {
                for arg in refused {
                    self.mark_pattern(arg, None);
                }
            }
            ast::PatKind::Path {
                segments,
                args: None,
            } if segments.len() == 1 => {
                let slot = self.declare_local(&segments[0].text, mutable, ty.clone(), span);
                self.tables.pat_res.insert(pat, PatRes::Binding(slot));
            }
            ast::PatKind::Tuple(elems) => {
                let elem_tys = self.u.fresh_many(elems.len());
                self.unify_at(&Ty::Tuple(elem_tys.clone()), ty, span, "this tuple binding");
                for (p, t) in elems.iter().zip(&elem_tys) {
                    self.bind_let_pattern(*p, t, mutable);
                }
            }
            _ => {}
        }
    }

    fn check_for(&mut self, for_loop: &ast::ForLoop) {
        match for_loop {
            ast::ForLoop::Iter {
                pat,
                iterable,
                body,
            } => {
                let span = self.ast.expr(*iterable).span;
                let ty = self.infer_expr(*iterable, None);
                let elem_ty = match self.u.shallow(&ty) {
                    Ty::List(elem) => (*elem).clone(),
                    Ty::Map(k, v) => Ty::Tuple(vec![(*k).clone(), (*v).clone()]),
                    Ty::Set(elem) | Ty::Deque(elem) => (*elem).clone(),
                    Ty::Struct(id, _) if id == self.world.range => Ty::Int,
                    Ty::Error | Ty::Never => Ty::Error,
                    other => {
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
                self.push_scope(self.ast.expr(*body).span);
                self.bind_let_pattern(*pat, &elem_ty, false);
                self.check_loop_body(*body);
                self.pop_scope();
            }
            ast::ForLoop::While { cond, body } => {
                let span = self.ast.expr(*cond).span;
                let c = self.infer_expr(*cond, None);
                self.unify_at(&c, &Ty::Bool, span, "a `for` condition");
                self.check_loop_body(*body);
            }
            ast::ForLoop::Infinite { body } => {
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
        match self.ast.expr(target).kind.clone() {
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
        }
    }

    /// Types an lvalue path and (optionally) enforces that its root is mutable.
    fn check_place(&mut self, expr: ExprId, need_mut: bool) -> Ty {
        let span = self.ast.expr(expr).span;
        match self.ast.expr(expr).kind.clone() {
            ExprKind::Name(name) => match self.resolve_name(&name) {
                Resolved::Value(res, ty) => {
                    self.tables.name_res.insert(expr, res);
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
                                self.tables.field_res.insert(expr, idx as u32);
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
        let is_range = matches!(self.ast.expr(index).kind, ExprKind::Range { .. });
        match self.u.shallow(&base_ty) {
            Ty::List(elem) => {
                if is_range {
                    self.check_range_bounds(index);
                    self.tables.index_kind.insert(expr, IndexKind::ListSlice);
                    (Ty::List(elem), true)
                } else {
                    let idx_span = self.ast.expr(index).span;
                    let t = self.infer_expr(index, None);
                    self.unify_at(&t, &Ty::Int, idx_span, "a list index");
                    self.tables.index_kind.insert(expr, IndexKind::ListIndex);
                    ((*elem).clone(), true)
                }
            }
            Ty::Map(key, value) => {
                self.infer_expr(index, Some(&key));
                self.tables.index_kind.insert(expr, IndexKind::MapKey);
                ((*value).clone(), true)
            }
            Ty::Str => {
                self.error("bad-index", span, "strings are immutable");
                (Ty::Error, false)
            }
            Ty::Error | Ty::Never => (Ty::Error, false),
            other => {
                let shown = display(&self.u.resolve(&other), self.world);
                self.error("bad-index", span, format!("{shown} is not indexable"));
                (Ty::Error, false)
            }
        }
    }

    fn place_type_only(&mut self, expr: ExprId) -> Ty {
        match self.ast.expr(expr).kind.clone() {
            ExprKind::Name(name) => match self.resolve_name(&name) {
                Resolved::Value(_, ty) => ty,
                _ => Ty::Error,
            },
            ExprKind::Field { base, name, .. } => {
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
            ExprKind::Index { base, index } => {
                let base_ty = self.place_type_only(base);
                // A range index is a slice, not an element. Reading it as one
                // typed `xs[a..b]` inside a place chain as `Int`, so
                // `xs[a..b][0]` was `Int is not indexable` — and the branches
                // in all three place navigators that handle a slice with more
                // path after it were unreachable from any source program.
                let ranged = matches!(self.ast.expr(index).kind, ExprKind::Range { .. });
                match self.u.shallow(&base_ty) {
                    Ty::List(elem) if ranged => Ty::List(elem),
                    Ty::Str if ranged => Ty::Str,
                    Ty::List(elem) => (*elem).clone(),
                    Ty::Map(_, v) => (*v).clone(),
                    _ => Ty::Error,
                }
            }
            _ => Ty::Error,
        }
    }

    // ---- exclusivity ----

    fn check_exclusivity(&mut self, args: &[ast::Arg], receiver: Option<ExprId>, span: Span) {
        let path_of = |checker: &Checker, expr: ExprId| access_path(checker.ast, expr);

        // Each place, paired with the path it names — an expression that names
        // no path is not one anything here can reason about.
        let mut taken: Vec<(ExprId, (String, Vec<Seg>))> = Vec::new();
        let places = receiver
            .filter(|_| receiver.is_some())
            .into_iter()
            .chain(args.iter().filter(|a| a.is_ref).map(|a| a.value));
        for place in places {
            if let Some(path) = path_of(self, place) {
                taken.push((place, path));
            }
        }
        let refs: Vec<(String, Vec<Seg>)> = taken.iter().map(|(_, path)| path.clone()).collect();

        for i in 0..refs.len() {
            for j in i + 1..refs.len() {
                let (root_a, segs_a) = &refs[i];
                let (root_b, segs_b) = &refs[j];
                if root_a != root_b {
                    continue;
                }
                if !disjoint(segs_a, segs_b) {
                    self.error(
                        "exclusivity",
                        span,
                        format!(
                            "`{root_a}` is passed inout twice with overlapping paths — \
                             two inout paths must be statically disjoint fields"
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
            self.check_no_read(arg.value, &refs, None, span);
        }
        for (place, own) in &taken {
            self.check_no_read(*place, &refs, Some(own), span);
        }
    }

    /// Reports every access in `expr` that overlaps something passed inout.
    ///
    /// `own` is the place this expression *is*, when it is one: its own path
    /// is not a read of itself.
    fn check_no_read(
        &mut self,
        expr: ExprId,
        held: &[(String, Vec<Seg>)],
        own: Option<&(String, Vec<Seg>)>,
        call_span: Span,
    ) {
        let mut hits: Vec<String> = Vec::new();
        collect_accesses(self.ast, expr, &mut |root, segs| {
            if own.is_some_and(|(mine, _)| mine == root) {
                return;
            }
            if held
                .iter()
                .any(|(taken, path)| taken == root && !disjoint(path, segs))
                && !hits.iter().any(|seen| seen == root)
            {
                hits.push(root.to_string());
            }
        });
        for name in hits {
            self.error(
                "exclusivity",
                call_span,
                format!("`{name}` is passed inout in this call, so it cannot also be read here"),
            );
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

    /// The bounds of one builtin's type parameters, in parameter order.
    fn builtin_bounds(&self, id: BuiltinId) -> Vec<BTreeSet<Trait>> {
        let sig = self.world.builtin(id);
        let mut out = vec![BTreeSet::new(); sig.generics as usize];
        for &(index, wanted) in crate::check::world::builtin_bounds(sig.kind) {
            if let Some(slot) = out.get_mut(index as usize) {
                slot.extend(traits::close([wanted]));
            }
        }
        out
    }

    fn verify_bounds(&mut self) {
        let checks = std::mem::take(&mut self.bound_checks);
        for check in checks {
            let ty = self.u.resolve(&check.ty);
            if traits::holds(self.world, &ty, check.wanted, &self.param_bounds) {
                continue;
            }
            let culprit = traits::blame(self.world, &ty, check.wanted, &self.param_bounds)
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
            if !traits::holds(self.world, &ty, Trait::Show, &self.param_bounds) {
                let shown = display(&ty, self.world);
                let culprit = traits::blame(self.world, &ty, Trait::Show, &self.param_bounds)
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

        let map_keys = std::mem::take(&mut self.map_keys);
        for (span, key) in map_keys {
            let resolved = self.u.resolve(&key);
            let mut diagnostics = Vec::new();
            self.world.require_hashable_key(
                &resolved,
                &self.param_bounds,
                &self.generic_names,
                span,
                &mut diagnostics,
            );
            self.tables.diagnostics.extend(diagnostics);
        }

        self.verify_bounds();

        for (expr, ty) in std::mem::take(&mut self.expr_tys) {
            let ty = self.u.resolve(&ty);
            self.tables.expr_tys.insert(expr, ty.clone());
            if matches!(ty, Ty::Float) {
                self.tables.float_exprs.insert(expr);
            }
            if self.world.holds_resource(&ty) {
                let bare = self.world.resource_of(&ty);
                self.tables.resource_exprs.insert(expr, bare);
            }
            if self.world.illegal_resource(&ty) {
                let span = self.ast.expr(expr).span;
                self.resource_nesting(&ty, span);
            }
        }
        for index in self.bindings_start..self.tables.bindings.len() {
            let ty = self.u.resolve(&self.tables.bindings[index].ty);
            self.tables.bindings[index].ty = ty;
        }
        for (pat, ty) in std::mem::take(&mut self.pat_tys) {
            let ty = self.u.resolve(&ty);
            self.tables.pat_tys.insert(pat, ty.clone());
            if self.world.holds_resource(&ty) {
                let bare = self.world.resource_of(&ty);
                self.tables.resource_pats.insert(pat, bare);
            }
            // A pattern's type is its initializer's type, and the expression
            // sweep above already reported that — on the literal that puts the
            // resource somewhere it cannot go, which is where the mistake is
            // written. Reporting the binding's name too is the same mistake
            // twice. A pattern with no expression behind it is a parameter,
            // and those are checked against their written types.
        }
    }

    fn resource_nesting(&mut self, ty: &Ty, span: Span) {
        let shown = display(ty, self.world);
        // Every later mention of the same shape is the first one's shadow: the
        // binding that could not be made is read, passed on, printed. One
        // mistake, one error.
        if !self.nested_resources.insert(shown.clone()) {
            return;
        }
        self.error(
            "resource-inside",
            span,
            format!(
                "`{shown}` puts a resource inside another type — a resource can be a binding, a parameter, a return, a field of another resource, or the payload of an `Option` or `Result`, and nothing else"
            ),
        );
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

/// Whether two paths into the same root are statically known not to overlap.
fn disjoint(a: &[Seg], b: &[Seg]) -> bool {
    a.iter()
        .zip(b.iter())
        .any(|(a, b)| matches!((a, b), (Seg::Field(x), Seg::Field(y)) if x != y))
}

/// The path an expression names, when it names one at all.
fn access_path(ast: &ast::Module, mut expr: ExprId) -> Option<(String, Vec<Seg>)> {
    let mut segs = Vec::new();
    loop {
        match &ast.expr(expr).kind {
            ExprKind::Name(name) => {
                segs.reverse();
                return Some((name.clone(), segs));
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
fn collect_in_path(ast: &ast::Module, expr: ExprId, f: &mut impl FnMut(&str, &[Seg])) {
    match &ast.expr(expr).kind {
        ExprKind::Field { base, .. } => collect_in_path(ast, *base, f),
        ExprKind::Index { base, index } => {
            collect_in_path(ast, *base, f);
            collect_accesses(ast, *index, f);
        }
        _ => {}
    }
}

fn collect_accesses(ast: &ast::Module, expr: ExprId, f: &mut impl FnMut(&str, &[Seg])) {
    match &ast.expr(expr).kind {
        ExprKind::Name(name) => f(name, &[]),
        ExprKind::Field { base, .. } => match access_path(ast, expr) {
            Some((root, segs)) => {
                f(&root, &segs);
                collect_in_path(ast, expr, f);
            }
            None => collect_accesses(ast, *base, f),
        },
        ExprKind::MethodCall { base, args, .. } => {
            collect_accesses(ast, *base, f);
            for arg in args {
                collect_accesses(ast, arg.value, f);
            }
        }
        ExprKind::Call { callee, args } => {
            collect_accesses(ast, *callee, f);
            for arg in args {
                collect_accesses(ast, arg.value, f);
            }
        }
        ExprKind::Index { base, index } => match access_path(ast, expr) {
            Some((root, segs)) => {
                f(&root, &segs);
                collect_in_path(ast, expr, f);
            }
            None => {
                collect_accesses(ast, *base, f);
                collect_accesses(ast, *index, f);
            }
        },
        ExprKind::Range { start, end, .. } => {
            collect_accesses(ast, *start, f);
            collect_accesses(ast, *end, f);
        }
        ExprKind::Unary { operand, .. } => collect_accesses(ast, *operand, f),
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_accesses(ast, *lhs, f);
            collect_accesses(ast, *rhs, f);
        }
        ExprKind::Tuple(elems) | ExprKind::List(elems) => {
            for &e in elems {
                collect_accesses(ast, e, f);
            }
        }
        ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                collect_accesses(ast, *k, f);
                collect_accesses(ast, *v, f);
            }
        }
        ExprKind::Str(parts) => {
            for part in parts {
                if let StrPart::Hole { expr, .. } = part {
                    collect_accesses(ast, *expr, f);
                }
            }
        }
        ExprKind::Try(inner) => collect_accesses(ast, *inner, f),
        // A closure body is an access to everything it captures. A
        // non-escaping one captures an enclosing `var` by *reference*
        // ([spec/05](../../../../docs/spec/05-functions.md) §closure capture), so
        // `f(&x, fn() { x })` reads `x` while the call holds it — which the VM
        // saw as the hole ownership threading leaves behind.
        ExprKind::Closure { body, .. } => collect_accesses(ast, *body, f),
        ExprKind::Block(block) => {
            for stmt in &block.stmts {
                collect_in_stmt(ast, stmt, f);
            }
            if let Some(tail) = block.tail {
                collect_accesses(ast, tail, f);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_accesses(ast, *cond, f);
            collect_accesses(ast, *then_branch, f);
            if let Some(other) = else_branch {
                collect_accesses(ast, *other, f);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_accesses(ast, *scrutinee, f);
            for arm in arms {
                // A guard runs, so a guard is an access. It was the way in.
                if let Some(guard) = arm.guard {
                    collect_accesses(ast, guard, f);
                }
                collect_accesses(ast, arm.body, f);
            }
        }
        ExprKind::Spawn(inner) | ExprKind::Scope(inner) => collect_accesses(ast, *inner, f),
        ExprKind::Return(Some(value)) => collect_accesses(ast, *value, f),
        ExprKind::Missing
        | ExprKind::EmptyCollection { .. }
        | ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Return(None)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_) => {}
    }
}

fn collect_in_stmt(ast: &ast::Module, stmt: &ast::Stmt, f: &mut impl FnMut(&str, &[Seg])) {
    use ast::StmtKind as S;
    match &stmt.kind {
        S::Expr(expr) => collect_accesses(ast, *expr, f),
        S::Assert { cond, message } => {
            collect_accesses(ast, *cond, f);
            // The message is built when the assert fails, which is while the
            // call still holds the place.
            if let Some(message) = message {
                collect_accesses(ast, *message, f);
            }
        }
        S::Let { value, .. } => collect_accesses(ast, *value, f),
        S::Assign { target, value, .. } => {
            collect_accesses(ast, *target, f);
            collect_accesses(ast, *value, f);
        }
        S::For(loop_) => {
            use ast::ForLoop as F;
            match loop_ {
                F::Iter { iterable, body, .. } => {
                    collect_accesses(ast, *iterable, f);
                    collect_accesses(ast, *body, f);
                }
                F::While { cond, body } => {
                    collect_accesses(ast, *cond, f);
                    collect_accesses(ast, *body, f);
                }
                F::Infinite { body } => collect_accesses(ast, *body, f),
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
            | ExprKind::EmptyCollection { .. }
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
