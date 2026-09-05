use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};

mod patterns;
mod recovery;
mod source;
mod transactions;
mod walk;
#[cfg(test)]
use transactions::InferenceTxn;

use source::{collect_accesses, collect_recovery_marks};

use super::transaction::{
    Append, Appended, Cloned, Journal, JournalCheckpoint, Journaled, Snapshot,
};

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

#[cfg(test)]
#[path = "infer_tests.rs"]
mod tests;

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

#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mutability {
    Yes,
    /// Declared with `let`.
    Declared,
    /// Reached through a closure that outlives the frame, so what it holds is
    /// a copy ([spec/05](../../../../docs/spec/05-functions.md)).
    Copied,
}

#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
struct HoleCheck {
    ty: Ty,
    format: Option<ast::FormatSpec>,
    span: Span,
}

/// A trait a type must have, checked once inference has resolved it.
#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Copy)]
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

struct ProbeContext {
    start: ProbeStart,
    uses_start: usize,
    locals: Vec<usize>,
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

#[derive(Clone, Copy, Debug, PartialEq)]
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

#[derive(Clone, Default, Debug, PartialEq)]
struct CandidateProbe {
    potential: bool,
    potential_events: u32,
    missing: bool,
    tainted_audit: Vec<usize>,
    tainted_expr_tys: Vec<usize>,
}

struct CandidateCheckpoint {
    potential: bool,
    potential_events: u32,
    missing: bool,
    tainted_audit: usize,
    tainted_expr_tys: usize,
}

struct Candidates;

impl Snapshot<Option<CandidateProbe>> for Candidates {
    type Saved = Option<CandidateCheckpoint>;

    fn save(value: &mut Option<CandidateProbe>) -> Self::Saved {
        value.as_ref().map(|probe| {
            let CandidateProbe {
                potential,
                potential_events,
                missing,
                tainted_audit,
                tainted_expr_tys,
            } = probe;
            CandidateCheckpoint {
                potential: *potential,
                potential_events: *potential_events,
                missing: *missing,
                tainted_audit: tainted_audit.len(),
                tainted_expr_tys: tainted_expr_tys.len(),
            }
        })
    }

    fn restore(value: &mut Option<CandidateProbe>, saved: Self::Saved) {
        let Some(saved) = saved else {
            *value = None;
            return;
        };
        let probe = value.as_mut().expect("the enclosing candidate probe");
        probe.potential = saved.potential;
        probe.potential_events = saved.potential_events;
        probe.missing = saved.missing;
        assert!(probe.tainted_audit.len() >= saved.tainted_audit);
        assert!(probe.tainted_expr_tys.len() >= saved.tainted_expr_tys);
        probe.tainted_audit.truncate(saved.tainted_audit);
        probe.tainted_expr_tys.truncate(saved.tainted_expr_tys);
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

#[derive(Debug)]
struct InferenceTables<'a> {
    journal: Journal<ModuleTables>,
    output: &'a mut ModuleTables,
}

#[cfg(test)]
impl PartialEq for InferenceTables<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.journal == other.journal
    }
}

impl<'a> InferenceTables<'a> {
    fn new(output: &'a mut ModuleTables) -> Self {
        Self {
            journal: Journal::new(std::mem::take(output)),
            output,
        }
    }
}

impl Deref for InferenceTables<'_> {
    type Target = Journal<ModuleTables>;

    fn deref(&self) -> &Self::Target {
        &self.journal
    }
}

impl DerefMut for InferenceTables<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.journal
    }
}

impl Drop for InferenceTables<'_> {
    fn drop(&mut self) {
        *self.output = std::mem::take(self.journal.finalized());
    }
}

impl Snapshot<InferenceTables<'_>> for Journaled {
    type Saved = JournalCheckpoint;

    fn save(value: &mut InferenceTables<'_>) -> Self::Saved {
        value.save()
    }

    fn restore(value: &mut InferenceTables<'_>, saved: Self::Saved) {
        value.restore(saved);
    }

    fn commit(value: &mut InferenceTables<'_>, saved: Self::Saved) {
        value.commit(saved);
    }

    fn settled(value: &InferenceTables<'_>) -> bool {
        value.settled()
    }
}

struct Unified;

impl Snapshot<Unifier> for Unified {
    type Saved = UnifierCheckpoint;

    fn save(value: &mut Unifier) -> Self::Saved {
        value.checkpoint()
    }

    fn restore(value: &mut Unifier, saved: Self::Saved) {
        value.rollback(saved);
    }

