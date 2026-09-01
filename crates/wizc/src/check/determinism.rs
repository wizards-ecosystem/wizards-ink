use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::check::types::{BuiltinId, FnId, ModuleId, Ty};
use crate::check::world::{self, World};
use crate::check::{
    ArgSource, CallTarget, CaptureSource, IndexKind, ModuleTables, NameRes, PatRes,
};
use crate::diagnostics::{Diagnostic, Label};
use crate::span::Span;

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
    fn always() -> Self {
        Self {
            always: true,
            params: BTreeSet::new(),
        }
    }

    fn param(index: u32) -> Self {
        Self {
            always: false,
            params: BTreeSet::from([index]),
        }
    }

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

struct NamedResult {
    value: ChannelValue,
    actuals: Vec<ChannelValue>,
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

    fn of(&self, ty: &Ty) -> ChannelFormula {
        match ty {
            Ty::Chan(_) | Ty::Var(_) | Ty::Error => ChannelFormula::always(),
            Ty::Param(index) => ChannelFormula::param(*index),
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner) => self.of(inner),
            Ty::Map(key, value) => {
                let mut found = self.of(key);
                found.merge(self.of(value));
                found
            }
            Ty::Tuple(parts) => parts
                .iter()
                .fold(ChannelFormula::default(), |mut found, ty| {
                    found.merge(self.of(ty));
                    found
                }),
            Ty::Struct(id, args) => self.expand(&self.structs[id.0 as usize], args),
            Ty::Enum(id, args) => self.expand(&self.enums[id.0 as usize], args),
            Ty::Fn(..) | Ty::Never | Ty::Int | Ty::Float | Ty::Bool | Ty::Str => {
                ChannelFormula::default()
            }
        }
    }

    fn expand(&self, formula: &ChannelFormula, args: &[Ty]) -> ChannelFormula {
        let mut found = ChannelFormula {
            always: formula.always,
            params: BTreeSet::new(),
        };
        for index in &formula.params {
            match args.get(*index as usize) {
                Some(ty) => found.merge(self.of(ty)),
                None => found.merge(ChannelFormula::always()),
            }
        }
        found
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

#[derive(Clone, Default)]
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
struct ChannelRoles {
    sends: BTreeMap<Owner, Site>,
    receives: BTreeMap<Owner, Site>,
}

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

    fn run_scope(
        &mut self,
        module: ModuleId,
        scope: ExprId,
        body: ExprId,
        env: &Env,
        type_args: Vec<Ty>,
    ) {
        let span = self.ast(module).expr(scope).span;
        let site = Site::new(module, span);
        let mut state = WalkState::scope(ScopeFacts::new(module, span), type_args);
        let mut env = env.clone();
        self.walk_expr(module, body, &mut env, Owner::Scope(site), &mut state);
        self.report(state.facts.expect("scope facts"));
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

    fn walk_expr(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: &mut Env,
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        let node = self.ast(module).expr(expr).clone();
        let value = match node.kind {
            ExprKind::Missing | ExprKind::Hole => ChannelValue::unknown(),
            ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => ChannelValue::default(),
            ExprKind::Return(value) => {
                let value = value
                    .map(|value| self.walk_expr(module, value, env, owner, state))
                    .unwrap_or_default();
                if let Some(found) = state.returns.last_mut() {
                    found.merge(&value);
                }
                value
            }
            ExprKind::Name(_) => self.name_value(module, expr, env),
            ExprKind::Str(parts) => {
                for part in parts {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        self.walk_expr(module, expr, env, owner, state);
                    }
                }
                ChannelValue::default()
            }
            ExprKind::Field { base, optional, .. } => {
                let base = self.walk_expr(module, base, env, owner, state);
                let field = self.tables(module).field_res.get(&expr).copied();
                match field {
                    Some(field) if optional => base
                        .projected(&self.option_variant("Some"))
                        .projected(&Projection::Field(0))
                        .projected(&Projection::Field(field))
                        .prefixed(Projection::Field(0))
                        .prefixed(self.option_variant("Some")),
                    Some(field) => base.projected(&Projection::Field(field)),
                    None => self.channel_result_or_default(module, expr),
                }
            }
            ExprKind::Index { base, index } => {
                let base = self.walk_expr(module, base, env, owner, state);
                self.walk_expr(module, index, env, owner, state);
                let element = Projection::Element(self.index_key(module, index));
                match self.tables(module).index_kind.get(&expr) {
                    Some(IndexKind::ListSlice) => base
                        .projected(&Projection::Element(IndexKey::Any))
                        .prefixed(Projection::Element(IndexKey::Any)),
                    Some(IndexKind::ListIndex | IndexKind::MapKey) => base.projected(&element),
                    None => self.channel_result_or_default(module, expr),
                }
            }
            ExprKind::Range { start, end, .. } => {
                self.walk_expr(module, start, env, owner, state);
                self.walk_expr(module, end, env, owner, state);
                ChannelValue::default()
            }
            ExprKind::Unary { operand, .. } => {
                self.walk_expr(module, operand, env, owner, state);
                ChannelValue::default()
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.walk_expr(module, lhs, env, owner, state);
                self.walk_expr(module, rhs, env, owner, state);
                ChannelValue::default()
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.walk_expr(module, cond, env, owner, state);
                let original = env.clone();
                let mut then_env = original.clone();
                let mut value = self.walk_expr(module, then_branch, &mut then_env, owner, state);
                let mut else_env = original;
                if let Some(other) = else_branch {
                    value.merge(&self.walk_expr(module, other, &mut else_env, owner, state));
                }
                then_env.merge(&else_env);
                *env = then_env;
                value
            }
            ExprKind::Match { scrutinee, arms } => {
                let scrutinee = self.walk_expr(module, scrutinee, env, owner, state);
                let original = env.clone();
                let mut merged = original.clone();
                let mut value = ChannelValue::default();
                for arm in arms {
                    let mut arm_env = original.clone();
                    self.bind_pattern(
                        module,
                        arm.pat,
                        scrutinee.clone(),
                        &mut arm_env,
                        state.suspensions,
                    );
                    if let Some(guard) = arm.guard {
                        self.walk_expr(module, guard, &mut arm_env, owner, state);
                    }
                    value.merge(&self.walk_expr(module, arm.body, &mut arm_env, owner, state));
                    merged.merge(&arm_env);
                }
                *env = merged;
                value
            }
            ExprKind::Block(block) => {
                for stmt in &block.stmts {
                    self.walk_stmt(module, stmt, env, owner, state);
                }
                block
                    .tail
                    .map(|tail| self.walk_expr(module, tail, env, owner, state))
                    .unwrap_or_default()
            }
            ExprKind::Closure { params, body, .. } => {
                if state.discover_scopes {
                    let mut closure_env = self.closure_env(module, expr, env);
                    for param in params {
                        let site = Site::new(module, self.ast(module).pat(param.pattern).span);
                        let value = match self.tables(module).pat_tys.get(&param.pattern) {
                            Some(ty) => self.external_value(ty, site),
                            _ => ChannelValue::default(),
                        };
                        self.bind_pattern(
                            module,
                            param.pattern,
                            value,
                            &mut closure_env,
                            state.suspensions,
                        );
                    }
                    state.returns.push(ChannelValue::default());
                    self.walk_expr(module, body, &mut closure_env, owner, state);
                    state.returns.pop().expect("closure return frame");
                }
                ChannelValue::default()
            }
            ExprKind::Try(inner) => {
                let value = self.walk_expr(module, inner, env, owner, state);
                let returned = value
                    .projected(&self.result_variant("Err"))
                    .projected(&Projection::Field(0))
                    .prefixed(Projection::Field(0))
                    .prefixed(self.result_variant("Err"));
                if let Some(found) = state.returns.last_mut() {
                    found.merge(&returned);
                }
                value
                    .projected(&self.result_variant("Ok"))
                    .projected(&Projection::Field(0))
            }
            ExprKind::Spawn(thunk) => {
                let ExprKind::Closure { body, .. } = self.ast(module).expr(thunk).kind else {
                    unreachable!("lowering wraps every spawn operand in a closure");
                };
                let site = Site::new(module, node.span);
                let spawn_owner = match state.loops.last() {
                    Some(of) => Owner::SpawnMany { site, of: *of },
                    None => Owner::Spawn(site),
                };
                let mut closure_env = self.closure_env(module, thunk, env);
                state.returns.push(ChannelValue::default());
                let mut value = self.walk_expr(module, body, &mut closure_env, spawn_owner, state);
                value.merge(&state.returns.pop().expect("spawn return frame"));
                value.prefixed(Projection::TaskResult)
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if deterministic && state.discover_scopes {
                    let type_args = state.type_args.last().cloned().unwrap_or_default();
                    self.run_scope(module, expr, body, env, type_args);
                }
                let value = self.walk_expr(module, body, env, owner, state);
                // Leaving a scope joins its tasks, which suspends.
                state.suspensions += 1;
                value
            }
            ExprKind::List(elems) => {
                let mut value = ChannelValue::default();
                for (index, elem) in elems.into_iter().enumerate() {
                    value.merge(
                        &self
                            .walk_expr(module, elem, env, owner, state)
                            .prefixed(Projection::Element(IndexKey::Int(index as i64))),
                    );
                }
                value
            }
            ExprKind::Tuple(elems) => {
                let mut value = ChannelValue::default();
                for (index, elem) in elems.into_iter().enumerate() {
                    value.merge(
                        &self
                            .walk_expr(module, elem, env, owner, state)
                            .prefixed(Projection::Field(index as u32)),
                    );
                }
                value
            }
            ExprKind::MapLit(entries) => {
                let mut found = ChannelValue::default();
                let mut values = Vec::with_capacity(entries.len());
                let type_args = state.type_args.last().cloned().unwrap_or_default();
                for (key, value) in entries {
                    let index = self.index_key(module, key);
                    found.merge(
                        &self
                            .walk_expr(module, key, env, owner, state)
                            .prefixed(Projection::MapKey(index.clone())),
                    );
                    let stored = self.walk_expr(module, value, env, owner, state);
                    if matches!(index, IndexKey::Any) {
                        found.merge(&stored.clone().prefixed(Projection::Element(index.clone())));
                    } else {
                        found.replace(&[Projection::Element(index.clone())], stored.clone());
                    }
                    let ty = self.tables(module).expr_tys.get(&value).cloned().map(|ty| {
                        if type_args.is_empty() {
                            ty
                        } else {
                            ty.instantiate(&type_args)
                        }
                    });
                    values.push((index, ty, stored));
                }
                let mut later = HashSet::new();
                let mut later_any = false;
                let mut has_later = false;
                for (index, ty, stored) in values.into_iter().rev() {
                    let displaced = match &index {
                        IndexKey::Any => has_later,
                        known => later_any || later.contains(known),
                    };
                    if displaced && let Some(ty) = &ty {
                        self.walk_value_cleanup(
                            Site::new(module, node.span),
                            ty,
                            &stored,
                            &[],
                            owner,
                            state,
                        );
                    }
                    has_later = true;
                    if matches!(index, IndexKey::Any) {
                        later_any = true;
                    } else {
                        later.insert(index);
                    }
                }
                found
            }
            ExprKind::Call { callee, args, .. } => self.walk_call(
                module,
                expr,
                Some(callee),
                None,
                &args,
                false,
                env,
                owner,
                state,
            ),
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => self.walk_call(
                module,
                expr,
                None,
                Some(base),
                &args,
                optional,
                env,
                owner,
                state,
            ),
        };
        self.walk_cleanup(module, node.span, env, owner, state);
        if let Some(slot) = self.tables(module).linear_temps.get(&expr) {
            env.locals.insert(*slot, value.clone());
            env.born.insert(*slot, state.suspensions);
        }
        value
    }

    fn walk_cleanup(
        &mut self,
        module: ModuleId,
        at: Span,
        env: &Env,
        owner: Owner,
        state: &mut WalkState,
    ) {
        let normal = self
            .tables(module)
            .drops
            .get(&at)
            .cloned()
            .unwrap_or_default();
        let mut seen: HashSet<u32> = normal.iter().map(|drop| drop.slot).collect();
        // Panic-only cleanup is outside the deterministic contract: cancellation
        // is delivered at suspension points, so only a value whose life crossed
        // one can be cleaned on a non-panicking path.
        let unwound: Vec<_> = self
            .tables(module)
            .unwind_drops
            .get(&at)
            .into_iter()
            .flatten()
            .filter(|drop| {
                seen.insert(drop.slot)
                    && env
                        .born
                        .get(&drop.slot)
                        .is_none_or(|born| state.suspensions > *born)
            })
            .cloned()
            .collect();
        for drop in normal.into_iter().chain(unwound) {
            let type_args = state
                .type_args
                .last()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let ty = if type_args.is_empty() {
                drop.ty.clone()
            } else {
                drop.ty.instantiate(type_args)
            };
            let stored = env.locals.get(&drop.slot).cloned().unwrap_or_else(|| {
                if self.ty_may_hold_channel(&ty) {
                    ChannelValue::unknown()
                } else {
                    ChannelValue::default()
                }
            });
            self.walk_value_cleanup(
                Site::new(module, at),
                &ty,
                &stored,
                &drop.moved,
                owner,
                state,
            );
        }
    }

    fn walk_value_cleanup(
        &mut self,
        site: Site,
        ty: &Ty,
        stored: &ChannelValue,
        moved: &[Vec<u32>],
        owner: Owner,
        state: &mut WalkState,
    ) {
        if !self.world.cleanup_params(ty).is_empty()
            && let Some(facts) = state.facts.as_mut()
        {
            facts.unknown_cleanups.insert(site);
        }
        for leaf in self.cleanup_leaves(ty, moved) {
            let actual = if leaf.imprecise {
                ChannelValue::unknown()
            } else {
                stored.projected_path(&leaf.path)
            };
            let close_type_args = if leaf.imprecise {
                vec![Ty::Error; self.world.fn_info(leaf.close).generics as usize]
            } else {
                self.cleanup_type_args(leaf.close, &leaf.ty)
            };
            self.walk_named(
                leaf.close,
                vec![actual],
                Vec::new(),
                close_type_args,
                site,
                owner,
                state,
            );
        }
    }

    fn cleanup_leaves(&self, ty: &Ty, moved: &[Vec<u32>]) -> Vec<CleanupLeaf> {
        let mut leaves = Vec::new();
        let mut active = HashSet::new();
        self.collect_cleanup_leaves(ty, moved, &mut Vec::new(), &mut active, &mut leaves);
        leaves
    }

    fn collect_cleanup_leaves(
        &self,
        ty: &Ty,
        moved: &[Vec<u32>],
        path: &mut Vec<Projection>,
        active: &mut HashSet<CleanupNominal>,
        leaves: &mut Vec<CleanupLeaf>,
    ) {
        if moved.iter().any(Vec::is_empty) {
            return;
        }
        match ty {
            Ty::Tuple(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    self.collect_cleanup_child(
                        part,
                        moved,
                        index as u32,
                        Projection::Field(index as u32),
                        path,
                        active,
                        leaves,
                    );
                }
            }
            Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                path.push(Projection::Element(IndexKey::Any));
                self.collect_cleanup_leaves(inner, &[], path, active, leaves);
                path.pop();
            }
            Ty::Map(key, value) => {
                path.push(Projection::MapKey(IndexKey::Any));
                self.collect_cleanup_leaves(key, &[], path, active, leaves);
                path.pop();
                path.push(Projection::Element(IndexKey::Any));
                self.collect_cleanup_leaves(value, &[], path, active, leaves);
                path.pop();
            }
            Ty::Struct(id, args) => {
                let info = self.world.struct_info(*id);
                if info.is_resource {
                    if let Some(close) = info.close {
                        leaves.push(CleanupLeaf {
                            close,
                            path: path.clone(),
                            ty: ty.clone(),
                            imprecise: false,
                        });
                    }
                    return;
                }
                let nominal = CleanupNominal::Struct(id.0);
                if !active.insert(nominal) {
                    self.collect_imprecise_cleanup(ty, path, leaves);
                    return;
                }
                for (index, (_, field)) in info.fields.iter().enumerate() {
                    self.collect_cleanup_child(
                        &field.instantiate(args),
                        moved,
                        index as u32,
                        Projection::Field(index as u32),
                        path,
                        active,
                        leaves,
                    );
                }
                active.remove(&nominal);
            }
            Ty::Enum(id, args) => {
                let nominal = CleanupNominal::Enum(id.0);
                if !active.insert(nominal) {
                    self.collect_imprecise_cleanup(ty, path, leaves);
                    return;
                }
                for (variant, (_, payload)) in self.world.enum_info(*id).variants.iter().enumerate()
                {
                    path.push(Projection::Variant(variant as u32));
                    for (index, field) in payload.iter().enumerate() {
                        self.collect_cleanup_child(
                            &field.instantiate(args),
                            moved,
                            index as u32,
                            Projection::Field(index as u32),
                            path,
                            active,
                            leaves,
                        );
                    }
                    path.pop();
                }
                active.remove(&nominal);
            }
            Ty::Param(_)
            | Ty::Var(_)
            | Ty::Error
            | Ty::Fn(..)
            | Ty::Task(_)
            | Ty::Chan(_)
            | Ty::Never
            | Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Str => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_cleanup_child(
        &self,
        ty: &Ty,
        moved: &[Vec<u32>],
        index: u32,
        projection: Projection,
        path: &mut Vec<Projection>,
        active: &mut HashSet<CleanupNominal>,
        leaves: &mut Vec<CleanupLeaf>,
    ) {
        if moved.iter().any(|moved| moved.as_slice() == [index]) {
            return;
        }
        let below = moved
            .iter()
            .filter(|moved| moved.first() == Some(&index) && moved.len() > 1)
            .map(|moved| moved[1..].to_vec())
            .collect::<Vec<_>>();
        path.push(projection);
        self.collect_cleanup_leaves(ty, &below, path, active, leaves);
        path.pop();
    }

    fn collect_imprecise_cleanup(
        &self,
        ty: &Ty,
        path: &[Projection],
        leaves: &mut Vec<CleanupLeaf>,
    ) {
        for close in self.world.cleanup_fns(ty) {
            leaves.push(CleanupLeaf {
                close,
                path: path.to_vec(),
                ty: Ty::Error,
                imprecise: true,
            });
        }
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

    fn walk_stmt(
        &mut self,
        module: ModuleId,
        stmt: &ast::Stmt,
        env: &mut Env,
        owner: Owner,
        state: &mut WalkState,
    ) {
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                let value_expr = *value;
                let value = self.walk_expr(module, value_expr, env, owner, state);
                let callable = self.callable_value(module, value_expr, env);
                self.bind_pattern(module, *target, value, env, state.suspensions);
                self.bind_callable_pattern(module, *target, callable, env);
            }
            StmtKind::Assign { target, value, .. } => {
                let value_expr = *value;
                let value = self.walk_expr(module, value_expr, env, owner, state);
                let callable = self.callable_value(module, value_expr, env);
                match self.tables(module).name_res.get(target) {
                    Some(NameRes::Local(slot)) => {
                        env.locals.insert(*slot, value);
                        if self.expr_is_callable(module, *target) {
                            env.callables.insert(*slot, callable);
                        }
                    }
                    Some(NameRes::Capture(index)) => {
                        if let Some(capture) = env.captures.get_mut(*index as usize) {
                            *capture = value;
                        }
                        if self.expr_is_callable(module, *target)
                            && let Some(capture) = env.capture_callables.get_mut(*index as usize)
                        {
                            *capture = callable;
                        }
                    }
                    _ => {
                        if self.assign_place(module, *target, value, env) {
                            self.walk_place_inputs(module, *target, env, owner, state);
                        } else {
                            self.walk_expr(module, *target, env, owner, state);
                        }
                    }
                }
            }
            StmtKind::Expr(expr) => {
                self.walk_expr(module, *expr, env, owner, state);
            }
            StmtKind::Loop(loop_kind) => {
                state.loops.push(Site::new(module, stmt.span));
                match loop_kind {
                    ast::LoopKind::Iter {
                        inout,
                        pat,
                        iterable,
                        body,
                    } => {
                        let iterable_value = self.walk_expr(module, *iterable, env, owner, state);
                        let before = env.clone();
                        let mut inside = before.clone();
                        self.bind_pattern(
                            module,
                            *pat,
                            iterable_value.projected(&Projection::Element(IndexKey::Any)),
                            &mut inside,
                            state.suspensions,
                        );
                        self.walk_expr(module, *body, &mut inside, owner, state);
                        if *inout {
                            let Some(PatRes::Binding(binder)) =
                                self.tables(module).pat_res.get(pat)
                            else {
                                unreachable!(
                                    "a mutating iteration binder survived checking without one slot"
                                )
                            };
                            let value = inside.locals.get(binder).cloned().unwrap_or_default();
                            let mut updated = iterable_value;
                            updated.replace(&[Projection::Element(IndexKey::Any)], value);
                            let assigned =
                                self.assign_place(module, *iterable, updated, &mut inside);
                            debug_assert!(assigned, "mutating iteration has a checked place");
                        }
                        inside.merge(&before);
                        *env = inside;
                    }
                    ast::LoopKind::While {
                        condition: cond,
                        body,
                    } => {
                        self.walk_expr(module, *cond, env, owner, state);
                        let before = env.clone();
                        let mut inside = before.clone();
                        self.walk_expr(module, *body, &mut inside, owner, state);
                        inside.merge(&before);
                        *env = inside;
                    }
                    ast::LoopKind::Infinite { body } => {
                        self.walk_expr(module, *body, env, owner, state);
                    }
                }
                state.loops.pop();
            }
            StmtKind::Assert { cond, message } => {
                self.walk_expr(module, *cond, env, owner, state);
                if let Some(message) = message {
                    self.walk_expr(module, *message, env, owner, state);
                }
            }
        }
        self.walk_cleanup(module, stmt.span, env, owner, state);
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_call(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        callee: Option<ExprId>,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        optional: bool,
        env: &mut Env,
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        let receiver_value = receiver.map(|value| {
            let value = self.walk_expr(module, value, env, owner, state);
            if optional {
                value
                    .projected(&self.option_variant("Some"))
                    .projected(&Projection::Field(0))
            } else {
                value
            }
        });
        let arg_values: Vec<ChannelValue> = args
            .iter()
            .map(|arg| self.walk_expr(module, arg.value, env, owner, state))
            .collect();
        let receiver_callable = receiver.map(|value| self.callable_value(module, value, env));
        let arg_callables: Vec<CallableValue> = args
            .iter()
            .map(|arg| self.callable_value(module, arg.value, env))
            .collect();
        let resolved = self.tables(module).call_res.get(&expr).cloned();
        let actuals: Vec<ChannelValue> = resolved
            .as_ref()
            .map(|call| {
                call.args
                    .iter()
                    .map(|source| match source {
                        ArgSource::Receiver => receiver_value.clone().unwrap_or_default(),
                        ArgSource::Given(index) => {
                            arg_values.get(*index as usize).cloned().unwrap_or_default()
                        }
                        ArgSource::Default(_) => ChannelValue::default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let callable_actuals: Vec<CallableValue> = resolved
            .as_ref()
            .map(|call| {
                call.args
                    .iter()
                    .map(|source| match source {
                        ArgSource::Receiver => receiver_callable.clone().unwrap_or_default(),
                        ArgSource::Given(index) => arg_callables
                            .get(*index as usize)
                            .cloned()
                            .unwrap_or_default(),
                        ArgSource::Default(_) => CallableValue {
                            targets: Vec::new(),
                            unknown: true,
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();
        let outer_type_args = state
            .type_args
            .last()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let type_args = self
            .tables(module)
            .call_type_args
            .get(&expr)
            .into_iter()
            .flatten()
            .map(|ty| ty.instantiate(outer_type_args))
            .collect::<Vec<_>>();

        // A callback may suspend inside the callee; cancellation could land there.
        if callable_actuals
            .iter()
            .any(|callable| callable.unknown || !callable.targets.is_empty())
        {
            state.suspensions += 1;
        }
        let value = match resolved.as_ref().map(|call| call.target) {
            Some(CallTarget::Builtin(id)) => {
                let kind = self.world.builtin(id).kind;
                let actual_keys = resolved
                    .as_ref()
                    .map(|call| {
                        call.args
                            .iter()
                            .map(|source| {
                                self.arg_expr(*source, receiver, args)
                                    .map(|expr| self.index_key(module, expr))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let value = self.walk_builtin(
                    module,
                    expr,
                    id,
                    &actuals,
                    &actual_keys,
                    &type_args,
                    owner,
                    state,
                );
                if let Some(call) = &resolved {
                    self.apply_builtin_mutation(module, kind, call, receiver, args, &actuals, env);
                }
                value
            }
            Some(CallTarget::Fn(id)) => {
                let found = &self.effects.fns[id.0 as usize];
                if found.unknown
                    || found
                        .facets
                        .contains(&crate::check::effect_check::BehaviorFacet::Suspend)
                    || found
                        .facets
                        .contains(&crate::check::effect_check::BehaviorFacet::Terminate)
                {
                    state.suspensions += 1;
                }
                if state.discover_scopes
                    && state.call_context.is_empty()
                    && self.reaches_scope[id.0 as usize]
                {
                    self.check_channel_aliasing(module, expr, id, &actuals);
                }
                let mutates_channels = self
                    .world
                    .fn_info(id)
                    .params
                    .iter()
                    .any(|param| param.inout && self.ty_may_hold_channel(&param.ty));
                if state.facts.is_some()
                    || self.expr_may_hold_channel(module, expr)
                    || mutates_channels
                {
                    let result = self.walk_named(
                        id,
                        actuals,
                        callable_actuals,
                        type_args,
                        Site::new(module, self.ast(module).expr(expr).span),
                        owner,
                        state,
                    );
                    if let Some(call) = &resolved {
                        self.apply_named_mutations(
                            module,
                            id,
                            call,
                            receiver,
                            args,
                            &result.actuals,
                            env,
                        );
                    }
                    result.value
                } else {
                    ChannelValue::default()
                }
            }
            Some(CallTarget::Value) => {
                state.suspensions += 1;
                let callable = callee
                    .map(|callee| self.callable_value(module, callee, env))
                    .unwrap_or_else(|| CallableValue {
                        targets: Vec::new(),
                        unknown: true,
                    });
                self.walk_callable(
                    module,
                    expr,
                    callable,
                    actuals,
                    callable_actuals,
                    owner,
                    state,
                )
            }
            None => {
                state.suspensions += 1;
                if let Some(facts) = state.facts.as_mut() {
                    facts
                        .unknown_calls
                        .insert(Site::new(module, self.ast(module).expr(expr).span));
                }
                if let Some(callee) = callee {
                    self.walk_expr(module, callee, env, owner, state);
                }
                self.channel_result_or_default(module, expr)
            }
            Some(CallTarget::StructCtor(_) | CallTarget::Variant(_, _)) => {
                let mut value = ChannelValue::default();
                for (index, actual) in actuals.into_iter().enumerate() {
                    value.merge(&actual.prefixed(Projection::Field(index as u32)));
                }
                if let Some(CallTarget::Variant(_, variant)) =
                    resolved.as_ref().map(|call| call.target)
                {
                    value = value.prefixed(Projection::Variant(variant));
                }
                value
            }
        };
        if optional {
            value
                .prefixed(Projection::Field(0))
                .prefixed(self.option_variant("Some"))
        } else {
            value
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_builtin(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        id: BuiltinId,
        actuals: &[ChannelValue],
        actual_keys: &[Option<IndexKey>],
        type_args: &[Ty],
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        use world::Builtin as B;

        let kind = self.world.builtin(id).kind;
        let behavior = world::builtin_behavior(kind);
        if behavior.suspend || behavior.terminate {
            state.suspensions += 1;
        }
        let operation = Site::new(module, self.ast(module).expr(expr).span);
        if let Some(facts) = state.facts.as_mut() {
            if world::builtin_crosses_driver(kind) {
                facts.driver(owner, operation);
            }
            match world::builtin_determinism(kind) {
                world::DeterminismRequirement::OneChannelSender => facts.channel(
                    actuals.first().unwrap_or(&ChannelValue::unknown()),
                    owner,
                    operation,
                    true,
                ),
                world::DeterminismRequirement::OneChannelReceiver => facts.channel(
                    actuals.first().unwrap_or(&ChannelValue::unknown()),
                    owner,
                    operation,
                    false,
                ),
                _ => {}
            }
        }
        self.walk_builtin_cleanup(operation, id, actuals, type_args, owner, state);
        match kind {
            B::ChanNew => ChannelValue::created(operation, &state.call_context),
            B::TaskJoin => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&Projection::TaskResult),
            B::ListGet => self.wrap_option(
                actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&Projection::Element(
                        actual_keys
                            .get(1)
                            .cloned()
                            .flatten()
                            .unwrap_or(IndexKey::Any),
                    )),
            ),
            B::ListPop | B::DequePopFront | B::DequePopBack | B::DequeFront | B::DequeBack => self
                .wrap_option(
                    actuals
                        .first()
                        .cloned()
                        .unwrap_or_else(ChannelValue::unknown)
                        .projected(&Projection::Element(IndexKey::Any)),
                ),
            B::MapRemove => self.wrap_option(
                actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&Projection::Element(
                        actual_keys
                            .get(1)
                            .cloned()
                            .flatten()
                            .unwrap_or(IndexKey::Any),
                    )),
            ),
            B::MapKeys => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&Projection::MapKey(IndexKey::Any))
                .prefixed(Projection::Element(IndexKey::Any)),
            B::MapValues => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&Projection::Element(IndexKey::Any))
                .prefixed(Projection::Element(IndexKey::Any)),
            B::SetUnion | B::SetIntersect | B::SetDifference => {
                let mut value = actuals.first().cloned().unwrap_or_default();
                if kind != B::SetDifference {
                    value.merge(&actuals.get(1).cloned().unwrap_or_default());
                }
                value
            }
            B::OptUnwrap => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&self.option_variant("Some"))
                .projected(&Projection::Field(0)),
            B::ResUnwrap => actuals
                .first()
                .cloned()
                .unwrap_or_else(ChannelValue::unknown)
                .projected(&self.result_variant("Ok"))
                .projected(&Projection::Field(0)),
            B::OptUnwrapOr => {
                let mut value = actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&self.option_variant("Some"))
                    .projected(&Projection::Field(0));
                value.merge(&actuals.get(1).cloned().unwrap_or_default());
                value
            }
            B::ResUnwrapOr => {
                let mut value = actuals
                    .first()
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown)
                    .projected(&self.result_variant("Ok"))
                    .projected(&Projection::Field(0));
                value.merge(&actuals.get(1).cloned().unwrap_or_default());
                value
            }
            _ => self.channel_result_or_default(module, expr),
        }
    }

    fn walk_builtin_cleanup(
        &mut self,
        site: Site,
        id: BuiltinId,
        actuals: &[ChannelValue],
        type_args: &[Ty],
        owner: Owner,
        state: &mut WalkState,
    ) {
        let kind = self.world.builtin(id).kind;
        let cleanup_params = world::builtin_normal_cleanup_params(kind);
        if cleanup_params.is_empty() {
            return;
        }
        let values = self
            .world
            .builtin(id)
            .params
            .iter()
            .zip(actuals)
            .filter(|(template, _)| ty_mentions_any_param(template, cleanup_params))
            .map(|(template, value)| (template.instantiate(type_args), value.clone()))
            .collect::<Vec<_>>();
        for (ty, value) in values.into_iter().rev() {
            self.walk_value_cleanup(site, &ty, &value, &[], owner, state);
        }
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

    #[allow(clippy::too_many_arguments)]
    fn walk_named(
        &mut self,
        id: FnId,
        actuals: Vec<ChannelValue>,
        callable_actuals: Vec<CallableValue>,
        type_args: Vec<Ty>,
        call_site: Site,
        owner: Owner,
        state: &mut WalkState,
    ) -> NamedResult {
        let info = self.world.fn_info(id);
        if !state.active_calls.insert(id) {
            let actuals = actuals
                .into_iter()
                .enumerate()
                .map(|(index, actual)| {
                    if info
                        .params
                        .get(index)
                        .is_some_and(|param| param.inout && self.ty_may_hold_channel(&param.ty))
                    {
                        ChannelValue::unknown()
                    } else {
                        actual
                    }
                })
                .collect();
            return NamedResult {
                value: ChannelValue::unknown(),
                actuals,
            };
        }
        let mut post_actuals = actuals.clone();
        let mut callee_env = Env::default();
        for (index, param) in info.params.iter().enumerate() {
            self.bind_pattern(
                info.module,
                param.pattern,
                actuals
                    .get(index)
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown),
                &mut callee_env,
                state.suspensions,
            );
            if matches!(param.ty, Ty::Fn(..)) {
                self.bind_callable_pattern(
                    info.module,
                    param.pattern,
                    callable_actuals
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| CallableValue {
                            targets: Vec::new(),
                            unknown: true,
                        }),
                    &mut callee_env,
                );
            }
        }
        state.returns.push(ChannelValue::default());
        state.type_args.push(type_args);
        state.call_context.push(call_site);
        let discover = state.discover_scopes;
        state.discover_scopes = false;
        let mut value = self.walk_expr(info.module, info.body, &mut callee_env, owner, state);
        state.discover_scopes = discover;
        value.merge(&state.returns.pop().expect("named return frame"));
        for (index, param) in info.params.iter().enumerate() {
            if !param.inout {
                continue;
            }
            let updated = match self.tables(info.module).pat_res.get(&param.pattern) {
                Some(PatRes::Binding(slot)) => callee_env.locals.get(slot).cloned(),
                _ => None,
            }
            .unwrap_or_else(|| {
                if self.ty_may_hold_channel(&param.ty) {
                    ChannelValue::unknown()
                } else {
                    ChannelValue::default()
                }
            });
            if let Some(actual) = post_actuals.get_mut(index) {
                *actual = updated;
            }
        }
        state.call_context.pop().expect("named call context");
        state.type_args.pop().expect("named type arguments");
        state.active_calls.remove(&id);
        NamedResult {
            value,
            actuals: post_actuals,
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

    fn place(&self, module: ModuleId, expr: ExprId) -> Option<(EnvPlace, Vec<Projection>)> {
        match self.ast(module).expr(expr).kind {
            ExprKind::Name(_) => match self.tables(module).name_res.get(&expr) {
                Some(NameRes::Local(slot)) => Some((EnvPlace::Local(*slot), Vec::new())),
                Some(NameRes::Capture(index)) => Some((EnvPlace::Capture(*index), Vec::new())),
                _ => None,
            },
            ExprKind::Field {
                base,
                optional: false,
                ..
            } => {
                let (root, mut path) = self.place(module, base)?;
                path.push(Projection::Field(
                    *self.tables(module).field_res.get(&expr)?,
                ));
                Some((root, path))
            }
            ExprKind::Index { base, index } => {
                let (root, mut path) = self.place(module, base)?;
                match self.tables(module).index_kind.get(&expr) {
                    Some(IndexKind::ListIndex | IndexKind::MapKey) => {
                        path.push(Projection::Element(self.index_key(module, index)));
                        Some((root, path))
                    }
                    Some(IndexKind::ListSlice) | None => None,
                }
            }
            _ => None,
        }
    }

    fn walk_place_inputs(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: &mut Env,
        owner: Owner,
        state: &mut WalkState,
    ) {
        match self.ast(module).expr(expr).kind {
            ExprKind::Field { base, .. } => {
                self.walk_place_inputs(module, base, env, owner, state);
            }
            ExprKind::Index { base, index } => {
                self.walk_place_inputs(module, base, env, owner, state);
                self.walk_expr(module, index, env, owner, state);
            }
            _ => {}
        }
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

    #[allow(clippy::too_many_arguments)]
    fn walk_callable(
        &mut self,
        module: ModuleId,
        call: ExprId,
        callable: CallableValue,
        actuals: Vec<ChannelValue>,
        callable_actuals: Vec<CallableValue>,
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        if (callable.unknown || callable.targets.is_empty())
            && let Some(facts) = state.facts.as_mut()
        {
            facts
                .unknown_calls
                .insert(Site::new(module, self.ast(module).expr(call).span));
        }
        let mut result = ChannelValue::default();
        for target in callable.targets {
            match target {
                Callable::Named(id) => {
                    if state.discover_scopes
                        && state.call_context.is_empty()
                        && self.reaches_scope[id.0 as usize]
                    {
                        self.check_channel_aliasing(module, call, id, &actuals);
                    }
                    result.merge(
                        &self
                            .walk_named(
                                id,
                                actuals.clone(),
                                callable_actuals.clone(),
                                Vec::new(),
                                Site::new(module, self.ast(module).expr(call).span),
                                owner,
                                state,
                            )
                            .value,
                    );
                }
                Callable::Builtin(id) => result.merge(&self.walk_builtin(
                    module,
                    call,
                    id,
                    &actuals,
                    &[],
                    &[],
                    owner,
                    state,
                )),
                Callable::Closure {
                    module: closure_module,
                    expr,
                    captures,
                    capture_callables,
                } => {
                    let ExprKind::Closure { params, body, .. } =
                        self.ast(closure_module).expr(expr).kind.clone()
                    else {
                        continue;
                    };
                    let mut env = Env {
                        locals: HashMap::new(),
                        captures,
                        callables: HashMap::new(),
                        capture_callables,
                        born: HashMap::new(),
                    };
                    for (index, param) in params.iter().enumerate() {
                        self.bind_pattern(
                            closure_module,
                            param.pattern,
                            actuals
                                .get(index)
                                .cloned()
                                .unwrap_or_else(ChannelValue::unknown),
                            &mut env,
                            state.suspensions,
                        );
                        if self.pattern_is_callable(closure_module, param.pattern) {
                            self.bind_callable_pattern(
                                closure_module,
                                param.pattern,
                                callable_actuals.get(index).cloned().unwrap_or_else(|| {
                                    CallableValue {
                                        targets: Vec::new(),
                                        unknown: true,
                                    }
                                }),
                                &mut env,
                            );
                        }
                    }
                    state.returns.push(ChannelValue::default());
                    state
                        .call_context
                        .push(Site::new(module, self.ast(module).expr(call).span));
                    let mut value = self.walk_expr(closure_module, body, &mut env, owner, state);
                    state.call_context.pop().expect("closure call context");
                    value.merge(&state.returns.pop().expect("closure return frame"));
                    result.merge(&value);
                }
            }
        }
        result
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

    fn bind_pattern(
        &self,
        module: ModuleId,
        pat: PatId,
        value: ChannelValue,
        env: &mut Env,
        tick: u64,
    ) {
        let tables = self.tables(module);
        if let Some(PatRes::Binding(slot)) = tables.pat_res.get(&pat) {
            env.locals.insert(*slot, value);
            env.born.insert(*slot, tick);
            return;
        }
        let ast = self.ast(module);
        match &ast.pat(pat).kind {
            ast::PatKind::Tuple(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    self.bind_pattern(
                        module,
                        *part,
                        value.projected(&Projection::Field(index as u32)),
                        env,
                        tick,
                    );
                }
            }
            ast::PatKind::Or(parts) => {
                for part in parts {
                    self.bind_pattern(module, *part, value.clone(), env, tick);
                }
            }
            ast::PatKind::Wildcard(parts) => {
                for part in parts {
                    self.bind_pattern(module, *part, ChannelValue::unknown(), env, tick);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => match tables.pat_res.get(&pat) {
                Some(PatRes::Struct { fields, .. }) => {
                    for (field, part) in fields {
                        self.bind_pattern(
                            module,
                            *part,
                            value.projected(&Projection::Field(*field)),
                            env,
                            tick,
                        );
                    }
                }
                Some(PatRes::Variant { variant, .. }) => {
                    let value = value.projected(&Projection::Variant(*variant));
                    for (index, arg) in args.args.iter().enumerate() {
                        self.bind_pattern(
                            module,
                            arg.pat,
                            value.projected(&Projection::Field(index as u32)),
                            env,
                            tick,
                        );
                    }
                }
                _ => {
                    for arg in &args.args {
                        self.bind_pattern(module, arg.pat, ChannelValue::unknown(), env, tick);
                    }
                }
            },
            ast::PatKind::Missing
            | ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. }
            | ast::PatKind::Path { .. } => {}
        }
    }

    fn expr_may_hold_channel(&self, module: ModuleId, expr: ExprId) -> bool {
        self.tables(module)
            .expr_tys
            .get(&expr)
            .is_some_and(|ty| self.ty_may_hold_channel(ty))
    }

    fn external_value(&self, ty: &Ty, site: Site) -> ChannelValue {
        let mut value = ChannelValue::default();
        self.collect_external_channels(ty, site, &mut Vec::new(), &mut HashSet::new(), &mut value);
        value
    }

    fn collect_external_channels(
        &self,
        ty: &Ty,
        site: Site,
        path: &mut Vec<Projection>,
        active: &mut HashSet<CleanupNominal>,
        value: &mut ChannelValue,
    ) {
        match ty {
            Ty::Chan(_) => value.insert_known(
                path.clone(),
                ChannelId::External {
                    site,
                    path: path.clone(),
                },
            ),
            Ty::Param(_) | Ty::Var(_) | Ty::Error => value.insert_unknown(path.clone()),
            Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                path.push(Projection::Element(IndexKey::Any));
                self.collect_external_channels(inner, site, path, active, value);
                path.pop();
            }
            Ty::Map(key, element) => {
                path.push(Projection::MapKey(IndexKey::Any));
                self.collect_external_channels(key, site, path, active, value);
                path.pop();
                path.push(Projection::Element(IndexKey::Any));
                self.collect_external_channels(element, site, path, active, value);
                path.pop();
            }
            Ty::Tuple(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    path.push(Projection::Field(index as u32));
                    self.collect_external_channels(part, site, path, active, value);
                    path.pop();
                }
            }
            Ty::Task(result) => {
                path.push(Projection::TaskResult);
                self.collect_external_channels(result, site, path, active, value);
                path.pop();
            }
            Ty::Struct(id, args) => {
                let nominal = CleanupNominal::Struct(id.0);
                if !active.insert(nominal) {
                    if self.ty_may_hold_channel(ty) {
                        value.insert_unknown(path.clone());
                    }
                    return;
                }
                for (index, (_, field)) in self.world.struct_info(*id).fields.iter().enumerate() {
                    path.push(Projection::Field(index as u32));
                    self.collect_external_channels(
                        &field.instantiate(args),
                        site,
                        path,
                        active,
                        value,
                    );
                    path.pop();
                }
                active.remove(&nominal);
            }
            Ty::Enum(id, args) => {
                let nominal = CleanupNominal::Enum(id.0);
                if !active.insert(nominal) {
                    if self.ty_may_hold_channel(ty) {
                        value.insert_unknown(path.clone());
                    }
                    return;
                }
                for (variant, (_, payload)) in self.world.enum_info(*id).variants.iter().enumerate()
                {
                    path.push(Projection::Variant(variant as u32));
                    for (index, field) in payload.iter().enumerate() {
                        path.push(Projection::Field(index as u32));
                        self.collect_external_channels(
                            &field.instantiate(args),
                            site,
                            path,
                            active,
                            value,
                        );
                        path.pop();
                    }
                    path.pop();
                }
                active.remove(&nominal);
            }
            Ty::Fn(..) | Ty::Never | Ty::Int | Ty::Float | Ty::Bool | Ty::Str => {}
        }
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

fn ty_mentions_any_param(ty: &Ty, params: &[u32]) -> bool {
    match ty {
        Ty::Param(index) => params.contains(index),
        Ty::Tuple(parts) => parts.iter().any(|part| ty_mentions_any_param(part, params)),
        Ty::List(inner)
        | Ty::Set(inner)
        | Ty::Deque(inner)
        | Ty::Heap(inner)
        | Ty::Task(inner)
        | Ty::Chan(inner) => ty_mentions_any_param(inner, params),
        Ty::Map(key, value) => {
            ty_mentions_any_param(key, params) || ty_mentions_any_param(value, params)
        }
        Ty::Fn(arguments, result) => {
            arguments
                .iter()
                .any(|argument| ty_mentions_any_param(argument, params))
                || ty_mentions_any_param(result, params)
        }
        Ty::Struct(_, arguments) | Ty::Enum(_, arguments) => arguments
            .iter()
            .any(|argument| ty_mentions_any_param(argument, params)),
        Ty::Var(_) | Ty::Error | Ty::Never | Ty::Int | Ty::Float | Ty::Bool | Ty::Str => false,
    }
}

fn bind_type_args(template: &Ty, actual: &Ty, found: &mut [Option<Ty>]) {
    match (template, actual) {
        (Ty::Param(index), actual) => {
            let Some(slot) = found.get_mut(*index as usize) else {
                return;
            };
            match slot {
                Some(previous) if previous != actual => *slot = Some(Ty::Error),
                Some(_) => {}
                None => *slot = Some(actual.clone()),
            }
        }
        (Ty::Tuple(left), Ty::Tuple(right)) | (Ty::Fn(left, _), Ty::Fn(right, _)) => {
            for (left, right) in left.iter().zip(right) {
                bind_type_args(left, right, found);
            }
            if let (Ty::Fn(_, left), Ty::Fn(_, right)) = (template, actual) {
                bind_type_args(left, right, found);
            }
        }
        (Ty::List(left), Ty::List(right))
        | (Ty::Set(left), Ty::Set(right))
        | (Ty::Deque(left), Ty::Deque(right))
        | (Ty::Heap(left), Ty::Heap(right))
        | (Ty::Task(left), Ty::Task(right))
        | (Ty::Chan(left), Ty::Chan(right)) => bind_type_args(left, right, found),
        (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
            bind_type_args(left_key, right_key, found);
            bind_type_args(left_value, right_value, found);
        }
        (Ty::Struct(left, left_args), Ty::Struct(right, right_args)) if left == right => {
            for (left, right) in left_args.iter().zip(right_args) {
                bind_type_args(left, right, found);
            }
        }
        (Ty::Enum(left, left_args), Ty::Enum(right, right_args)) if left == right => {
            for (left, right) in left_args.iter().zip(right_args) {
                bind_type_args(left, right, found);
            }
        }
        _ => {}
    }
}
