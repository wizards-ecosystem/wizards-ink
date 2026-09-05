use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty};
use crate::check::world::{self, World};
use crate::check::{
    ArgSource, CallTarget, CaptureSource, IndexKind, ModuleTables, NameRes, PatRes,
};
use crate::diagnostics::{Diagnostic, Label};
use crate::span::Span;

mod builtins;
mod callables;
mod calls;
mod capture_values;
mod cleanup;
mod driver;
mod expressions;
mod maps;
mod shapes;
mod statements;
mod structure;
use structure::{bind_type_args, ty_mentions_any_param};

#[cfg(test)]
mod tests;

pub fn check(
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
    effects: &crate::check::effect_check::EffectAnalysis,
) {
    let mut checker = Checker {
        world,
        modules,
        tables,
        effects,
        channel_shapes: ChannelShapes::solve(world),
        reaches_scope: deterministic_reach(world, modules, tables),
        diagnostics: Vec::new(),
    };
    checker.scan();
    for (module, diagnostic) in checker.diagnostics {
        tables[module.0 as usize - world::STD_MODULES]
            .diagnostics
            .push(diagnostic);
    }
}

/// Which functions can reach a `scope deterministic`, directly or through the
/// named calls they make. A call handing such a function an aliased channel
/// would invalidate the per-parameter identities its scopes were checked with.
fn deterministic_reach(
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &[ModuleTables],
) -> Vec<bool> {
    let mut reaches = vec![false; world.fns.len()];
    let mut callees: Vec<Vec<FnId>> = vec![Vec::new(); world.fns.len()];
    for (index, info) in world.fns.iter().enumerate() {
        let ast = modules[info.module.0 as usize - world::STD_MODULES].1;
        let found = &tables[info.module.0 as usize - world::STD_MODULES];
        let mut exprs = Vec::new();
        collect_exprs_deep(ast, info.body, &mut exprs);
        for expr in exprs {
            match &ast.expr(expr).kind {
                ExprKind::Scope {
                    deterministic: true,
                    ..
                } => reaches[index] = true,
                ExprKind::Call { .. } | ExprKind::MethodCall { .. } => {
                    if let Some(call) = found.call_res.get(&expr)
                        && let CallTarget::Fn(id) = call.target
                    {
                        callees[index].push(id);
                    }
                }
                _ => {}
            }
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for caller in 0..reaches.len() {
            if reaches[caller] {
                continue;
            }
            if callees[caller]
                .iter()
                .any(|callee| reaches[callee.0 as usize])
            {
                reaches[caller] = true;
                changed = true;
            }
        }
    }
    reaches
}

fn collect_exprs_deep(ast: &ast::Module, root: ExprId, found: &mut Vec<ExprId>) {
    let mut work = vec![root];
    while let Some(expr) = work.pop() {
        found.push(expr);
        match ast.expr(expr).kind.clone() {
            ExprKind::Closure { body, .. } => work.push(body),
            ExprKind::Block(block) => {
                for stmt in block.stmts {
                    match stmt.kind {
                        ast::StmtKind::Let { value, .. } | ast::StmtKind::Assign { value, .. } => {
                            work.push(value);
                        }
                        ast::StmtKind::Expr(expr) => work.push(expr),
                        ast::StmtKind::Loop(loop_) => match loop_ {
                            ast::LoopKind::Iter { iterable, body, .. } => {
                                work.push(iterable);
                                work.push(body);
                            }
                            ast::LoopKind::While {
                                condition: cond,
                                body,
                            } => {
                                work.push(cond);
                                work.push(body);
                            }
                            ast::LoopKind::Infinite { body } => work.push(body),
                        },
                        ast::StmtKind::Assert { cond, message } => {
                            work.push(cond);
                            work.extend(message);
                        }
                    }
                }
                work.extend(block.tail);
            }
            ExprKind::Str(parts) => {
                for part in parts {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        work.push(expr);
                    }
                }
            }
            ExprKind::Field { base, .. }
            | ExprKind::Unary { operand: base, .. }
            | ExprKind::Try(base)
            | ExprKind::Spawn(base)
            | ExprKind::Scope { body: base, .. } => work.push(base),
            ExprKind::Return(value) => work.extend(value),
            ExprKind::MethodCall { base, args, .. } => {
                work.push(base);
                work.extend(args.into_iter().map(|arg| arg.value));
            }
            ExprKind::Call { callee, args, .. } => {
                work.push(callee);
                work.extend(args.into_iter().map(|arg| arg.value));
            }
            ExprKind::Index { base, index } => {
                work.push(base);
                work.push(index);
            }
            ExprKind::Range { start, end, .. }
            | ExprKind::Binary {
                lhs: start,
                rhs: end,
                ..
            } => {
                work.push(start);
                work.push(end);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                work.push(cond);
                work.push(then_branch);
                work.extend(else_branch);
            }
            ExprKind::Match { scrutinee, arms } => {
                work.push(scrutinee);
                for arm in arms {
                    work.extend(arm.guard);
                    work.push(arm.body);
                }
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => work.extend(items),
            ExprKind::MapLit(entries) => {
                for (key, value) in entries {
                    work.push(key);
                    work.push(value);
                }
            }
            ExprKind::Missing
            | ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
struct Site {
    module: u32,
    start: u32,
    end: u32,
}

impl Site {
    fn new(module: ModuleId, span: Span) -> Self {
        Self {
            module: module.0,
            start: span.start,
            end: span.end,
        }
    }

    fn span(self) -> Span {
        Span::new(self.start, self.end)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Owner {
    Scope(Site),
    Spawn(Site),
    /// A spawn site inside a loop: one site, a fresh task every turn.
    SpawnMany {
        site: Site,
        of: Site,
    },
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum ChannelId {
    Created { site: Site, context: Vec<Site> },
    External { site: Site, path: Vec<Projection> },
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum IndexKey {
    Any,
    Int(i64),
    Bool(bool),
    Str(String),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Projection {
    Field(u32),
    Variant(u32),
    Element(IndexKey),
    MapKey(IndexKey),
    TaskResult,
}

#[derive(Clone, Copy)]
enum EnvPlace {
    Local(u32),
    Capture(u32),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct ChannelValue {
    known: BTreeMap<Vec<Projection>, BTreeSet<ChannelId>>,
    unknown: BTreeSet<Vec<Projection>>,
}

impl ChannelValue {
    fn created(site: Site, context: &[Site]) -> Self {
        Self {
            known: BTreeMap::from([(
                Vec::new(),
                BTreeSet::from([ChannelId::Created {
                    site,
                    context: context.to_vec(),
                }]),
            )]),
            unknown: BTreeSet::new(),
        }
    }

    fn unknown() -> Self {
        Self {
            known: BTreeMap::new(),
            unknown: BTreeSet::from([Vec::new()]),
        }
    }

    fn merge(&mut self, other: &Self) {
        for (path, ids) in &other.known {
            self.known
                .entry(path.clone())
                .or_default()
                .extend(ids.iter().cloned());
        }
        self.unknown.extend(other.unknown.iter().cloned());
    }

    fn insert_known(&mut self, path: Vec<Projection>, id: ChannelId) {
        self.known.entry(path).or_default().insert(id);
    }

    fn insert_unknown(&mut self, path: Vec<Projection>) {
        self.unknown.insert(path);
    }

    fn prefixed(mut self, projection: Projection) -> Self {
        self.known = self
            .known
            .into_iter()
            .map(|(mut path, ids)| {
                path.insert(0, projection.clone());
                (path, ids)
            })
            .collect();
        self.unknown = self
            .unknown
            .into_iter()
            .map(|mut path| {
                path.insert(0, projection.clone());
                path
            })
            .collect();
        self
    }

    fn projected(&self, projection: &Projection) -> Self {
        let mut value = Self::default();
        for (path, ids) in &self.known {
            if path
                .first()
                .is_some_and(|candidate| projections_overlap(candidate, projection))
            {
                value
                    .known
                    .entry(path[1..].to_vec())
                    .or_default()
                    .extend(ids.iter().cloned());
            }
        }
        for path in &self.unknown {
            if path.is_empty() {
                value.unknown.insert(Vec::new());
            } else if path
                .first()
                .is_some_and(|candidate| projections_overlap(candidate, projection))
            {
                value.unknown.insert(path[1..].to_vec());
            }
        }
        value
    }

    fn projected_path(&self, path: &[Projection]) -> Self {
        path.iter().fold(self.clone(), |value, projection| {
            value.projected(projection)
        })
    }

    fn direct(&self) -> (Option<&BTreeSet<ChannelId>>, bool) {
        (
            self.known.get(&Vec::new()),
            self.unknown.contains(&Vec::new()),
        )
    }

    fn replace(&mut self, path: &[Projection], value: Self) {
        if path.iter().all(projection_is_precise) {
            self.known
                .retain(|candidate, _| !candidate.starts_with(path));
            self.unknown
                .retain(|candidate| !candidate.starts_with(path));
        }
        let value = path.iter().rev().fold(value, |value, projection| {
            value.prefixed(projection.clone())
        });
        self.merge(&value);
    }
}

/// Whether a channel is allocated afresh on every turn of the loop a plural
/// spawn belongs to. Allocation through a helper anchors at the call site.
fn loop_fresh(channel: &ChannelId, of: Site) -> bool {
    let ChannelId::Created { site, context } = channel else {
        return false;
    };
    let anchor = context.first().copied().unwrap_or(*site);
    anchor.module == of.module && of.start <= anchor.start && anchor.end <= of.end
}

fn projections_overlap(left: &Projection, right: &Projection) -> bool {
    match (left, right) {
        (Projection::Field(left), Projection::Field(right)) => left == right,
        (Projection::Variant(left), Projection::Variant(right)) => left == right,
        (Projection::Element(left), Projection::Element(right))
        | (Projection::MapKey(left), Projection::MapKey(right)) => index_keys_overlap(left, right),
        (Projection::TaskResult, Projection::TaskResult) => true,
        _ => false,
    }
}

fn index_keys_overlap(left: &IndexKey, right: &IndexKey) -> bool {
    matches!(left, IndexKey::Any) || matches!(right, IndexKey::Any) || left == right
}

fn projection_is_precise(projection: &Projection) -> bool {
    !matches!(
        projection,
        Projection::Element(IndexKey::Any) | Projection::MapKey(IndexKey::Any)
    )
}

#[derive(Clone, Default, PartialEq, Eq)]
struct ChannelFormula {
    always: bool,
    params: BTreeSet<u32>,
}

impl ChannelFormula {
    fn merge(&mut self, other: Self) {
        self.always |= other.always;
        self.params.extend(other.params);
    }
}

struct ChannelShapes {
    structs: Vec<ChannelFormula>,
    enums: Vec<ChannelFormula>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CleanupNominal {
    Struct(u32),
    Enum(u32),
}

struct CleanupLeaf {
    close: FnId,
    path: Vec<Projection>,
    ty: Ty,
    imprecise: bool,
}

impl ChannelShapes {
    fn solve(world: &World) -> Self {
        let mut shapes = Self {
            structs: vec![ChannelFormula::default(); world.structs.len()],
            enums: vec![ChannelFormula::default(); world.enums.len()],
        };
        loop {
            let mut changed = false;
            for (index, info) in world.structs.iter().enumerate() {
                let next =
                    info.fields
                        .iter()
                        .fold(ChannelFormula::default(), |mut found, (_, ty)| {
                            found.merge(shapes.of(ty));
                            found
                        });
                if shapes.structs[index] != next {
                    shapes.structs[index] = next;
                    changed = true;
                }
            }
            for (index, info) in world.enums.iter().enumerate() {
                let next = info.variants.iter().flat_map(|(_, fields)| fields).fold(
                    ChannelFormula::default(),
                    |mut found, ty| {
                        found.merge(shapes.of(ty));
                        found
                    },
                );
                if shapes.enums[index] != next {
                    shapes.enums[index] = next;
                    changed = true;
                }
            }
            if !changed {
                return shapes;
            }
        }
    }

    fn may_hold(&self, ty: &Ty) -> bool {
        let formula = self.of(ty);
        formula.always || !formula.params.is_empty()
    }
}

#[derive(Clone, Default)]
struct Env {
    locals: HashMap<u32, ChannelValue>,
    captures: Vec<ChannelValue>,
    callables: HashMap<u32, CallableValue>,
    capture_callables: Vec<CallableValue>,
    /// The suspension count when each slot came alive.
    born: HashMap<u32, u64>,
}

impl Env {
    fn merge(&mut self, other: &Self) {
        for (slot, value) in &other.locals {
            self.locals.entry(*slot).or_default().merge(value);
        }
        for (slot, tick) in &other.born {
            self.born.entry(*slot).or_insert(*tick);
        }
        if self.captures.len() < other.captures.len() {
            self.captures
                .resize(other.captures.len(), ChannelValue::default());
        }
        for (here, there) in self.captures.iter_mut().zip(&other.captures) {
            here.merge(there);
        }
        for (slot, value) in &other.callables {
            self.callables.entry(*slot).or_default().merge(value);
        }
        if self.capture_callables.len() < other.capture_callables.len() {
            self.capture_callables
                .resize(other.capture_callables.len(), CallableValue::default());
        }
        for (here, there) in self
            .capture_callables
            .iter_mut()
            .zip(&other.capture_callables)
        {
            here.merge(there);
        }
    }
}

#[derive(Clone)]
enum Callable {
    Named(FnId),
    Builtin(crate::check::types::BuiltinId),
    Closure {
        module: ModuleId,
        expr: ExprId,
        captures: Vec<ChannelValue>,
        capture_callables: Vec<CallableValue>,
    },
}

#[derive(Default)]
struct CallableValue {
    targets: Vec<Callable>,
    unknown: bool,
}

impl CallableValue {
    fn merge(&mut self, other: &Self) {
        self.targets.extend(other.targets.iter().cloned());
        self.unknown |= other.unknown;
    }
}

#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct ChannelRoles {
    sends: BTreeMap<Owner, Site>,
    receives: BTreeMap<Owner, Site>,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct ScopeFacts {
    module: ModuleId,
    scope: Site,
    drivers: BTreeMap<Owner, Site>,
    channels: BTreeMap<ChannelId, ChannelRoles>,
    unknown_channels: BTreeSet<Site>,
    unknown_calls: BTreeSet<Site>,
    unknown_cleanups: BTreeSet<Site>,
}

impl ScopeFacts {
    fn new(module: ModuleId, span: Span) -> Self {
        Self {
            module,
            scope: Site::new(module, span),
            drivers: BTreeMap::new(),
            channels: BTreeMap::new(),
            unknown_channels: BTreeSet::new(),
            unknown_calls: BTreeSet::new(),
            unknown_cleanups: BTreeSet::new(),
        }
    }

    fn driver(&mut self, owner: Owner, operation: Site) {
        self.drivers.entry(owner).or_insert(operation);
    }

    fn channel(&mut self, value: &ChannelValue, owner: Owner, operation: Site, send: bool) {
        let (ids, unknown) = value.direct();
        if unknown || ids.is_none_or(BTreeSet::is_empty) {
            self.unknown_channels.insert(operation);
        }
        for id in ids.into_iter().flatten() {
            let roles = self.channels.entry(id.clone()).or_default();
            let owners = if send {
                &mut roles.sends
            } else {
                &mut roles.receives
            };
            owners.entry(owner).or_insert(operation);
        }
    }
}

struct WalkState {
    facts: Option<ScopeFacts>,
    discover_scopes: bool,
    active_calls: HashSet<FnId>,
    call_context: Vec<Site>,
    returns: Vec<ChannelValue>,
    type_args: Vec<Vec<Ty>>,
    /// The loops the walk is currently inside, innermost last. A spawn in a
    /// loop is a fresh task every turn, so its owner is plural.
    loops: Vec<Site>,
    /// Counts the operations cancellation could be delivered at. A value whose
    /// life never crosses one can only be cleaned by a panic, which the
    /// deterministic contract carves out.
    suspensions: u64,
}

impl WalkState {
    fn scan(type_args: Vec<Ty>) -> Self {
        Self {
            facts: None,
            discover_scopes: true,
            active_calls: HashSet::new(),
            call_context: Vec::new(),
            returns: Vec::new(),
            type_args: vec![type_args],
            loops: Vec::new(),
            suspensions: 0,
        }
    }

    fn scope(facts: ScopeFacts, type_args: Vec<Ty>) -> Self {
        Self {
            facts: Some(facts),
            discover_scopes: false,
            active_calls: HashSet::new(),
            call_context: Vec::new(),
            returns: Vec::new(),
            type_args: vec![type_args],
            loops: Vec::new(),
            suspensions: 0,
        }
    }
}

struct Checker<'a> {
    world: &'a World,
    modules: &'a [(String, &'a ast::Module)],
    tables: &'a [ModuleTables],
    effects: &'a crate::check::effect_check::EffectAnalysis,
    channel_shapes: ChannelShapes,
    reaches_scope: Vec<bool>,
    diagnostics: Vec<(ModuleId, Diagnostic)>,
}

impl Checker<'_> {
    fn ast(&self, module: ModuleId) -> &ast::Module {
        self.modules[module.0 as usize - world::STD_MODULES].1
    }

    fn tables(&self, module: ModuleId) -> &ModuleTables {
        &self.tables[module.0 as usize - world::STD_MODULES]
    }

    fn scan(&mut self) {
        for index in 0..self.world.fns.len() {
            let id = FnId(index as u32);
            let info = self.world.fn_info(id);
            let mut env = Env::default();
            for param in &info.params {
                let site = Site::new(info.module, self.ast(info.module).pat(param.pattern).span);
                let value = self.external_value(&param.ty, site);
                self.bind_pattern(info.module, param.pattern, value, &mut env, 0);
            }
            let type_args = (0..info.generics).map(Ty::Param).collect();
            let mut state = WalkState::scan(type_args);
            self.walk_expr(
                info.module,
                info.body,
                &mut env,
                Owner::Scope(Site::new(info.module, info.span)),
                &mut state,
            );
        }
        for info in &self.world.tests {
            let mut env = Env::default();
            let mut state = WalkState::scan(Vec::new());
            self.walk_expr(
                info.module,
                info.body,
                &mut env,
                Owner::Scope(Site::new(info.module, info.span)),
                &mut state,
            );
        }
    }

    fn report(&mut self, facts: ScopeFacts) {
        if let Some((owner, op)) = facts
            .drivers
            .iter()
            .find(|(owner, _)| matches!(owner, Owner::SpawnMany { .. }))
        {
            let mut diagnostic = Diagnostic::error(
                "nondeterministic-driver",
                facts.scope.span(),
                format!(
                    "runtime-driver operations belong to {}, one task per turn",
                    self.owner_name(*owner)
                ),
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                *op,
                "each turn's task crosses the runtime driver here",
            );
            self.diagnostics.push((facts.module, diagnostic));
        } else if facts.drivers.len() > 1 {
            let mut owners = facts.drivers.iter();
            let (first_owner, first_op) = owners.next().expect("two owners");
            let (second_owner, second_op) = owners.next().expect("two owners");
            let mut diagnostic = Diagnostic::error(
                "nondeterministic-driver",
                facts.scope.span(),
                format!(
                    "runtime-driver operations belong to both {} and {}",
                    self.owner_name(*first_owner),
                    self.owner_name(*second_owner)
                ),
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                *first_op,
                "the first task owner crosses the runtime driver here",
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                *second_op,
                "the second task owner crosses the runtime driver here",
            );
            self.diagnostics.push((facts.module, diagnostic));
        }

        for (channel, roles) in &facts.channels {
            self.report_channel_role(&facts, channel, &roles.sends, "send or close");
            self.report_channel_role(&facts, channel, &roles.receives, "receive");
        }

        if let Some(site) = facts.unknown_channels.first().copied() {
            let mut diagnostic = Diagnostic::error(
                "deterministic-channel-unknown",
                facts.scope.span(),
                "the checker cannot prove which channel identity this operation uses",
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                site,
                "the channel identity becomes unknown here",
            );
            self.diagnostics.push((facts.module, diagnostic));
        }
        if let Some(site) = facts.unknown_calls.first().copied() {
            let mut diagnostic = Diagnostic::error(
                "deterministic-owner-unknown",
                facts.scope.span(),
                "a call through a structural function value hides its task ownership",
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                site,
                "the unknown call is here",
            );
            self.diagnostics.push((facts.module, diagnostic));
        }
        if let Some(site) = facts.unknown_cleanups.first().copied() {
            let mut diagnostic = Diagnostic::error(
                "deterministic-cleanup-unknown",
                facts.scope.span(),
                "the checker cannot resolve this generic value's implicit cleanup",
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                site,
                "the unresolved cleanup leaves this scope here",
            );
            self.diagnostics.push((facts.module, diagnostic));
        }
    }

    fn report_channel_role(
        &mut self,
        facts: &ScopeFacts,
        channel: &ChannelId,
        owners: &BTreeMap<Owner, Site>,
        role: &str,
    ) {
        // One spawn site in a loop is a fresh task every turn. That is one
        // owner only when the channel is equally fresh: allocated in the same
        // loop, so each turn's task pairs with each turn's channel.
        let plural = owners.iter().find(
            |(owner, _)| matches!(owner, Owner::SpawnMany { of, .. } if !loop_fresh(channel, *of)),
        );
        if let Some((owner, op)) = plural {
            let mut diagnostic = Diagnostic::error(
                "nondeterministic-channel",
                facts.scope.span(),
                format!(
                    "{} has {role} operations from {}, one task per turn",
                    self.channel_name(channel),
                    self.owner_name(*owner)
                ),
            );
            self.same_module_label(
                &mut diagnostic,
                facts.module,
                *op,
                format!("each turn's task performs the {role} here"),
            );
            self.diagnostics.push((facts.module, diagnostic));
            return;
        }
        if owners.len() < 2 {
            return;
        }
        let mut found = owners.iter();
        let (first_owner, first_op) = found.next().expect("two owners");
        let (second_owner, second_op) = found.next().expect("two owners");
        let mut diagnostic = Diagnostic::error(
            "nondeterministic-channel",
            facts.scope.span(),
            format!(
                "{} has two {role} task owners: {} and {}",
                self.channel_name(channel),
                self.owner_name(*first_owner),
                self.owner_name(*second_owner)
            ),
        );
        self.same_module_label(
            &mut diagnostic,
            facts.module,
            *first_op,
            format!("the first {role} owner operates here"),
        );
        self.same_module_label(
            &mut diagnostic,
            facts.module,
            *second_op,
            format!("the second {role} owner operates here"),
        );
        self.diagnostics.push((facts.module, diagnostic));
    }

    /// A function's deterministic scopes were checked with one identity per
    /// channel path in its parameters; a call must honour that distinctness.
    fn check_channel_aliasing(
        &mut self,
        module: ModuleId,
        call: ExprId,
        callee: FnId,
        actuals: &[ChannelValue],
    ) {
        let mut owners: BTreeMap<ChannelId, (usize, Vec<Projection>)> = BTreeMap::new();
        let mut aliased = false;
        for (index, actual) in actuals.iter().enumerate() {
            for (path, ids) in &actual.known {
                for id in ids {
                    match owners.get(id) {
                        None => {
                            owners.insert(id.clone(), (index, path.clone()));
                        }
                        Some((seen, at))
                            if *seen != index
                                || (!at.starts_with(path) && !path.starts_with(at)) =>
                        {
                            aliased = true;
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        if !aliased {
            return;
        }
        let span = self.ast(module).expr(call).span;
        self.diagnostics.push((
            module,
            Diagnostic::error(
                "deterministic-channel-aliased",
                span,
                format!(
                    "this call gives `{}` one channel identity through two of its parameter paths, \
                     and its deterministic scope needs them distinct",
                    self.world.fn_info(callee).name
                ),
            )
            .with_fixit(
                "pass distinct channels, or restructure so one parameter carries the channel",
                Vec::new(),
                crate::diagnostics::Applicability::MaybeIncorrect,
            ),
        ));
    }

    fn same_module_label(
        &self,
        diagnostic: &mut Diagnostic,
        module: ModuleId,
        site: Site,
        message: impl Into<String>,
    ) {
        if site.module == module.0 {
            diagnostic.labels.push(Label {
                span: site.span(),
                message: message.into(),
            });
        }
    }

    fn owner_name(&self, owner: Owner) -> String {
        match owner {
            Owner::Scope(_) => "the scope body".to_string(),
            Owner::Spawn(site) => format!("spawn `{}`", self.site_name(site)),
            Owner::SpawnMany { site, .. } => {
                format!("every loop turn's spawn `{}`", self.site_name(site))
            }
        }
    }

    fn channel_name(&self, channel: &ChannelId) -> String {
        match channel {
            ChannelId::Created { site, .. } => format!("channel `{}`", self.site_name(*site)),
            ChannelId::External { site, .. } => {
                format!("channel parameter `{}`", self.site_name(*site))
            }
        }
    }

    fn site_name(&self, site: Site) -> String {
        format!(
            "{}@{}",
            self.world.module(ModuleId(site.module)).name,
            site.start
        )
    }

    fn cleanup_type_args(&self, close: FnId, actual: &Ty) -> Vec<Ty> {
        let info = self.world.fn_info(close);
        let mut found = vec![None; info.generics as usize];
        if let Some(param) = info.params.first() {
            bind_type_args(&param.ty, actual, &mut found);
        }
        found
            .into_iter()
            .map(|ty| ty.unwrap_or(Ty::Error))
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_builtin_mutation(
        &self,
        module: ModuleId,
        kind: world::Builtin,
        call: &crate::check::CallRes,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        actuals: &[ChannelValue],
        env: &mut Env,
    ) {
        use world::Builtin as B;

        let Some(target) = call
            .args
            .first()
            .and_then(|source| self.arg_expr(*source, receiver, args))
        else {
            return;
        };
        let mut updated = actuals.first().cloned().unwrap_or_default();
        match kind {
            B::ListPush | B::DequePushFront | B::DequePushBack | B::SetAdd => {
                updated.merge(
                    &actuals
                        .get(1)
                        .cloned()
                        .unwrap_or_default()
                        .prefixed(Projection::Element(IndexKey::Any)),
                );
            }
            B::ListSwap => {
                let left = call
                    .args
                    .get(1)
                    .and_then(|source| self.arg_expr(*source, receiver, args))
                    .map(|expr| self.index_key(module, expr))
                    .unwrap_or(IndexKey::Any);
                let right = call
                    .args
                    .get(2)
                    .and_then(|source| self.arg_expr(*source, receiver, args))
                    .map(|expr| self.index_key(module, expr))
                    .unwrap_or(IndexKey::Any);
                let left_path = [Projection::Element(left.clone())];
                let right_path = [Projection::Element(right.clone())];
                let left_value = updated.projected(&left_path[0]);
                let right_value = updated.projected(&right_path[0]);
                updated.replace(&left_path, right_value);
                updated.replace(&right_path, left_value);
            }
            B::ListSort => {
                let all = updated
                    .projected(&Projection::Element(IndexKey::Any))
                    .prefixed(Projection::Element(IndexKey::Any));
                updated.merge(&all);
            }
            B::MapRemove => {
                let key = call
                    .args
                    .get(1)
                    .and_then(|source| self.arg_expr(*source, receiver, args))
                    .map(|expr| self.index_key(module, expr))
                    .unwrap_or(IndexKey::Any);
                updated.replace(&[Projection::Element(key)], ChannelValue::default());
            }
            _ => return,
        }
        self.assign_place(module, target, updated, env);
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_named_mutations(
        &self,
        module: ModuleId,
        id: FnId,
        call: &crate::check::CallRes,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        actuals: &[ChannelValue],
        env: &mut Env,
    ) {
        for (index, param) in self.world.fn_info(id).params.iter().enumerate() {
            if !param.inout {
                continue;
            }
            let Some(target) = call
                .args
                .get(index)
                .and_then(|source| self.arg_expr(*source, receiver, args))
            else {
                continue;
            };
            let value = actuals.get(index).cloned().unwrap_or_else(|| {
                if self.ty_may_hold_channel(&param.ty) {
                    ChannelValue::unknown()
                } else {
                    ChannelValue::default()
                }
            });
            self.assign_place(module, target, value, env);
        }
    }

    fn arg_expr(
        &self,
        source: ArgSource,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
    ) -> Option<ExprId> {
        match source {
            ArgSource::Receiver => receiver,
            ArgSource::Given(index) => args.get(index as usize).map(|arg| arg.value),
            ArgSource::Default(_) => None,
        }
    }

    fn name_value(&self, module: ModuleId, expr: ExprId, env: &Env) -> ChannelValue {
        match self.tables(module).name_res.get(&expr) {
            Some(NameRes::Local(slot)) => env
                .locals
                .get(slot)
                .cloned()
                .unwrap_or_else(|| self.channel_result_or_default(module, expr)),
            Some(NameRes::Capture(index)) => env
                .captures
                .get(*index as usize)
                .cloned()
                .unwrap_or_else(|| self.channel_result_or_default(module, expr)),
            _ => self.channel_result_or_default(module, expr),
        }
    }

    fn assign_place(
        &self,
        module: ModuleId,
        expr: ExprId,
        value: ChannelValue,
        env: &mut Env,
    ) -> bool {
        let Some((root, path)) = self.place(module, expr) else {
            return false;
        };
        let target = match root {
            EnvPlace::Local(slot) => env.locals.entry(slot).or_default(),
            EnvPlace::Capture(index) => {
                let Some(target) = env.captures.get_mut(index as usize) else {
                    return false;
                };
                target
            }
        };
        target.replace(&path, value);
        true
    }

    fn index_key(&self, module: ModuleId, expr: ExprId) -> IndexKey {
        match &self.ast(module).expr(expr).kind {
            ExprKind::Int(value) => IndexKey::Int(*value),
            ExprKind::Bool(value) => IndexKey::Bool(*value),
            ExprKind::Str(parts) if parts.len() == 1 => match &parts[0] {
                ast::StrPart::Text(value) => IndexKey::Str(value.clone()),
                ast::StrPart::Hole { .. } => IndexKey::Any,
            },
            _ => IndexKey::Any,
        }
    }

    fn option_variant(&self, name: &str) -> Projection {
        Projection::Variant(
            self.world
                .enum_info(self.world.option)
                .variant(name)
                .expect("prelude Option variant"),
        )
    }

    fn result_variant(&self, name: &str) -> Projection {
        Projection::Variant(
            self.world
                .enum_info(self.world.result)
                .variant(name)
                .expect("prelude Result variant"),
        )
    }

    fn wrap_option(&self, value: ChannelValue) -> ChannelValue {
        value
            .prefixed(Projection::Field(0))
            .prefixed(self.option_variant("Some"))
    }

    fn closure_env(&self, module: ModuleId, closure: ExprId, parent: &Env) -> Env {
        let sources = self
            .tables(module)
            .closures
            .get(&closure)
            .map(|info| info.captures.clone())
            .unwrap_or_default();
        let captures = sources
            .iter()
            .map(|source| match source {
                CaptureSource::Local(slot) => parent.locals.get(slot).cloned().unwrap_or_default(),
                CaptureSource::Capture(index) => parent
                    .captures
                    .get(*index as usize)
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();
        let capture_callables = sources
            .iter()
            .map(|source| match source {
                CaptureSource::Local(slot) => {
                    parent.callables.get(slot).cloned().unwrap_or_default()
                }
                CaptureSource::Capture(index) => parent
                    .capture_callables
                    .get(*index as usize)
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();
        Env {
            locals: HashMap::new(),
            captures,
            callables: HashMap::new(),
            capture_callables,
            born: HashMap::new(),
        }
    }

    fn callable_value(&self, module: ModuleId, expr: ExprId, env: &Env) -> CallableValue {
        if !self.expr_is_callable(module, expr) {
            return CallableValue::default();
        }
        match &self.ast(module).expr(expr).kind {
            ExprKind::Closure { .. } => {
                let closure_env = self.closure_env(module, expr, env);
                CallableValue {
                    targets: vec![Callable::Closure {
                        module,
                        expr,
                        captures: closure_env.captures,
                        capture_callables: closure_env.capture_callables,
                    }],
                    unknown: false,
                }
            }
            ExprKind::Name(_) => match self.tables(module).name_res.get(&expr) {
                Some(NameRes::Fn(id)) => CallableValue {
                    targets: vec![Callable::Named(*id)],
                    unknown: false,
                },
                Some(NameRes::Builtin(id)) => CallableValue {
                    targets: vec![Callable::Builtin(*id)],
                    unknown: false,
                },
                Some(NameRes::Local(slot)) => {
                    env.callables
                        .get(slot)
                        .cloned()
                        .unwrap_or_else(|| CallableValue {
                            targets: Vec::new(),
                            unknown: true,
                        })
                }
                Some(NameRes::Capture(index)) => env
                    .capture_callables
                    .get(*index as usize)
                    .cloned()
                    .unwrap_or_else(|| CallableValue {
                        targets: Vec::new(),
                        unknown: true,
                    }),
                _ => CallableValue {
                    targets: Vec::new(),
                    unknown: true,
                },
            },
            _ => CallableValue {
                targets: Vec::new(),
                unknown: true,
            },
        }
    }

    fn bind_callable_pattern(
        &self,
        module: ModuleId,
        pat: PatId,
        value: CallableValue,
        env: &mut Env,
    ) {
        if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat)
            && self.pattern_is_callable(module, pat)
        {
            env.callables.insert(*slot, value);
        }
    }

    fn expr_may_hold_channel(&self, module: ModuleId, expr: ExprId) -> bool {
        self.tables(module)
            .expr_tys
            .get(&expr)
            .is_some_and(|ty| self.ty_may_hold_channel(ty))
    }

    fn ty_may_hold_channel(&self, ty: &Ty) -> bool {
        self.channel_shapes.may_hold(ty)
    }

    fn expr_is_callable(&self, module: ModuleId, expr: ExprId) -> bool {
        matches!(self.tables(module).expr_tys.get(&expr), Some(Ty::Fn(..)))
    }

    fn pattern_is_callable(&self, module: ModuleId, pat: PatId) -> bool {
        matches!(self.tables(module).pat_tys.get(&pat), Some(Ty::Fn(..)))
    }

    fn channel_result_or_default(&self, module: ModuleId, expr: ExprId) -> ChannelValue {
        if self.expr_may_hold_channel(module, expr) {
            ChannelValue::unknown()
        } else {
            ChannelValue::default()
        }
    }
}