    fn commit(value: &mut Unifier, saved: Self::Saved) {
        value.commit(saved);
    }

    fn settled(value: &Unifier) -> bool {
        !value.has_open_transaction()
    }
}

macro_rules! inference_checker {
    (
        inputs { $( $input:ident: &'a $input_ty:ty, )* }
        state { $( $field:ident: $ty:ty => $policy:ty, )* }
    ) => {
        struct Checker<'a> {
            $( $input: &'a $input_ty, )*
            $( $field: $ty, )*
        }

        struct Checkpoint<'a> {
            $( $field: <$policy as Snapshot<$ty>>::Saved, )*
            lifetime: std::marker::PhantomData<&'a ()>,
        }

        impl<'a> Checker<'a> {
            fn checkpoint(&mut self) -> Checkpoint<'a> {
                Checkpoint {
                    $( $field: <$policy as Snapshot<$ty>>::save(&mut self.$field), )*
                    lifetime: std::marker::PhantomData,
                }
            }

            fn restore(&mut self, checkpoint: Checkpoint<'a>) {
                $( <$policy as Snapshot<$ty>>::restore(&mut self.$field, checkpoint.$field); )*
            }

            fn commit(&mut self, checkpoint: Checkpoint<'a>) {
                $( <$policy as Snapshot<$ty>>::commit(&mut self.$field, checkpoint.$field); )*
            }

            fn assert_settled(&self) {
                $( assert!(<$policy as Snapshot<$ty>>::settled(&self.$field),
                    concat!("unclosed inference transaction: ", stringify!($field))); )*
            }

            #[cfg(test)]
            fn assert_same(&self, other: &Self) {
                $( assert_eq!(self.$field, other.$field, stringify!($field)); )*
            }
        }
    };
}

