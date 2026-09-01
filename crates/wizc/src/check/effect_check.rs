//! Dial-3 effect checking: infer what every function really does, then check its
//! exact private clause or public authority ceiling.
//!
//! Inference is set-based and rank-1 (Koka/Flix's shape). A function's effect is
//! its **ground** set — what its own body and its non-polymorphic callees do —
//! plus a set of **parameter positions** it forwards: `map(xs, f)` has whatever
//! effects `f` has, and writes nothing in its signature to say so. Only the
//! ground set is rendered, which is why a bare-looking higher-order signature is
//! polymorphic rather than a claim of purity (docs/design/effects.md).
//!
//! The rank-1 boundary is where a function value stops being an argument: a
//! function value that is stored, returned, or otherwise escapes must be
//! authority-free, because a bare `fn` type in data constrains authority, not
//! the other behavior facets. Effect rows in types — the
//! escape hatch for storing an effectful callback — arrive with v0.3.

use std::collections::{BTreeSet, HashMap};

use crate::ast::{self, ExprId, ExprKind, StmtKind};
use crate::check::effects::{EffectId, EffectSet};
use crate::check::types::{FnId, ModuleId};
use crate::check::world::{self, World};
use crate::check::{CallTarget, ModuleTables, NameRes, PatRes};
use crate::diagnostics::{Applicability, Diagnostic, TextEdit};
use crate::span::Span;

