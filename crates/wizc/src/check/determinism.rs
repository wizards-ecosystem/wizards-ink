use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::check::types::{FnId, ModuleId, Ty};
use crate::check::world::{self, World};
use crate::check::{ArgSource, CallTarget, CaptureSource, ModuleTables, NameRes, PatRes};
use crate::diagnostics::{Diagnostic, Label};
use crate::span::Span;

pub fn check(world: &World, modules: &[(String, &ast::Module)], tables: &mut [ModuleTables]) {
    let mut checker = Checker {
        world,
        modules,
        tables,
        diagnostics: Vec::new(),
    };
    checker.scan();
    for (module, diagnostic) in checker.diagnostics {
        tables[module.0 as usize - world::STD_MODULES]
            .diagnostics
            .push(diagnostic);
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
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum ChannelId {
    Created(Site),
    External(Site),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct ChannelValue {
    ids: BTreeSet<ChannelId>,
    unknown: bool,
}

impl ChannelValue {
    fn created(site: Site) -> Self {
        Self {
            ids: BTreeSet::from([ChannelId::Created(site)]),
            unknown: false,
        }
    }

    fn external(site: Site) -> Self {
        Self {
            ids: BTreeSet::from([ChannelId::External(site)]),
            unknown: false,
        }
    }

    fn unknown() -> Self {
        Self {
            ids: BTreeSet::new(),
            unknown: true,
        }
    }

    fn merge(&mut self, other: &Self) {
        self.ids.extend(other.ids.iter().copied());
        self.unknown |= other.unknown;
    }
}

#[derive(Clone, Default)]
struct Env {
    locals: HashMap<u32, ChannelValue>,
    captures: Vec<ChannelValue>,
    callables: HashMap<u32, CallableValue>,
    capture_callables: Vec<CallableValue>,
}

impl Env {
    fn merge(&mut self, other: &Self) {
        for (slot, value) in &other.locals {
            self.locals.entry(*slot).or_default().merge(value);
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
        }
    }

    fn driver(&mut self, owner: Owner, operation: Site) {
        self.drivers.entry(owner).or_insert(operation);
    }

    fn channel(&mut self, value: &ChannelValue, owner: Owner, operation: Site, send: bool) {
        if value.unknown || value.ids.is_empty() {
            self.unknown_channels.insert(operation);
        }
        for id in &value.ids {
            let roles = self.channels.entry(*id).or_default();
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
    returns: Vec<ChannelValue>,
}

impl WalkState {
    fn scan() -> Self {
        Self {
            facts: None,
            discover_scopes: true,
            active_calls: HashSet::new(),
            returns: Vec::new(),
        }
    }

    fn scope(facts: ScopeFacts) -> Self {
        Self {
            facts: Some(facts),
            discover_scopes: false,
            active_calls: HashSet::new(),
            returns: Vec::new(),
        }
    }
}

struct Checker<'a> {
    world: &'a World,
    modules: &'a [(String, &'a ast::Module)],
    tables: &'a [ModuleTables],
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
                if matches!(param.ty, Ty::Chan(_)) {
                    let site =
                        Site::new(info.module, self.ast(info.module).pat(param.pattern).span);
                    self.bind_pattern(
                        info.module,
                        param.pattern,
                        ChannelValue::external(site),
                        &mut env,
                    );
                }
            }
            let mut state = WalkState::scan();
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
            let mut state = WalkState::scan();
            self.walk_expr(
                info.module,
                info.body,
                &mut env,
                Owner::Scope(Site::new(info.module, info.span)),
                &mut state,
            );
        }
    }

    fn run_scope(&mut self, module: ModuleId, scope: ExprId, body: ExprId, env: &Env) {
        let span = self.ast(module).expr(scope).span;
        let site = Site::new(module, span);
        let mut state = WalkState::scope(ScopeFacts::new(module, span));
        let mut env = env.clone();
        self.walk_expr(module, body, &mut env, Owner::Scope(site), &mut state);
        self.report(state.facts.expect("scope facts"));
    }

    fn report(&mut self, facts: ScopeFacts) {
        if facts.drivers.len() > 1 {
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
            self.report_channel_role(&facts, *channel, &roles.sends, "send or close");
            self.report_channel_role(&facts, *channel, &roles.receives, "receive");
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
    }

    fn report_channel_role(
        &mut self,
        facts: &ScopeFacts,
        channel: ChannelId,
        owners: &BTreeMap<Owner, Site>,
        role: &str,
    ) {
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
        }
    }

    fn channel_name(&self, channel: ChannelId) -> String {
        match channel {
            ChannelId::Created(site) => format!("channel `{}`", self.site_name(site)),
            ChannelId::External(site) => {
                format!("channel parameter `{}`", self.site_name(site))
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
        match node.kind {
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
            ExprKind::Field { base, .. } => {
                self.walk_expr(module, base, env, owner, state);
                self.channel_result_or_default(module, expr)
            }
            ExprKind::Index { base, index } => {
                self.walk_expr(module, base, env, owner, state);
                self.walk_expr(module, index, env, owner, state);
                self.channel_result_or_default(module, expr)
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
                self.walk_expr(module, scrutinee, env, owner, state);
                let original = env.clone();
                let mut merged = original.clone();
                let mut value = ChannelValue::default();
                for arm in arms {
                    let mut arm_env = original.clone();
                    self.bind_pattern(module, arm.pat, ChannelValue::unknown(), &mut arm_env);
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
                        if self.pattern_is_channel(module, param.pattern) {
                            let site = Site::new(module, self.ast(module).pat(param.pattern).span);
                            self.bind_pattern(
                                module,
                                param.pattern,
                                ChannelValue::external(site),
                                &mut closure_env,
                            );
                        }
                    }
                    self.walk_expr(module, body, &mut closure_env, owner, state);
                }
                ChannelValue::default()
            }
            ExprKind::Try(inner) => self.walk_expr(module, inner, env, owner, state),
            ExprKind::Spawn(thunk) => {
                let ExprKind::Closure { body, .. } = self.ast(module).expr(thunk).kind else {
                    return ChannelValue::default();
                };
                let mut closure_env = self.closure_env(module, thunk, env);
                self.walk_expr(
                    module,
                    body,
                    &mut closure_env,
                    Owner::Spawn(Site::new(module, node.span)),
                    state,
                );
                ChannelValue::default()
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if deterministic && state.discover_scopes {
                    self.run_scope(module, expr, body, env);
                }
                self.walk_expr(module, body, env, owner, state)
            }
            ExprKind::List(elems) | ExprKind::Tuple(elems) => {
                for elem in elems {
                    self.walk_expr(module, elem, env, owner, state);
                }
                ChannelValue::default()
            }
            ExprKind::MapLit(entries) => {
                for (key, value) in entries {
                    self.walk_expr(module, key, env, owner, state);
                    self.walk_expr(module, value, env, owner, state);
                }
                ChannelValue::default()
            }
            ExprKind::Call { callee, args, .. } => {
                self.walk_call(module, expr, Some(callee), None, &args, env, owner, state)
            }
            ExprKind::MethodCall { base, args, .. } => {
                self.walk_call(module, expr, None, Some(base), &args, env, owner, state)
            }
        }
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
                self.bind_pattern(module, *target, value, env);
                self.bind_callable_pattern(module, *target, callable, env);
            }
            StmtKind::Assign { target, value, .. } => {
                let value_expr = *value;
                let value = self.walk_expr(module, value_expr, env, owner, state);
                let callable = self.callable_value(module, value_expr, env);
                match self.tables(module).name_res.get(target) {
                    Some(NameRes::Local(slot)) => {
                        if self.expr_is_channel(module, *target) {
                            env.locals.insert(*slot, value);
                        }
                        if self.expr_is_callable(module, *target) {
                            env.callables.insert(*slot, callable);
                        }
                    }
                    Some(NameRes::Capture(index)) => {
                        if self.expr_is_channel(module, *target)
                            && let Some(capture) = env.captures.get_mut(*index as usize)
                        {
                            *capture = value;
                        }
                        if self.expr_is_callable(module, *target)
                            && let Some(capture) = env.capture_callables.get_mut(*index as usize)
                        {
                            *capture = callable;
                        }
                    }
                    _ => {
                        self.walk_expr(module, *target, env, owner, state);
                    }
                }
            }
            StmtKind::Expr(expr) => {
                self.walk_expr(module, *expr, env, owner, state);
            }
            StmtKind::For(loop_kind) => match loop_kind {
                ast::ForLoop::Iter {
                    pat,
                    iterable,
                    body,
                } => {
                    self.walk_expr(module, *iterable, env, owner, state);
                    let before = env.clone();
                    let mut inside = before.clone();
                    self.bind_pattern(module, *pat, ChannelValue::unknown(), &mut inside);
                    self.walk_expr(module, *body, &mut inside, owner, state);
                    inside.merge(&before);
                    *env = inside;
                }
                ast::ForLoop::While { cond, body } => {
                    self.walk_expr(module, *cond, env, owner, state);
                    let before = env.clone();
                    let mut inside = before.clone();
                    self.walk_expr(module, *body, &mut inside, owner, state);
                    inside.merge(&before);
                    *env = inside;
                }
                ast::ForLoop::Infinite { body } => {
                    self.walk_expr(module, *body, env, owner, state);
                }
            },
            StmtKind::Assert { cond, message } => {
                self.walk_expr(module, *cond, env, owner, state);
                if let Some(message) = message {
                    self.walk_expr(module, *message, env, owner, state);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_call(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        callee: Option<ExprId>,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        env: &mut Env,
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        let receiver_value = receiver.map(|value| self.walk_expr(module, value, env, owner, state));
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
                        ArgSource::Default(_) => ChannelValue::unknown(),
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

        match resolved.as_ref().map(|call| call.target) {
            Some(CallTarget::Builtin(id)) => {
                let kind = self.world.builtin(id).kind;
                self.walk_builtin(module, expr, kind, &actuals, owner, state)
            }
            Some(CallTarget::Fn(id)) => {
                if state.facts.is_some() || self.expr_is_channel(module, expr) {
                    self.walk_named(id, actuals, callable_actuals, owner, state)
                } else {
                    ChannelValue::default()
                }
            }
            Some(CallTarget::Value) => {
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
            Some(CallTarget::StructCtor(_) | CallTarget::Variant(_, _)) => ChannelValue::default(),
        }
    }

    fn walk_builtin(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        kind: world::Builtin,
        actuals: &[ChannelValue],
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        use world::Builtin as B;

        let operation = Site::new(module, self.ast(module).expr(expr).span);
        if let Some(facts) = state.facts.as_mut() {
            if world::builtin_crosses_driver(kind) {
                facts.driver(owner, operation);
            }
            match kind {
                B::ChanSend | B::ChanClose => facts.channel(
                    actuals.first().unwrap_or(&ChannelValue::unknown()),
                    owner,
                    operation,
                    true,
                ),
                B::ChanReceive => facts.channel(
                    actuals.first().unwrap_or(&ChannelValue::unknown()),
                    owner,
                    operation,
                    false,
                ),
                _ => {}
            }
        }
        if kind == B::ChanNew {
            ChannelValue::created(operation)
        } else {
            ChannelValue::default()
        }
    }

    fn walk_named(
        &mut self,
        id: FnId,
        actuals: Vec<ChannelValue>,
        callable_actuals: Vec<CallableValue>,
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        let info = self.world.fn_info(id);
        if !state.active_calls.insert(id) {
            return if matches!(info.ret, Ty::Chan(_)) {
                ChannelValue::unknown()
            } else {
                ChannelValue::default()
            };
        }
        let mut callee_env = Env::default();
        for (index, param) in info.params.iter().enumerate() {
            if matches!(param.ty, Ty::Chan(_)) {
                self.bind_pattern(
                    info.module,
                    param.pattern,
                    actuals
                        .get(index)
                        .cloned()
                        .unwrap_or_else(ChannelValue::unknown),
                    &mut callee_env,
                );
            }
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
        let discover = state.discover_scopes;
        state.discover_scopes = false;
        let mut value = self.walk_expr(info.module, info.body, &mut callee_env, owner, state);
        state.discover_scopes = discover;
        value.merge(&state.returns.pop().expect("named return frame"));
        state.active_calls.remove(&id);
        if matches!(info.ret, Ty::Chan(_)) {
            if value.ids.is_empty() && !value.unknown {
                ChannelValue::unknown()
            } else {
                value
            }
        } else {
            ChannelValue::default()
        }
    }

    fn name_value(&self, module: ModuleId, expr: ExprId, env: &Env) -> ChannelValue {
        if !self.expr_is_channel(module, expr) {
            return ChannelValue::default();
        }
        match self.tables(module).name_res.get(&expr) {
            Some(NameRes::Local(slot)) => env
                .locals
                .get(slot)
                .cloned()
                .unwrap_or_else(ChannelValue::unknown),
            Some(NameRes::Capture(index)) => env
                .captures
                .get(*index as usize)
                .cloned()
                .unwrap_or_else(ChannelValue::unknown),
            _ => ChannelValue::unknown(),
        }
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
                Callable::Named(id) => result.merge(&self.walk_named(
                    id,
                    actuals.clone(),
                    callable_actuals.clone(),
                    owner,
                    state,
                )),
                Callable::Builtin(id) => result.merge(&self.walk_builtin(
                    module,
                    call,
                    self.world.builtin(id).kind,
                    &actuals,
                    owner,
                    state,
                )),
                Callable::Closure {
                    module,
                    expr,
                    captures,
                    capture_callables,
                } => {
                    let ExprKind::Closure { params, body, .. } =
                        self.ast(module).expr(expr).kind.clone()
                    else {
                        continue;
                    };
                    let mut env = Env {
                        locals: HashMap::new(),
                        captures,
                        callables: HashMap::new(),
                        capture_callables,
                    };
                    for (index, param) in params.iter().enumerate() {
                        if self.pattern_is_channel(module, param.pattern) {
                            self.bind_pattern(
                                module,
                                param.pattern,
                                actuals
                                    .get(index)
                                    .cloned()
                                    .unwrap_or_else(ChannelValue::unknown),
                                &mut env,
                            );
                        }
                        if self.pattern_is_callable(module, param.pattern) {
                            self.bind_callable_pattern(
                                module,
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
                    let mut value = self.walk_expr(module, body, &mut env, owner, state);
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

    fn bind_pattern(&self, module: ModuleId, pat: PatId, value: ChannelValue, env: &mut Env) {
        let tables = self.tables(module);
        if let Some(PatRes::Binding(slot)) = tables.pat_res.get(&pat) {
            if self.pattern_is_channel(module, pat) {
                env.locals.insert(*slot, value);
            }
            return;
        }
        let ast = self.ast(module);
        match &ast.pat(pat).kind {
            ast::PatKind::Wildcard(parts)
            | ast::PatKind::Tuple(parts)
            | ast::PatKind::Or(parts) => {
                for part in parts {
                    self.bind_pattern(module, *part, ChannelValue::unknown(), env);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in &args.args {
                    self.bind_pattern(module, arg.pat, ChannelValue::unknown(), env);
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

    fn expr_is_channel(&self, module: ModuleId, expr: ExprId) -> bool {
        matches!(self.tables(module).expr_tys.get(&expr), Some(Ty::Chan(_)))
    }

    fn expr_is_callable(&self, module: ModuleId, expr: ExprId) -> bool {
        matches!(self.tables(module).expr_tys.get(&expr), Some(Ty::Fn(..)))
    }

    fn pattern_is_channel(&self, module: ModuleId, pat: PatId) -> bool {
        matches!(self.tables(module).pat_tys.get(&pat), Some(Ty::Chan(_)))
    }

    fn pattern_is_callable(&self, module: ModuleId, pat: PatId) -> bool {
        matches!(self.tables(module).pat_tys.get(&pat), Some(Ty::Fn(..)))
    }

    fn channel_result_or_default(&self, module: ModuleId, expr: ExprId) -> ChannelValue {
        if self.expr_is_channel(module, expr) {
            ChannelValue::unknown()
        } else {
            ChannelValue::default()
        }
    }
}