inference_checker! {
    inputs {
        world: &'a World,
        ast: &'a ast::Module,
        const_tys: &'a [Ty],
    }
    state {
        module_id: ModuleId => Cloned,
        tables: InferenceTables<'a> => Journaled,
        u: Unifier => Unified,
        bodies: Journal<Vec<BodyCtx>> => Journaled,
        generic_names: Vec<String> => Cloned,
        param_bounds: Vec<BTreeSet<Trait>> => Cloned,
        bound_checks: Append<BoundCheck> => Appended,
        span_hint: Span => Cloned,
        audit: Append<(Span, Ty)> => Appended,
        expr_tys: Append<(ExprId, Ty)> => Appended,
        pat_tys: Append<(PatId, Ty)> => Appended,
        scope_spans: Vec<Span> => Cloned,
        holes_found: Append<(ExprId, Ty)> => Appended,
        reported_type_size: bool => Cloned,
        visible_from: Option<u32> => Cloned,
        bindings_start: usize => Cloned,
        holes: Append<HoleCheck> => Appended,
        stmt_results: Append<(Span, Ty)> => Appended,
        hash_members: Append<(HashMember, Span, Ty)> => Appended,
        call_type_args: Append<(ExprId, Vec<Ty>)> => Appended,
        const_mode: bool => Cloned,
        allow_fn_param: bool => Cloned,
        scope_depth: u32 => Cloned,
        candidate_probe: Option<CandidateProbe> => Candidates,
        recovered_inputs: Journal<HashMap<ExprId, bool>> => Journaled,
        recovered_binding_uses: Journal<HashSet<Span>> => Journaled,
        observed_uses: Append<(usize, usize)> => Appended,
        binder: Option<(bool, bool)> => Cloned,
    }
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
            tables: InferenceTables::new(tables),
            u: Unifier::default(),
            bodies: Journal::default(),
            generic_names,
            param_bounds,
            bound_checks: Append::default(),
            span_hint: Span::new(0, 0),
            audit: Append::default(),
            expr_tys: Append::default(),
            pat_tys: Append::default(),
            scope_spans: Vec::new(),
            holes_found: Append::default(),
            reported_type_size: false,
            visible_from: None,
            bindings_start,
            holes: Append::default(),
            stmt_results: Append::default(),
            hash_members: Append::default(),
            call_type_args: Append::default(),
            scope_depth: 0,
            const_mode: false,
            allow_fn_param: false,
            candidate_probe: None,
            recovered_inputs: Journal::default(),
            recovered_binding_uses: Journal::default(),
            observed_uses: Append::default(),
            binder: None,
        }
    }

    fn insert_name_res(&mut self, expr: ExprId, value: NameRes) {
        let storage = self.storage_root(value);
        self.tables
            .insert(|tables| &mut tables.name_res, expr, value);
        match storage {
            Some(root) => self
                .tables
                .insert(|tables| &mut tables.storage_roots, expr, root),
            None => self.tables.remove(|tables| &mut tables.storage_roots, expr),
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
        self.tables
            .insert(|tables| &mut tables.call_res, expr, value);
    }

    fn insert_field_res(&mut self, expr: ExprId, value: u32) {
        self.tables
            .insert(|tables| &mut tables.field_res, expr, value);
    }

    fn insert_index_kind(&mut self, expr: ExprId, value: IndexKind) {
        self.tables
            .insert(|tables| &mut tables.index_kind, expr, value);
    }

    fn insert_pat_res(&mut self, expr: PatId, value: PatRes) {
        self.tables
            .insert(|tables| &mut tables.pat_res, expr, value);
    }

    fn insert_body_info(&mut self, expr: ExprId, value: BodyInfo) {
        self.tables.insert(|tables| &mut tables.bodies, expr, value);
    }

    fn insert_closure_info(&mut self, expr: ExprId, value: ClosureInfo) {
        self.tables
            .insert(|tables| &mut tables.closures, expr, value);
    }

    fn insert_opt_flatten(&mut self, expr: ExprId, value: bool) {
        self.tables
            .insert(|tables| &mut tables.opt_flatten, expr, value);
    }

    fn mark_used(&mut self, body: usize, local: usize) {
        if self.tables.active() {
            self.observed_uses.push((body, local));
        }
        self.bodies.update(
            move |bodies| &mut bodies[body].locals[local].used,
            |used| *used = true,
        );
    }

    fn insert_cell(&mut self, body: usize, slot: u32) {
        self.bodies
            .include(move |bodies| &mut bodies[body].cells, slot);
    }

    fn insert_capture_cell(&mut self, body: usize, slot: u32) {
        self.bodies
            .include(move |bodies| &mut bodies[body].capture_cells, slot);
    }

    // ---- diagnostics ----

    fn fn_field(&mut self, recv: &Ty, name: &str) -> Option<(u32, Ty)> {
        let Ty::Struct(id, ref args) = self.u.shallow(recv) else {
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
        let field = field.instantiate(args);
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
        self.tables.push(
            |tables| &mut tables.diagnostics,
            Diagnostic::error(code, span, message),
        );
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
        self.bodies.push(
            |bodies| bodies,
            BodyCtx {
                key,
                ret,
                escaping,
                locals: Vec::new(),
                scopes: vec![Vec::new()],
                captures: Vec::new(),
                cells: HashSet::new(),
                capture_cells: HashSet::new(),
                loop_depth: 0,
            },
        );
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
            self.tables
                .push(|tables| &mut tables.diagnostics, diagnostic);
        }
    }

    fn pop_body(&mut self) {
        self.scope_spans.pop();
        let body = self.bodies.pop(|bodies| bodies).expect("body");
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

    fn body(&self) -> &BodyCtx {
        self.bodies.last().expect("body")
    }

    fn push_scope(&mut self, over: Span) {
        self.scope_spans.push(over);
        self.bodies.push(
            |bodies| &mut bodies.last_mut().expect("body").scopes,
            Vec::new(),
        );
    }

    fn pop_scope(&mut self) {
        self.scope_spans.pop();
        self.bodies
            .pop(|bodies| &mut bodies.last_mut().expect("body").scopes);
    }

    fn declare(&mut self, name: &str, assignable: bool, is_param: bool, ty: Ty, span: Span) -> u32 {
        let recovered_use = self.recovered_binding_uses.contains(&span);
        let body = self.bodies.last().expect("body");
        let scope = body.scopes.last().expect("scope");
        if name != "_" && scope.iter().any(|(n, _)| n == name) {
            let message =
                format!("`{name}` is already defined in this scope — shadowing needs a new scope");
            self.error("duplicate-binding", span, message);
        }
        let over = *self.scope_spans.last().expect("a scope");
        self.tables.push(
            |tables| &mut tables.bindings,
            Binding {
                name: name.to_string(),
                ty: ty.clone(),
                decl: span,
                visible_from: self.visible_from.unwrap_or(span.start),
                over,
                assignable,
                is_param,
            },
        );
        let binding = self.tables.bindings.len() - 1;
        let body = self.bodies.last().expect("body");
        let slot = body.locals.len() as u32;
        let nothing_known = matches!(ty, Ty::Error);
        self.bodies.push(
            |bodies| &mut bodies.last_mut().expect("body").locals,
            LocalInfo {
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
            },
        );
        self.bodies.push(
            |bodies| {
                bodies
                    .last_mut()
                    .expect("body")
                    .scopes
                    .last_mut()
                    .expect("scope")
            },
            (name.to_string(), slot),
        );
        slot
    }

    fn reserve_param(&mut self, inout: bool, ty: Ty) -> u32 {
        let slot = self.body().locals.len() as u32;
        self.bodies.push(
            |bodies| &mut bodies.last_mut().expect("body").locals,
            LocalInfo {
                assignable: inout,
                is_param: true,
                ty,
                binding: None,
                used: true,
            },
        );
        slot
    }

    fn reserve_hidden(&mut self, ty: Ty) -> u32 {
        let slot = self.body().locals.len() as u32;
        self.bodies.push(
            |bodies| &mut bodies.last_mut().expect("body").locals,
            LocalInfo {
                assignable: false,
                is_param: false,
                ty,
                binding: None,
                used: true,
            },
        );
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
        self.tables.push(
            |tables| &mut tables.bindings,
            Binding {
                name: name.to_string(),
                ty,
                decl: span,
                visible_from: self.visible_from.unwrap_or(span.start),
                over,
                assignable,
                is_param: true,
            },
        );
        let binding = self.tables.bindings.len() - 1;
        self.bodies.update(
            move |bodies| &mut bodies.last_mut().expect("body").locals[slot as usize].binding,
            |current| *current = Some(binding),
        );
        self.bodies.push(
            |bodies| {
                bodies
                    .last_mut()
                    .expect("body")
                    .scopes
                    .last_mut()
                    .expect("scope")
            },
            (name.to_string(), slot),
        );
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
                    self.bodies.push(
                        move |bodies| &mut bodies[i].captures,
                        CaptureInfo {
                            source,
                            name: name.to_string(),
                            ty: ty.clone(),
                            mutability,
                            is_fn_param,
                        },
                    );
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
        let bounds = Appended::save(&mut self.bound_checks);
        let resolved = self.resolve_name(name);
        Appended::restore(&mut self.bound_checks, bounds);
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
        for body in self.bodies.iter() {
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
        walk::Walk::run(self, |walk| walk.infer(expr, expected.cloned()))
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

    fn field_prefix(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &ast::Name,
        optional: bool,
        span: Span,
    ) -> Option<Ty> {
        // `module.item` and `Enum.Variant` read as field syntax; resolve those first.
        if let ExprKind::Name(base_name) = &self.ast.expr(base).kind
            && !optional
        {
            match self.resolve_field_base_name(base_name, &name.text) {
                Resolved::Module(id) | Resolved::MarkedImport(Some(id)) => {
                    return Some(self.module_member(expr, id, name, span));
                }
                Resolved::MarkedImport(None) => return Some(Ty::Error),
                Resolved::EnumType(id) => {
                    return Some(self.variant_value(expr, id, name, span));
                }
                _ => {}
            }
        }
        if !optional && let Some((enm, _)) = self.module_enum_base(base) {
            return Some(self.variant_value(expr, enm, name, span));
        }
        if self.const_mode {
            self.error(
                "const-expr",
                span,
                "compile-time expressions cannot read fields of runtime values",
            );
            return Some(Ty::Error);
        }

        None
    }

    fn field_result(
        &mut self,
        expr: ExprId,
        base: ExprId,
        base_ty: Ty,
        name: &ast::Name,
        optional: bool,
        span: Span,
    ) -> Ty {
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
            Ty::Struct(id, ref args) => {
                if self.sealed_struct(id, name.span) {
                    return Ty::Error;
                }
                let info = self.world.struct_info(id);
                match info.fields.iter().position(|(n, _)| n == &name.text) {
                    Some(idx) => {
                        self.insert_field_res(expr, idx as u32);
                        info.fields[idx].1.instantiate(args)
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

    /// Calls where the target has named parameters: user functions and builtins.
    /// `receiver` is the dot-form base, filling the first parameter.
    #[cfg(test)]
    fn check_fn_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: &[ast::Arg],
        receiver: Option<CallReceiver>,
        span: Span,
    ) -> Ty {
        walk::Walk::run(self, |walk| {
            walk.function_call(expr, target, args.to_vec(), receiver, span)
        })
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

    fn apply_used(&mut self, used: &[(usize, usize)]) {
        for &(body, local) in used {
            self.mark_used(body, local);
        }
    }

    fn begin_probe(&self) -> ProbeContext {
        ProbeContext {
            start: self.probe_start(),
            uses_start: self.observed_uses.len(),
            locals: self.bodies.iter().map(|body| body.locals.len()).collect(),
        }
    }

    fn finish_probe(&mut self, context: ProbeContext) -> ProbeOutcome {
        let ProbeContext {
            start,
            uses_start,
            locals,
        } = context;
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
        let mut used: Vec<_> = self.observed_uses[uses_start..]
            .iter()
            .copied()
            .filter(|&(body, local)| locals.get(body).is_some_and(|length| local < *length))
            .collect();
        used.sort_unstable();
        used.dedup();
        ProbeOutcome {
            viability,
            missing: probe.missing,
            used,
        }
    }

    #[cfg(test)]
    fn probe_call(&mut self, check: impl FnOnce(&mut Self)) -> ProbeOutcome {
        let mut transaction = InferenceTxn::candidate(self);
        let context = transaction.begin_probe();
        check(&mut transaction);
        let result = transaction.finish_probe(context);
        transaction.rollback();
        result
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
        self.recovered_inputs.insert(|inputs| inputs, expr, missing);
        let mut used_slots: Vec<_> = uses
            .iter()
            .filter_map(|span| slots.get(span).copied())
            .collect();
        used_slots.sort_unstable();
        used_slots.dedup();
        for declaration in uses {
            self.recovered_binding_uses
                .include(|uses| uses, declaration);
        }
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

    // ---- operators, indexing ----

    fn binary_result(&mut self, op: BinOp, lhs_ty: &Ty, span: Span) -> Ty {
        use BinOp::*;
        match op {
            Add | Sub | Mul | Div | Rem => {
                match self.u.shallow(lhs_ty) {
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
                self.require(lhs_ty, Trait::Eq, span, "`==` is structural equality");
                Ty::Bool
            }
            Lt | Le | Gt | Ge => {
                let written = match op {
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    _ => ">=",
                };
                self.require(
                    lhs_ty,
                    Trait::Ord,
                    span,
                    format!("`{written}` needs a total order"),
                );
                Ty::Bool
            }
            And | Or | OrElse => unreachable!("short circuit operator continuation"),
        }
    }

    // ---- match ----

    // ---- blocks and statements ----

    /// A name is where an inferred type can double ([ADR-0121]); the refusal is
    /// a mark, so the rest of the function still checks.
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

    fn begin_iteration(
        &mut self,
        inout: bool,
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        ty: Ty,
    ) -> Option<AccessPath> {
        let span = self.ast.expr(iterable).span;
        let elem_ty = match (inout, &mut self.u.shallow(&ty)) {
            (true, Ty::List(elem)) => elem.take(),
            (true, Ty::Error | Ty::Never) => Ty::Error,
            (true, other) => {
                let shown = display(&self.u.resolve(other), self.world);
                self.error(
                    "inout-for-list",
                    span,
                    format!("mutating iteration needs a mutable List place, not {shown}"),
                );
                Ty::Error
            }
            (false, Ty::List(elem)) => elem.take(),
            (false, Ty::Map(k, v)) => Ty::Tuple(vec![k.take(), v.take()]),
            (false, Ty::Set(elem) | Ty::Deque(elem)) => elem.take(),
            (false, Ty::Struct(id, _)) if *id == self.world.range => Ty::Int,
            (false, Ty::Error | Ty::Never) => Ty::Error,
            (false, other) => {
                let shown = display(&self.u.resolve(other), self.world);
                self.error(
                    "not-iterable",
                    span,
                    format!("`for` iterates a List, Map, Set, Deque, or Range, not {shown}"),
                );
                Ty::Error
            }
        };
        if inout
            && !matches!(
                &self.ast.pat(pat).kind,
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
                        self.ast.pat(pat).span,
                        "a mutating iteration binder must be one plain name so each element has one place to write back to",
                    );
        }
        let held = (inout)
            .then(|| access_path(self.ast, &self.tables, iterable))
            .flatten();
        if !inout {
            let slot = self.reserve_hidden(self.u.resolve(&ty));
            self.tables
                .insert(|tables| &mut tables.iter_slots, iterable, slot);
        }
        self.push_scope(self.ast.expr(body).span);
        self.bind_binder_pattern(pat, &elem_ty, inout, false, None);
        held
    }

    fn place_name(&mut self, expr: ExprId, name: &str, need_mut: bool, span: Span) -> Ty {
        match self.resolve_name(name) {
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
                if let Some(help) = absent_value(name) {
                    message.push_str(help);
                } else if let Some(suggestion) = self.suggest(name) {
                    message.push_str(&format!(" — did you mean `{suggestion}`?"));
                }
                self.error("unknown-name", span, message);
                Ty::Error
            }
        }
    }

    fn place_field(&mut self, expr: ExprId, base_ty: Ty, name: &ast::Name, span: Span) -> Ty {
        let field_ty = match self.u.shallow(&base_ty) {
            Ty::Struct(id, ref args) => {
                let info = self.world.struct_info(id);
                match info.fields.iter().position(|(n, _)| n == &name.text) {
                    Some(idx) => {
                        self.insert_field_res(expr, idx as u32);
                        info.fields[idx].1.instantiate(args)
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

    fn place_path_contains_map(&self, mut expr: ExprId) -> bool {
        loop {
            if self.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey) {
                return true;
            }
            match self.ast.expr(expr).kind {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => expr = base,
                _ => return false,
            }
        }
    }

    fn place_type_only(&mut self, mut expr: ExprId) -> Ty {
        let mut pending = Vec::new();
        let mut ty = loop {
            match &self.ast.expr(expr).kind {
                ExprKind::Name(name) => {
                    break match self.resolve_name(name) {
                        Resolved::Value(_, ty) => ty,
                        _ => Ty::Error,
                    };
                }
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ExprKind::Index { base, .. } => {
                    pending.push(expr);
                    expr = *base;
                }
                _ => break Ty::Error,
            }
        };
        while let Some(expr) = pending.pop() {
            ty = match &self.ast.expr(expr).kind {
                ExprKind::Field { name, .. } => match self.u.shallow(&ty) {
                    Ty::Struct(id, ref args) => self
                        .world
                        .struct_info(id)
                        .fields
                        .iter()
                        .find(|(n, _)| n == &name.text)
                        .map(|(_, t)| t.instantiate(args))
                        .unwrap_or(Ty::Error),
                    _ => Ty::Error,
                },
                ExprKind::Index { .. } => super::index_projection(
                    &self.u.shallow(&ty),
                    self.tables.index_kind.get(&expr).copied(),
                )
                .map_or(Ty::Error, |(ty, _)| ty),
                _ => unreachable!("place projection"),
            };
        }
        ty
    }

    // ---- exclusivity ----

    fn check_exclusivity(&mut self, args: &[ast::Arg], receiver: Option<ExprId>, span: Span) {
        let path_of =
            |checker: &Checker, expr: ExprId| access_path(checker.ast, &checker.tables, expr);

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
        collect_accesses(self.ast, &self.tables, expr, &mut |root, _name, segs| {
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
        self.tables.extend(|tables| &mut tables.diagnostics, diags);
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
        self.assert_settled();
        assert!(
            self.observed_uses.is_empty(),
            "unowned inference use history"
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
            self.tables
                .push(|tables| &mut tables.diagnostics, diagnostic);
            self.tables.push(
                |tables| &mut tables.holes,
                crate::check::Hole {
                    expr,
                    span,
                    ty: resolved,
                },
            );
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
            self.tables
                .extend(|tables| &mut tables.diagnostics, diagnostics);
        }

        self.verify_bounds();

        for (expr, args) in std::mem::take(&mut self.call_type_args) {
            self.tables.finalized().call_type_args.insert(
                expr,
                args.into_iter().map(|ty| self.u.resolve(&ty)).collect(),
            );
        }
        for (expr, ty) in std::mem::take(&mut self.expr_tys) {
            let ty = self.u.resolve(&ty);
            self.tables.finalized().expr_tys.insert(expr, ty.clone());
            if matches!(ty, Ty::Float) {
                self.tables.finalized().float_exprs.insert(expr);
            }
            if self
                .world
                .is_linear(self.module_id, &ty, &self.param_bounds)
            {
                self.tables.finalized().linear_exprs.insert(expr, ty);
            }
        }
        for index in self.bindings_start..self.tables.bindings.len() {
            let ty = self.u.resolve(&self.tables.bindings[index].ty);
            self.tables.finalized().bindings[index].ty = ty;
        }
        for (pat, ty) in std::mem::take(&mut self.pat_tys) {
            let ty = self.u.resolve(&ty);
            self.tables.finalized().pat_tys.insert(pat, ty.clone());
            if self
                .world
                .is_linear(self.module_id, &ty, &self.param_bounds)
            {
                self.tables.finalized().linear_pats.insert(pat, ty);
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