/// Whether a function's body still has a hole in it.
fn has_hole(tables: &ModuleTables, info: &world::FnInfo) -> bool {
    tables
        .holes
        .iter()
        .any(|hole| info.span.start <= hole.span.start && hole.span.end <= info.span.end)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum BehaviorFacet {
    State,
    Suspend,
    Nondeterministic,
    Terminate,
    Nonportable,
}

impl BehaviorFacet {
    pub fn name(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Suspend => "suspend",
            Self::Nondeterministic => "nondeterministic",
            Self::Terminate => "terminate",
            Self::Nonportable => "nonportable",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum CaptureProvenance {
    Ambient,
    Captured,
    Supplied,
}

impl CaptureProvenance {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ambient => "ambient",
            Self::Captured => "captured",
            Self::Supplied => "supplied",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct CaptureOrigin {
    pub effect: EffectId,
    pub provenance: CaptureProvenance,
}

/// The full capture summary. `ground` is the authority projection retained for
/// source clauses and existing consumers.

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct FnEffects {
    pub ground: EffectSet,
    pub origins: BTreeSet<CaptureOrigin>,
    pub params: BTreeSet<u32>,
    pub cleanup_params: BTreeSet<u32>,
    pub facets: BTreeSet<BehaviorFacet>,
    pub unknown: bool,
}

impl FnEffects {
    fn is_empty(&self) -> bool {
        self.ground.is_empty()
            && self.params.is_empty()
            && self.cleanup_params.is_empty()
            && self.facets.is_empty()
            && !self.unknown
    }

    fn is_authority_free(&self) -> bool {
        self.ground.is_empty() && self.params.is_empty() && self.cleanup_params.is_empty()
    }

    fn absorb(&mut self, other: &FnEffects) -> bool {
        let mut changed = self.ground.extend(&other.ground);
        let origins_before = self.origins.len();
        self.origins.extend(other.origins.iter().copied());
        changed |= self.origins.len() != origins_before;
        let before = self.params.len();
        self.params.extend(other.params.iter().copied());
        let cleanup_before = self.cleanup_params.len();
        self.cleanup_params
            .extend(other.cleanup_params.iter().copied());
        let facets_before = self.facets.len();
        self.facets.extend(other.facets.iter().copied());
        let learned_unknown = !self.unknown && other.unknown;
        self.unknown |= other.unknown;
        changed
            || self.params.len() != before
            || self.cleanup_params.len() != cleanup_before
            || self.facets.len() != facets_before
            || learned_unknown
    }
}

/// Every function's inferred effects, plus the effects of each test block.
#[derive(Default, Debug)]
pub struct EffectAnalysis {
    pub fns: Vec<FnEffects>,
    pub tests: Vec<FnEffects>,
}

/// Infers effects across the whole program, and — when `report` — verifies
/// every `uses` clause against what it inferred.
///
/// The two halves separate because they answer to different callers. Inference
/// runs on every program, however broken, so `wzi effects` and the derived
/// manifest always have something to say
/// ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)). Reporting waits
/// for the rest of the program to check: a clause that disagrees with an
/// inference drawn through an unresolved call is not news.
pub fn check(
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    report: bool,
) -> EffectAnalysis {
    let mut analysis = EffectAnalysis {
        fns: vec![FnEffects::default(); world.fns.len()],
        tests: vec![FnEffects::default(); world.tests.len()],
    };

    // A worklist over the call graph, re-walking only what a change can reach —
    // rather than every body on every pass, which is quadratic in call depth.
    // Each function's slot table is carried between walks so it converges too.
    // Everything here only ever adds effects, so it terminates.
    let mut slots: Vec<SlotEffects> = vec![SlotEffects::new(); world.fns.len()];
    let mut callers: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); world.fns.len()];
    let mut queue: Vec<usize> = (0..world.fns.len()).collect();
    let mut queued: Vec<bool> = vec![true; world.fns.len()];

    while let Some(index) = queue.pop() {
        queued[index] = false;
        let info = &world.fns[index];
        let module = module_ast(modules, info.module);
        let mut walker = Walker::new(
            world,
            module,
            &analysis,
            tables_of(tables, info.module),
            std::mem::take(&mut slots[index]),
        );
        walker.enter_fn(FnId(index as u32));
        walker.expr(info.body, Position::Value);
        let outcome = walker.finish();
        for callee in &outcome.calls {
            callers[callee.0 as usize].insert(index);
        }
        slots[index] = outcome.slots;

        let mut merged = analysis.fns[index].clone();
        let grew = merged.absorb(&outcome.effects);
        analysis.fns[index] = merged;
        let wake = |target: usize, queue: &mut Vec<usize>, queued: &mut Vec<bool>| {
            if !queued[target] {
                queued[target] = true;
                queue.push(target);
            }
        };
        // A body whose own slots grew may see more of itself next time.
        if outcome.slots_grew {
            wake(index, &mut queue, &mut queued);
        }
        if grew {
            for caller in callers[index].clone() {
                wake(caller, &mut queue, &mut queued);
            }
        }
    }

    if !report {
        return analysis;
    }

    // A second, diagnostic-producing pass: the fixpoint above runs many times,
    // so it must stay silent.
    let mut effects_erased = false;
    for (index, settled) in slots.into_iter().enumerate() {
        let info = &world.fns[index];
        let module = module_ast(modules, info.module);
        let mut walker = Walker::new(
            world,
            module,
            &analysis,
            tables_of(tables, info.module),
            settled,
        );
        walker.enter_fn(FnId(index as u32));
        walker.expr(info.body, Position::Value);
        let diagnostics = walker.take_diagnostics();
        effects_erased |= walker.erased;
        tables_mut(tables, info.module)
            .diagnostics
            .extend(diagnostics);
    }

    for index in 0..world.tests.len() {
        let info = &world.tests[index];
        let module = module_ast(modules, info.module);
        // A test block settles its own slots first, then reports: the settling
        // walks must stay silent for the same reason.
        let mut carried = SlotEffects::new();
        let mut diagnostics;
        loop {
            let mut walker = Walker::new(
                world,
                module,
                &analysis,
                tables_of(tables, info.module),
                std::mem::take(&mut carried),
            );
            walker.enter_test();
            walker.expr(info.body, Position::Value);
            diagnostics = walker.take_diagnostics();
            effects_erased |= walker.erased;
            let outcome = walker.finish();
            analysis.tests[index] = outcome.effects;
            carried = outcome.slots;
            if !outcome.slots_grew {
                break;
            }
        }
        tables_mut(tables, info.module)
            .diagnostics
            .extend(diagnostics);
    }

    verify_clauses(world, &analysis, tables, effects_erased);
    analysis
}

/// Private clauses describe the current body exactly. Public clauses are
/// canonical authority ceilings and may reserve unused headroom.
///
/// The comparison is against the clause *as written*, not against its
/// canonical form, so `uses fs.read, fs.write` is corrected to `uses fs` rather
/// than quietly accepted. One effect set, one spelling — which is what lets
/// `wzi fmt` and `wzi fix` agree without `wzi fmt` knowing the effect forest.
/// `effects_erased` says whether any walk erased a function value's effects to
/// make its type fit. What the analysis knows is then an under-estimate, and an
/// under-estimate can only ever make a clause look too generous — which is
/// exactly what happened: `main` calling a closure that prints was told it
/// claims `io` and never uses it, and offered a fix that deletes a correct
/// clause. `missing-effect` stays, because an effect the analysis *did* find is
/// real; `dead-effect` cannot be trusted at all.
///
/// It arrives as an argument because it is a fact the walks produced. It used
/// to be recovered by searching the finished diagnostics for the code the walk
/// pushes — one pass reading another's prose to learn what it had computed.
fn verify_clauses(
    world: &World,
    analysis: &EffectAnalysis,
    tables: &mut [ModuleTables],
    effects_erased: bool,
) {
    let carriable = world.carriable_effects();
    for index in 0..world.fns.len() {
        let info = &world.fns[index];
        // A clause is a proof about a body. A body with a `???` in it is not
        // written yet, so there is nothing to hold it to in either direction.
        if has_hole(tables_of(tables, info.module), info) {
            continue;
        }
        let actual = world.effects.canonical(&analysis.fns[index].ground);
        let declared = info.declared_effects.clone();
        let declared_set = world.effects.canonical(&declared);

        if info.is_pub {
            let span = info.uses_span.unwrap_or(info.span);
            if declared != declared_set {
                let wanted = world.effects.clause(&declared_set);
                let replacement = if wanted.is_empty() {
                    String::new()
                } else {
                    format!(" {wanted}")
                };
                tables_mut(tables, info.module).diagnostics.push(
                    Diagnostic::error(
                        "uncanonical-effects",
                        span,
                        format!(
                            "`{}` spells its public authority ceiling the long way — write `{wanted}`",
                            info.name
                        ),
                    )
                    .with_fixit(
                        format!("write the one canonical ceiling, `{wanted}`"),
                        vec![TextEdit {
                            span: Span::new(
                                info.sig_end,
                                info.uses_span.map(|span| span.end).unwrap_or(info.sig_end),
                            ),
                            replacement,
                        }],
                        Applicability::MachineApplicable,
                    ),
                );
                continue;
            }

            let missing = EffectSet::of(analysis.fns[index].ground.iter().filter(|actual| {
                !declared
                    .iter()
                    .any(|ceiling| world.effects.covers(ceiling, *actual))
            }));
            if missing.is_empty() {
                continue;
            }
            let missing = world.effects.canonical(&missing);
            let mut widened = declared.clone();
            widened.extend(&analysis.fns[index].ground);
            let widened = world.effects.canonical(&widened);
            let wanted = world.effects.clause(&widened);
            let replacement = format!(" {wanted}");
            let names = world.effects.render(&missing);
            tables_mut(tables, info.module).diagnostics.push(
                Diagnostic::error(
                    "missing-effect",
                    span,
                    format!(
                        "`{}` uses {names} outside its declared public authority ceiling",
                        info.name
                    ),
                )
                .with_fixit(
                    format!(
                        "widen the ceiling without discarding its reserved headroom: `{wanted}`"
                    ),
                    vec![TextEdit {
                        span: Span::new(
                            info.sig_end,
                            info.uses_span.map(|span| span.end).unwrap_or(info.sig_end),
                        ),
                        replacement,
                    }],
                    Applicability::MachineApplicable,
                ),
            );
            continue;
        }
        if actual == declared {
            continue;
        }

        let wanted = world.effects.clause(&actual);
        let replacement = if wanted.is_empty() {
            String::new()
        } else {
            format!(" {wanted}")
        };
        let edit = TextEdit {
            span: Span::new(
                info.sig_end,
                info.uses_span.map(|s| s.end).unwrap_or(info.sig_end),
            ),
            replacement,
        };

        // Which effects are genuinely new or genuinely gone is a question about
        // the sets, not their spelling.
        let missing: Vec<&str> = actual
            .iter()
            .filter(|id| !declared_set.contains(*id))
            .map(|id| world.effects.path(id))
            .collect();
        let dead: Vec<&str> = declared_set
            .iter()
            .filter(|id| !actual.contains(*id))
            .map(|id| world.effects.path(id))
            .collect();

        let span = info.uses_span.unwrap_or(info.span);
        // Same set, different spelling: `uses fs.read, fs.write` for `uses fs`.
        let (code, message) = if missing.is_empty() && dead.is_empty() {
            (
                "uncanonical-effects",
                format!(
                    "`{}` spells its effects the long way — every effect under `{}` applies",
                    info.name,
                    world.effects.render(&actual)
                ),
            )
        } else if dead.is_empty() {
            (
                "missing-effect",
                format!(
                    "`{}` uses {} but its signature does not say so",
                    info.name,
                    missing.join(", ")
                ),
            )
        } else if missing.is_empty() {
            // An effect no primitive carries is a different thing from an
            // effect this body happens not to reach: no body can reach it, so
            // "never uses it" reads as a mistake the author did not make, and
            // the fix — drop the clause — is the one thing they must not do.
            let unreachable: Vec<&str> = dead
                .iter()
                .copied()
                .filter(|path| !carriable.contains(path))
                .collect();
            if unreachable.len() == dead.len() {
                (
                    "unperformable-effect",
                    format!(
                        "nothing can perform {} yet, so `{}` cannot use {}",
                        unreachable.join(", "),
                        info.name,
                        if unreachable.len() == 1 { "it" } else { "them" }
                    ),
                )
            } else {
                (
                    "dead-effect",
                    format!(
                        "`{}` claims {} but never uses {}",
                        info.name,
                        dead.join(", "),
                        if dead.len() == 1 { "it" } else { "them" }
                    ),
                )
            }
        } else {
            (
                "wrong-effects",
                format!(
                    "`{}` uses {} and does not use {}",
                    info.name,
                    missing.join(", "),
                    dead.join(", ")
                ),
            )
        };

        // A `pub` clause is a promise about what this function may *ever* do,
        // not a measurement of what it does today. Widening one is a major
        // version ([ADR-0034](../../../../docs/decisions/0034-effect-versioning.md)),
        // so reserving headroom is a thing an author does deliberately — and
        // reporting it at all would be reporting the deliberate act. A private
        // clause has no compatibility to protect, so an unused effect there is
        // simply wrong.
        //
        // The headroom stays visible: `wzi effects` shows declared beside
        // inferred, which is where a reader looks for it.
        if code == "dead-effect" && (info.is_pub || effects_erased) {
            continue;
        }
        // A clause naming an effect nothing can perform is not something to
        // rewrite. `wzi fix` must leave it alone: the author declared the
        // effect on purpose, and deleting the clause silently is how a machine
        // undoes an intention it did not understand.
        let (help, applicability) = if code == "unperformable-effect" {
            (
                "an effect reaches a function through a primitive, and every primitive is a builtin today — a declared effect waits on capability values (v0.3)"
                    .to_string(),
                Applicability::MaybeIncorrect,
            )
        } else if wanted.is_empty() {
            (
                "drop the clause — a bare signature is a proof of authority freedom".to_string(),
                Applicability::MachineApplicable,
            )
        } else {
            (
                format!("write `{wanted}` — `wzi fix` does this for you"),
                Applicability::MachineApplicable,
            )
        };
        let diagnostic =
            Diagnostic::error(code, span, message).with_fixit(help, vec![edit], applicability);
        tables_mut(tables, info.module).diagnostics.push(diagnostic);
    }
}

fn module_ast<'a>(modules: &'a [(String, &'a ast::Module)], module: ModuleId) -> &'a ast::Module {
    modules[module.0 as usize - world::STD_MODULES].1
}

fn tables_of(tables: &[ModuleTables], module: ModuleId) -> &ModuleTables {
    &tables[module.0 as usize - world::STD_MODULES]
}

fn tables_mut(tables: &mut [ModuleTables], module: ModuleId) -> &mut ModuleTables {
    &mut tables[module.0 as usize - world::STD_MODULES]
}

/// Where a function-valued expression sits, which decides whether it may carry
/// authority at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    /// Any ordinary value position: a function value here must be authority-free.
    Value,
    /// An argument to an effect-polymorphic parameter: effects flow to us.
    PolyArg,
    /// The callee of a direct call: effects happen here.
    Callee,
    /// The initialiser of a simple binding: effects travel with the binding,
    /// into the slot of the scope that owns it.
    Bind(usize, u32),
}

struct Scope {
    /// Which body this scope belongs to — `None` for a named function's own
    /// frame, `Some(closure)` for a closure's. It keys the carried slot table.
    body: Option<ExprId>,
    captures: Vec<crate::check::CaptureSource>,
    /// Set only for the outermost scope of a named function.
    fn_id: Option<FnId>,
}

/// What every function-valued local slot in one function's bodies does.
///
/// This is carried **across** walks of the same function and only ever grows,
/// which is what makes the analysis flow-insensitive rather than
/// source-order-sensitive: a slot assigned late in a loop body is still known
/// to exercise authority when the loop runs again. A single linear walk would call it
/// authority-free, and a bare signature would then be a lie.
pub type SlotEffects = HashMap<(Option<ExprId>, u32), FnEffects>;

/// What one walk of one body learned.
struct Outcome {
    effects: FnEffects,
    slots: SlotEffects,
    /// Whether the slot table grew, which means another walk may see more.
    slots_grew: bool,
    /// The named functions this body calls, for the call-graph worklist.
    calls: BTreeSet<FnId>,
}

struct Walker<'a> {
    world: &'a World,
    module: &'a ast::Module,
    analysis: &'a EffectAnalysis,
    tables: &'a ModuleTables,
    scopes: Vec<Scope>,
    effects: FnEffects,
    /// Grows across walks; never reset, so it is a fixpoint, not a snapshot.
    slots: SlotEffects,
    slots_grew: bool,
    calls: BTreeSet<FnId>,
    diagnostics: Vec<Diagnostic>,
    /// Whether this walk erased a function value's effects to make its type
    /// fit. [verify_clauses] needs to know, and used to find out by searching
    /// the finished diagnostics for the code this walk pushes.
    erased: bool,
}

impl<'a> Walker<'a> {
    fn new(
        world: &'a World,
        module: &'a ast::Module,
        analysis: &'a EffectAnalysis,
        tables: &'a ModuleTables,
        slots: SlotEffects,
    ) -> Self {
        Walker {
            world,
            module,
            analysis,
            tables,
            scopes: Vec::new(),
            effects: FnEffects::default(),
            slots,
            slots_grew: false,
            calls: BTreeSet::new(),
            diagnostics: Vec::new(),
            erased: false,
        }
    }

    fn enter_fn(&mut self, id: FnId) {
        self.scopes.push(Scope {
            body: None,
            captures: Vec::new(),
            fn_id: Some(id),
        });
    }

    fn enter_test(&mut self) {
        self.scopes.push(Scope {
            body: None,
            captures: Vec::new(),
            fn_id: None,
        });
    }

    fn finish(self) -> Outcome {
        Outcome {
            effects: self.effects,
            slots: self.slots,
            slots_grew: self.slots_grew,
            calls: self.calls,
        }
    }

    fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    fn ast(&self) -> &'a ast::Module {
        self.module
    }

    // ---- effects of a function-valued expression ----

    /// What calling the value of `expr` would do, in the current scope.
    fn fn_value_effects(&mut self, expr: ExprId) -> FnEffects {
        match &self.ast().expr(expr).kind {
            ExprKind::Closure { body, .. } => self.closure_effects(expr, *body),
            ExprKind::Name(_) => self.name_effects(expr),
            _ if matches!(
                self.tables.expr_tys.get(&expr),
                Some(crate::check::types::Ty::Fn(..))
            ) =>
            {
                FnEffects {
                    unknown: true,
                    ..FnEffects::default()
                }
            }
            _ => FnEffects::default(),
        }
    }

    fn name_effects(&mut self, expr: ExprId) -> FnEffects {
        let Some(res) = self.tables.name_res.get(&expr).copied() else {
            return FnEffects::default();
        };
        match res {
            NameRes::Fn(id) => {
                // Naming a function is depending on it, whether or not this
                // body calls it: passing `leak` to `apply(g: fn())` means
                // whatever `leak` does happens here. Without recording the
                // dependency the fixpoint never wakes this body when `leak`'s
                // effects are discovered, and the effects vanish — which an
                // audit found laundering `fs.read` past `wzi capabilities`.
                self.calls.insert(id);
                let found = self.analysis.fns[id.0 as usize].clone();
                if !found.params.is_empty() || !found.cleanup_params.is_empty() {
                    let name = &self.world.fn_info(id).name;
                    self.diagnostics.push(Diagnostic::error(
                        "effect-polymorphic-value",
                        self.ast().expr(expr).span,
                        format!(
                            "`{name}` forwards parameter-dependent effects, so it cannot \
                             be used as a value — call it directly, or wrap it in a closure"
                        ),
                    ));
                }
                FnEffects {
                    ground: found.ground,
                    origins: found.origins,
                    params: BTreeSet::new(),
                    cleanup_params: BTreeSet::new(),
                    facets: found.facets,
                    unknown: found.unknown,
                }
            }
            NameRes::Builtin(id) => {
                let kind = self.world.builtin(id).kind;
                let found = self.primitive_summary(kind);
                if !found.cleanup_params.is_empty() {
                    let name = self.world.builtin(id).name;
                    self.diagnostics.push(Diagnostic::error(
                        "effect-polymorphic-value",
                        self.ast().expr(expr).span,
                        format!(
                            "`{name}` forwards parameter-dependent cleanup effects, so it cannot \
                             be used as a value — call it here, or wrap it in a closure"
                        ),
                    ));
                }
                found
            }
            NameRes::Local(slot) => self.slot_effects(self.scopes.len() - 1, slot),
            NameRes::Capture(index) => {
                let depth = self.scopes.len() - 1;
                match self.resolve_capture(depth, index) {
                    Some((scope, slot)) => {
                        let mut found = self.slot_effects(scope, slot);
                        found.origins = found
                            .origins
                            .into_iter()
                            .map(|origin| CaptureOrigin {
                                effect: origin.effect,
                                provenance: CaptureProvenance::Captured,
                            })
                            .collect();
                        found
                    }
                    None => FnEffects::default(),
                }
            }
            _ => FnEffects::default(),
        }
    }

    fn resolve_capture(&self, mut scope: usize, mut index: u32) -> Option<(usize, u32)> {
        loop {
            let source = *self.scopes.get(scope)?.captures.get(index as usize)?;
            if scope == 0 {
                return None;
            }
            match source {
                crate::check::CaptureSource::Local(slot) => return Some((scope - 1, slot)),
                crate::check::CaptureSource::Capture(outer) => {
                    scope -= 1;
                    index = outer;
                }
            }
        }
    }

    fn slot_effects(&self, scope: usize, slot: u32) -> FnEffects {
        if scope == 0
            && let Some(id) = self.scopes[0].fn_id
            && self.world.fn_info(id).effect_params.contains(&slot)
        {
            return FnEffects {
                ground: EffectSet::new(),
                origins: BTreeSet::new(),
                params: BTreeSet::from([slot]),
                cleanup_params: BTreeSet::new(),
                facets: BTreeSet::new(),
                unknown: false,
            };
        }
        self.slots
            .get(&(self.scopes[scope].body, slot))
            .cloned()
            .unwrap_or_default()
    }

    fn primitive(&self, kind: world::Builtin) -> EffectSet {
        let mut set = EffectSet::new();
        for path in world::builtin_effects(kind) {
            if let Some(id) = self.world.effects.lookup(path) {
                set.insert(id);
            }
        }
        set
    }

    fn primitive_summary(&self, kind: world::Builtin) -> FnEffects {
        let ground = self.primitive(kind);
        let origins = ground
            .iter()
            .map(|effect| CaptureOrigin {
                effect,
                provenance: CaptureProvenance::Ambient,
            })
            .collect();
        let behavior = world::builtin_behavior(kind);
        let mut facets = BTreeSet::new();
        if behavior.state {
            facets.insert(BehaviorFacet::State);
        }
        if behavior.suspend {
            facets.insert(BehaviorFacet::Suspend);
        }
        if behavior.nondeterministic {
            facets.insert(BehaviorFacet::Nondeterministic);
        }
        if behavior.terminate {
            facets.insert(BehaviorFacet::Terminate);
        }
        if behavior.nonportable {
            facets.insert(BehaviorFacet::Nonportable);
        }
        FnEffects {
            ground,
            origins,
            cleanup_params: world::builtin_cleanup_params(kind)
                .iter()
                .copied()
                .collect(),
            facets,
            ..FnEffects::default()
        }
    }

    /// Computes a closure's effects in a nested scope, without adding them to
    /// the enclosing function: creating a closure does nothing, calling it does.
    /// The implicit `close` calls a path leaving here makes.
    fn abandon(&mut self, at: Span) {
        let drops = self
            .tables
            .drops
            .get(&at)
            .into_iter()
            .chain(self.tables.unwind_drops.get(&at))
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        for drop in drops {
            self.absorb_cleanup(&drop.ty);
        }
    }

    fn absorb_cleanup(&mut self, ty: &crate::check::types::Ty) {
        self.effects
            .cleanup_params
            .extend(self.world.cleanup_params(ty));
        for close in self.world.cleanup_fns(ty) {
            self.calls.insert(close);
            let found = self.analysis.fns[close.0 as usize].clone();
            self.absorb_direct(&found);
        }
    }

    fn absorb_direct(&mut self, found: &FnEffects) {
        self.effects.ground.extend(&found.ground);
        self.effects.origins.extend(found.origins.iter().copied());
        self.effects.facets.extend(found.facets.iter().copied());
        self.effects.unknown |= found.unknown;
    }

    fn closure_effects(&mut self, expr: ExprId, body: ExprId) -> FnEffects {
        let captures = self
            .tables
            .closures
            .get(&expr)
            .map(|info| info.captures.clone())
            .unwrap_or_default();
        let outer = std::mem::take(&mut self.effects);
        self.scopes.push(Scope {
            body: Some(expr),
            captures,
            fn_id: None,
        });
        self.expr(body, Position::Value);
        self.scopes.pop();
        std::mem::replace(&mut self.effects, outer)
    }

    // ---- the walk ----

    fn expr(&mut self, expr: ExprId, position: Position) {
        let kind = self.ast().expr(expr).kind.clone();
        match &kind {
            ExprKind::Closure { body, .. } => {
                let found = self.closure_effects(expr, *body);
                self.place_fn_value(expr, position, found);
                self.abandon(self.ast().expr(expr).span);
                return;
            }
            ExprKind::Name(_) => {
                let found = self.name_effects(expr);
                self.place_fn_value(expr, position, found);
                self.abandon(self.ast().expr(expr).span);
                return;
            }
            _ => {}
        }

        match &kind {
            ExprKind::Call { callee, args, .. } => {
                self.call(expr, Some(*callee), args, None);
                self.place_structural_fn(expr, position);
            }
            ExprKind::MethodCall { base, args, .. } => {
                self.call(expr, None, args, Some(*base));
                self.place_structural_fn(expr, position);
            }
            ExprKind::Field { base, .. } => {
                self.expr(*base, Position::Value);
                self.place_structural_fn(expr, position);
            }
            ExprKind::Index { base, index } => {
                self.expr(*base, Position::Value);
                self.expr(*index, Position::Value);
                self.place_structural_fn(expr, position);
            }
            ExprKind::Range { start, end, .. } => {
                self.expr(*start, Position::Value);
                self.expr(*end, Position::Value);
            }
            ExprKind::Unary { operand, .. } => self.expr(*operand, Position::Value),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(*lhs, Position::Value);
                self.expr(*rhs, Position::Value);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.expr(*cond, Position::Value);
                self.expr(*then_branch, position);
                if let Some(other) = else_branch {
                    self.expr(*other, position);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(*scrutinee, Position::Value);
                for arm in arms {
                    if let Some(guard) = arm.guard {
                        self.expr(guard, Position::Value);
                    }
                    self.expr(arm.body, position);
                }
            }
            ExprKind::Block(block) => {
                for stmt in &block.stmts {
                    self.stmt(stmt);
                }
                if let Some(tail) = block.tail {
                    self.expr(tail, position);
                }
            }
            ExprKind::Hole | ExprKind::Missing => self.effects.unknown = true,
            ExprKind::Break | ExprKind::Continue => self.abandon(self.ast().expr(expr).span),
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(*value, Position::Value);
                }
                self.abandon(self.ast().expr(expr).span);
            }
            ExprKind::Try(inner) => {
                self.expr(*inner, position);
                // A failing `try` closes whatever it leaves behind, and a
                // `close` is a call like any other.
                self.abandon(self.ast().expr(expr).span);
            }

            // A spawned body runs, so whoever spawns it performs its effects.
            ExprKind::Spawn(thunk) => {
                let ExprKind::Closure { body, .. } = &self.ast().expr(*thunk).kind else {
                    unreachable!("a spawn thunk is a closure")
                };
                let found = self.closure_effects(*thunk, *body);
                self.effects.absorb(&found);
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if *deterministic {
                    let outer = std::mem::take(&mut self.effects);
                    self.expr(*body, Position::Value);
                    let found = std::mem::replace(&mut self.effects, outer);
                    self.check_deterministic_scope(expr, &found);
                    self.effects.absorb(&found);
                } else {
                    self.expr(*body, Position::Value);
                }
            }
            ExprKind::List(elems) | ExprKind::Tuple(elems) => {
                for &elem in elems {
                    self.expr(elem, Position::Value);
                }
            }
            ExprKind::MapLit(entries) => {
                for (key, value) in entries {
                    self.expr(*key, Position::Value);
                    self.expr(*value, Position::Value);
                }
            }
            ExprKind::Str(parts) => {
                for part in parts {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        self.expr(*expr, Position::Value);
                    }
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_)
            | ExprKind::Closure { .. } => {}
        }
        self.abandon(self.ast().expr(expr).span);
    }

    /// A function value has landed somewhere. Only three landing places may
    /// carry authority; everywhere else, a bare `fn` type means authority-free.
    fn place_fn_value(&mut self, expr: ExprId, position: Position, found: FnEffects) {
        if found.is_empty() {
            return;
        }
        match position {
            Position::PolyArg | Position::Callee => {
                self.effects.absorb(&found);
            }
            Position::Bind(scope, slot) => {
                let key = (self.scopes[scope].body, slot);
                self.slots_grew |= self.slots.entry(key).or_default().absorb(&found);
            }
            Position::Value => {
                if found.is_authority_free() {
                    return;
                }
                let clause = self.world.effects.render(&found.ground);
                let what = if clause.is_empty() {
                    "forwards a parameter's effects".to_string()
                } else {
                    format!("uses {clause}")
                };
                self.erased = true;
                self.diagnostics.push(Diagnostic::error(
                    "escaping-effectful-fn",
                    self.ast().expr(expr).span,
                    format!(
                        "this function value {what}, so it cannot be stored or returned — a bare \
                         `fn` type in data means authority-free, and effect rows in types arrive in v0.3"
                    ),
                ));
            }
        }
    }

    fn place_structural_fn(&mut self, expr: ExprId, position: Position) {
        if matches!(
            self.tables.expr_tys.get(&expr),
            Some(crate::check::types::Ty::Fn(..))
        ) {
            self.place_fn_value(
                expr,
                position,
                FnEffects {
                    unknown: true,
                    ..FnEffects::default()
                },
            );
        }
    }

    fn check_deterministic_scope(&mut self, expr: ExprId, found: &FnEffects) {
        let span = self.ast().expr(expr).span;
        if found.unknown {
            self.diagnostics.push(Diagnostic::error(
                "deterministic-unknown",
                span,
                "this deterministic scope reaches behavior the compiler cannot resolve",
            ));
        }
        if found.facets.contains(&BehaviorFacet::Terminate) {
            self.diagnostics.push(Diagnostic::error(
                "deterministic-termination",
                span,
                "a deterministic scope cannot terminate the process",
            ));
        }
        if found.facets.contains(&BehaviorFacet::Nondeterministic) {
            self.diagnostics.push(Diagnostic::error(
                "nondeterministic-scope",
                span,
                "this scope reaches nondeterministic behavior",
            ));
        }
        let forbidden: Vec<&str> = found
            .ground
            .iter()
            .map(|effect| self.world.effects.path(effect))
            .filter(|path| self.world.deterministically_forbidden(path))
            .collect();
        if !forbidden.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "deterministic-effect",
                span,
                format!(
                    "a deterministic scope cannot exercise {} authority",
                    forbidden.join(" or ")
                ),
            ));
        }
    }

    fn stmt(&mut self, stmt: &ast::Stmt) {
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                let slot = match self.tables.pat_res.get(target) {
                    Some(PatRes::Binding(slot)) => Some((self.scopes.len() - 1, *slot)),
                    _ => None,
                };
                match slot {
                    Some((scope, slot)) => self.expr(*value, Position::Bind(scope, slot)),
                    None => self.expr(*value, Position::Value),
                }
            }
            StmtKind::Assign { target, value, .. } => {
                let slot = match self.tables.name_res.get(target) {
                    Some(NameRes::Local(slot)) => Some((self.scopes.len() - 1, *slot)),
                    Some(NameRes::Capture(index)) => {
                        self.resolve_capture(self.scopes.len() - 1, *index)
                    }
                    _ => None,
                };
                match slot {
                    // A bare name on the left is a place, not a read: walking it
                    // as a value would call the binding an escaping function.
                    // A captured name writes the outer scope's slot.
                    Some((scope, slot)) => self.expr(*value, Position::Bind(scope, slot)),
                    None => {
                        self.expr(*target, Position::Value);
                        self.expr(*value, Position::Value)
                    }
                }
            }
            StmtKind::Expr(expr) => self.expr(*expr, Position::Value),
            StmtKind::Loop(loop_kind) => match loop_kind {
                ast::LoopKind::Iter { iterable, body, .. } => {
                    self.expr(*iterable, Position::Value);
                    self.expr(*body, Position::Value);
                }
                ast::LoopKind::While {
                    condition: cond,
                    body,
                } => {
                    self.expr(*cond, Position::Value);
                    self.expr(*body, Position::Value);
                }
                ast::LoopKind::Infinite { body } => self.expr(*body, Position::Value),
            },
            StmtKind::Assert { cond, message } => {
                self.expr(*cond, Position::Value);
                if let Some(message) = message {
                    self.expr(*message, Position::Value);
                }
            }
        }
        self.abandon(stmt.span);
    }

    /// A call: the callee's own effects, plus whatever flows in through its
    /// effect-polymorphic parameters.
    fn call(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
    ) {
        let resolved = self.tables.call_res.get(&expr).cloned();
        if resolved.is_none() {
            self.effects.unknown = true;
        }
        let poly: Vec<u32> = match &resolved {
            Some(res) => match res.target {
                CallTarget::Fn(id) => self.analysis.fns[id.0 as usize]
                    .params
                    .iter()
                    .copied()
                    .collect(),
                // No builtin takes a callback any more — the higher-order
                // library functions are Wizzy in the prelude — so no builtin
                // forwards anything.
                CallTarget::Builtin(_) => Vec::new(),
                _ => Vec::new(),
            },
            None => Vec::new(),
        };

        // `a.f(b)` is exactly `f(a, b)`, so a receiver feeding an
        // effect-polymorphic parameter is a polymorphic argument like any other.
        let receiver_is_poly = match &resolved {
            Some(res) => poly.iter().any(|p| {
                matches!(
                    res.args.get(*p as usize),
                    Some(crate::check::ArgSource::Receiver)
                )
            }),
            None => false,
        };

        // Argument sub-expressions run first, in source order.
        if let Some(base) = receiver {
            let position = if receiver_is_poly {
                Position::PolyArg
            } else {
                Position::Value
            };
            self.expr(base, position);
        }
        let poly_args: Vec<usize> = match &resolved {
            Some(res) => poly
                .iter()
                .filter_map(|p| match res.args.get(*p as usize) {
                    Some(crate::check::ArgSource::Given(index)) => Some(*index as usize),
                    _ => None,
                })
                .collect(),
            None => Vec::new(),
        };
        for (index, arg) in args.iter().enumerate() {
            let position = if poly_args.contains(&index) {
                Position::PolyArg
            } else {
                Position::Value
            };
            self.expr(arg.value, position);
        }

        // A polymorphic parameter filled by a default still contributes what it
        // does; the receiver already did, above.
        if let Some(res) = &resolved {
            for p in &poly {
                if let Some(crate::check::ArgSource::Default(default)) = res.args.get(*p as usize) {
                    let found = self.fn_value_effects(*default);
                    self.effects.absorb(&found);
                }
            }
        }

        match resolved.as_ref().map(|r| r.target) {
            Some(CallTarget::Fn(id)) => {
                self.calls.insert(id);
                let found = self.analysis.fns[id.0 as usize].clone();
                self.absorb_direct(&found);
                let actual = self
                    .tables
                    .call_type_args
                    .get(&expr)
                    .cloned()
                    .unwrap_or_default();
                for param in found.cleanup_params {
                    if let Some(ty) = actual.get(param as usize) {
                        self.absorb_cleanup(ty);
                    }
                }
            }
            Some(CallTarget::Builtin(id)) => {
                let kind = self.world.builtin(id).kind;
                let found = self.primitive_summary(kind);
                self.absorb_direct(&found);
                let actual = self
                    .tables
                    .call_type_args
                    .get(&expr)
                    .cloned()
                    .unwrap_or_default();
                for param in found.cleanup_params {
                    if let Some(ty) = actual.get(param as usize) {
                        self.absorb_cleanup(ty);
                    }
                }
            }
            Some(CallTarget::Value) | None => {
                if let Some(callee) = callee {
                    self.expr(callee, Position::Callee);
                } else {
                    self.effects.unknown = true;
                }
            }
            _ => {}
        }
        if !matches!(
            resolved.as_ref().map(|r| r.target),
            Some(CallTarget::Value) | None
        ) && let Some(callee) = callee
        {
            // A resolved callee is a path, not a value; walk it for nested calls
            // without treating the name itself as an escaping function value.
            if let ExprKind::Field { base, .. } = &self.ast().expr(callee).kind {
                self.expr(*base, Position::Value);
            }
        }
    }
}
