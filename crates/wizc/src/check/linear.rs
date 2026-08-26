//! Linearity: the `resource` contract.
//!
//! A `resource` is a value the outside world holds exactly once — a file
//! handle, a socket, a transaction. Declaring the type makes linearity part of
//! its public API: it is non-copyable, using it by value **moves** it, and a
//! scope may not end with one still live ([docs/design/resources.md]).
//!
//! The one place cleanup is implicit is a **non-local exit** — `return`, a
//! failing `try`, `break` or `continue` — where the resource is being
//! abandoned rather than used, and abandonment has one right answer. Falling
//! off the end of a scope is not abandonment, it is forgetting, and the
//! compiler cannot guess whether you meant `commit` or `rollback`
//! ([ADR-0025](../../../../docs/decisions/0025-resource-cleanup.md)).
//!
//! A **panic** is not in that list. ADR-0025 defers panic-time cleanup past
//! v0.2, so a panic today aborts without closing what was live. This paragraph
//! said otherwise, which matters because it is the first thing a reader of this
//! pass trusts.
//!
//! The analysis is an ordinary forward walk over the typed AST. Branches are
//! walked from the same entry state and joined; a slot moved on one path and
//! not the other becomes `Maybe`, which is an error to use and an error to
//! leave behind.

use std::collections::HashMap;

use crate::ast::{self, ExprId, ExprKind, StmtKind};
use crate::check::types::{FnId, ModuleId, StructId, Ty};
use crate::check::world::World;
use crate::check::{CallTarget, ModuleTables, NameRes, PatRes};
use crate::diagnostics::{Diagnostic, Label};
use crate::span::Span;

/// What every non-local exit closes on its way out, keyed by the span of the
/// `return`, `break`, `continue`, or `try` that leaves.
pub type Drops = HashMap<Span, Vec<(u32, FnId)>>;

#[derive(Clone, Copy, Debug)]
enum Status {
    Live {
        name: Span,
    },
    Moved {
        at: Span,
    },
    /// Moved on some paths through here and not others.
    Maybe {
        at: Span,
    },
    /// An `inout` parameter: the caller still owns it, so it may be used but
    /// never given away.
    Borrowed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Normal,
    /// The path left by `return`, `break` or `continue`, so it contributes
    /// nothing to what follows.
    Diverged,
}

/// Checks every function and test body in the program.
pub fn check(world: &World, modules: &[(String, &ast::Module)], tables: &mut [ModuleTables]) {
    for index in 0..world.fns.len() {
        let info = &world.fns[index];
        let ast = module_ast(modules, info.module);
        let mut walk = Walk::new(world, ast, tables_of(tables, info.module));
        walk.enter_fn(FnId(index as u32));
        let flow = walk.expr(info.body);
        walk.leave_block(flow);
        let (found, drops) = walk.finish();
        let table = tables_mut(tables, info.module);
        table.diagnostics.extend(found);
        table.drops.extend(drops);
    }
    for info in &world.tests {
        let ast = module_ast(modules, info.module);
        let mut walk = Walk::new(world, ast, tables_of(tables, info.module));
        walk.open_block();
        let flow = walk.expr(info.body);
        walk.leave_block(flow);
        let (found, drops) = walk.finish();
        let table = tables_mut(tables, info.module);
        table.diagnostics.extend(found);
        table.drops.extend(drops);
    }
}

fn module_ast<'a>(modules: &[(String, &'a ast::Module)], id: ModuleId) -> &'a ast::Module {
    modules[id.0 as usize - crate::check::world::STD_MODULES].1
}

fn tables_of(tables: &[ModuleTables], id: ModuleId) -> &ModuleTables {
    &tables[id.0 as usize - crate::check::world::STD_MODULES]
}

fn tables_mut(tables: &mut [ModuleTables], id: ModuleId) -> &mut ModuleTables {
    &mut tables[id.0 as usize - crate::check::world::STD_MODULES]
}

struct Walk<'a> {
    world: &'a World,
    ast: &'a ast::Module,
    tables: &'a ModuleTables,
    diagnostics: Vec<Diagnostic>,
    state: HashMap<u32, Status>,
    /// Slots whose scope is each open block, innermost last.
    blocks: Vec<Vec<u32>>,
    /// How each live slot is closed if a path abandons it.
    closes: HashMap<u32, FnId>,
    drops: Drops,
    /// The resource this body is the `close` of, so it cannot abandon its own
    /// argument to itself.
    closing: Option<StructId>,
    /// Block depth at each enclosing loop, so `break` and `continue` close
    /// what the loop holds and nothing above it.
    loop_floors: Vec<usize>,
    /// Whether the walk is inside a `match` guard, where a move would happen
    /// on an arm that is not taken.
    in_guard: bool,
    /// Whether the walk is inside the closure `spawn` lowers to, so its
    /// diagnostics can talk about the task rather than a closure nobody wrote.
    in_spawn: bool,
}

impl<'a> Walk<'a> {
    fn new(world: &'a World, ast: &'a ast::Module, tables: &'a ModuleTables) -> Self {
        Walk {
            world,
            ast,
            tables,
            diagnostics: Vec::new(),
            state: HashMap::new(),
            blocks: Vec::new(),
            closes: HashMap::new(),
            drops: HashMap::new(),
            closing: None,
            loop_floors: Vec::new(),
            in_guard: false,
            in_spawn: false,
        }
    }

    fn finish(self) -> (Vec<Diagnostic>, Drops) {
        (self.diagnostics, self.drops)
    }

    /// A function's parameters live in the body's own scope: taking a resource
    /// by value is taking ownership, so the body has to consume it.
    fn enter_fn(&mut self, id: FnId) {
        self.open_block();
        let info = self.world.fn_info(id);
        let params: Vec<(u32, StructId, Span)> = info
            .params
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match &p.ty {
                Ty::Struct(owner, _) if !p.inout && self.world.struct_info(*owner).is_resource => {
                    Some((i as u32, *owner, p.span))
                }
                _ => None,
            })
            .collect();
        if let Some((_, owner, _)) = params.first()
            && self.world.struct_info(*owner).close == Some(id)
        {
            self.closing = Some(*owner);
        }
        for (slot, owner, span) in params {
            self.declare(slot, span, Some(owner));
        }
        // An `inout` resource is the caller's: usable, never givable.
        let borrowed: Vec<u32> = self
            .world
            .fn_info(id)
            .params
            .iter()
            .enumerate()
            .filter(|(_, p)| p.inout && self.world.holds_resource(&p.ty))
            .map(|(i, _)| i as u32)
            .collect();
        for slot in borrowed {
            self.state.insert(slot, Status::Borrowed);
        }
    }

    fn open_block(&mut self) {
        self.blocks.push(Vec::new());
    }

    /// `bare` is the resource itself; `None` means an `Option` or `Result`
    /// carrying one, which has no close of its own.
    fn declare(&mut self, slot: u32, name: Span, bare: Option<StructId>) {
        self.state.insert(slot, Status::Live { name });
        self.blocks.last_mut().expect("a block").push(slot);
        if let Some(close) = bare.and_then(|id| self.world.struct_info(id).close) {
            self.closes.insert(slot, close);
        }
    }

    /// What a path leaving here abandons: every live resource in scope, in
    /// reverse declaration order, so the newest goes first.
    fn record_drops(&mut self, at: Span, floor: usize) {
        let mut live = Vec::new();
        let mut wrapped = false;
        let mut own_argument = false;
        for block in &self.blocks[floor..] {
            for slot in block {
                match self.state.get(slot) {
                    Some(Status::Live { .. }) => {
                        own_argument |= *slot == 0 && self.closing.is_some();
                        match self.closes.get(slot) {
                            Some(close) => live.push((*slot, *close)),
                            None => wrapped = true,
                        }
                    }
                    Some(Status::Maybe { .. }) => live.push((*slot, FnId(u32::MAX))),
                    _ => {}
                }
            }
        }
        if live.iter().any(|(_, close)| close.0 == u32::MAX) {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-not-consumed",
                    at,
                    "a resource is consumed on some paths and not others, so leaving here cannot know what to do with it",
                )
                .with_fixit(
                    "consume it on every path, or move the consuming call before the branch",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        if wrapped {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-not-consumed",
                    at,
                    "a value holding a resource is still live where this path leaves",
                )
                .with_fixit(
                    "unwrap it with `try` or `match` and consume the resource before leaving",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        // Only the close's *own* argument would recurse; another resource it
        // happens to hold is abandoned like any other.
        if own_argument {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-close-escape",
                    at,
                    "a resource's own `close` cannot abandon its argument to itself",
                )
                .with_fixit(
                    "consume the argument before leaving, on every path",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        live.reverse();
        if !live.is_empty() {
            self.drops.insert(at, live);
        }
    }

    /// Closes the innermost scope. On a normal exit every resource it declared
    /// must be gone; a non-local exit hands them to the runtime instead.
    fn leave_block(&mut self, flow: Flow) {
        let slots = self.blocks.pop().expect("a block");
        for slot in slots {
            let status = self.state.remove(&slot);
            if flow == Flow::Diverged {
                continue;
            }
            let at = match status {
                Some(Status::Live { name }) => name,
                Some(Status::Maybe { at }) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "resource-not-consumed",
                            at,
                            "this resource is consumed on some paths and not others",
                        )
                        .with_fixit(
                            "consume it on every path, or move the consuming call after the branch",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                    continue;
                }
                _ => continue,
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-not-consumed",
                    at,
                    "this resource is still live where its scope ends",
                )
                .with_fixit(
                    "pass it to a function that takes it by value — `close(it)` is the usual one",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
        }
    }

    // ---- uses ----

    /// A slot read by value: the resource moves out of it.
    fn take(&mut self, slot: u32, span: Span) {
        if matches!(self.state.get(&slot), Some(Status::Borrowed)) {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-moved-out-of-borrow",
                    span,
                    "an `inout` resource belongs to the caller and cannot be given away",
                )
                .with_fixit(
                    "take it by value if this function is meant to consume it",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        if self.in_guard && self.state.contains_key(&slot) {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-moved-in-guard",
                    span,
                    "a `match` guard cannot move a resource: it runs on arms that are not taken",
                )
                .with_fixit(
                    "test something that does not consume it, and move it inside the arm",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            self.state.insert(slot, Status::Moved { at: span });
            return;
        }
        if !self.check_use(slot, span) {
            // Reporting it once is enough: from here on treat it as gone, so
            // one mistake is one error.
            if self.state.contains_key(&slot) {
                self.state.insert(slot, Status::Moved { at: span });
            }
            return;
        }
        if self.state.contains_key(&slot) {
            self.state.insert(slot, Status::Moved { at: span });
        }
    }

    /// A slot read without giving it up: a field, an index, an `inout`.
    fn read(&mut self, slot: u32, span: Span) {
        self.check_use(slot, span);
    }

    fn check_use(&mut self, slot: u32, span: Span) -> bool {
        let (message, at) = match self.state.get(&slot) {
            Some(Status::Moved { at }) => ("this resource was already moved", *at),
            Some(Status::Maybe { at }) => ("this resource may already have been moved", *at),
            _ => return true,
        };
        let mut diagnostic = Diagnostic::error("use-after-move", span, message);
        diagnostic.labels.push(Label {
            span: at,
            message: "moved here".to_string(),
        });
        diagnostic.fixits.push(crate::diagnostics::FixIt {
            message: "a resource is not copyable — use it before the move, or have the callee give it back".to_string(),
            edits: Vec::new(),
            applicability: crate::diagnostics::Applicability::MaybeIncorrect,
        });
        self.diagnostics.push(diagnostic);
        false
    }

    /// The slot a name expression reads, when it reads a resource at all.
    fn resource_slot(&mut self, expr: ExprId) -> Option<u32> {
        if !self.tables.resource_exprs.contains_key(&expr) {
            return None;
        }
        match self.tables.name_res.get(&expr) {
            Some(NameRes::Local(slot)) => Some(*slot),
            Some(NameRes::Capture(_)) => {
                // A closure runs somewhere else and captures data; a resource
                // is the one thing there is only one of. `spawn e` is a closure
                // too, but nobody wrote one, so it gets its own words.
                let (message, help) = if self.in_spawn {
                    (
                        "a spawned task cannot take a resource with it",
                        "a task's captures are copies — end the resource before spawning, or send what it holds over a channel",
                    )
                } else {
                    (
                        "a closure cannot capture a resource",
                        "pass it in as an argument instead, so the move is written down",
                    )
                };
                self.diagnostics.push(
                    Diagnostic::error("resource-captured", self.ast.expr(expr).span, message)
                        .with_fixit(
                            help,
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                );
                None
            }
            _ => None,
        }
    }

    /// Declares whatever a pattern binds that carries a resource. Taking a
    /// resource apart is how it ends, so the pieces are linear too.
    fn bind_pattern(&mut self, pat: ast::PatId) {
        if let Some(bare) = self.tables.resource_pats.get(&pat).copied() {
            match self.tables.pat_res.get(&pat) {
                Some(PatRes::Binding(slot)) => {
                    let slot = *slot;
                    self.declare(slot, self.ast.pat(pat).span, bare);
                }
                // A `_` here matches a resource and lets it go: unwrapping is
                // the only way to know what to end.
                _ if matches!(
                    self.ast.pat(pat).kind,
                    ast::PatKind::Wildcard(_) | ast::PatKind::Missing
                ) =>
                {
                    self.discarded(self.ast.pat(pat).span)
                }
                _ => {}
            }
        }
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Tuple(elems) | ast::PatKind::Or(elems) => {
                for elem in elems {
                    self.bind_pattern(elem);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in &args.args {
                    self.bind_pattern(arg.pat);
                }
            }
            _ => {}
        }
    }

    fn discarded(&mut self, at: Span) {
        self.diagnostics.push(
            Diagnostic::error("resource-discarded", at, "a resource cannot be thrown away")
                .with_fixit(
                    "bind it and consume it — `close(it)` is the usual ending",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
        );
    }

    /// Walks something that may not run at all: whatever it moves is moved on
    /// one path only, which is neither usable nor droppable afterwards.
    fn maybe(&mut self, expr: ExprId) {
        let entry = self.state.clone();
        self.expr(expr);
        self.rejoin(entry);
    }

    fn rejoin(&mut self, entry: HashMap<u32, Status>) {
        let taken = std::mem::take(&mut self.state);
        self.state = merge(entry, taken);
    }

    /// A resource handed to a parameter that accepts *any* type would be
    /// copied, dropped or duplicated by a body that knows nothing about it.
    /// `Some`, `Ok` and `Err` are the sanctioned exceptions — they are how
    /// absence and failure are spelled ([crate::check::world::World::holds_resource]).
    fn generic_positions(&mut self, call: ExprId, receiver: Option<ExprId>, args: &[ast::Arg]) {
        let Some(res) = self.tables.call_res.get(&call).cloned() else {
            return;
        };
        let declared: Vec<Ty> = match res.target {
            CallTarget::Fn(id) => self
                .world
                .fn_info(id)
                .params
                .iter()
                .map(|p| p.ty.clone())
                .collect(),
            CallTarget::Builtin(id) => self.world.builtin(id).params.clone(),
            CallTarget::StructCtor(id) => self
                .world
                .struct_info(id)
                .fields
                .iter()
                .map(|(_, ty)| ty.clone())
                .collect(),
            CallTarget::Variant(id, index) => {
                if id == self.world.option || id == self.world.result {
                    return;
                }
                self.world.enum_info(id).variants[index as usize].1.clone()
            }
            CallTarget::Value => return,
        };
        for (param, ty) in declared.iter().enumerate() {
            if !mentions_param(ty) {
                continue;
            }
            let source = match res.args.get(param) {
                Some(crate::check::ArgSource::Receiver) => receiver,
                Some(crate::check::ArgSource::Given(index)) => {
                    args.get(*index as usize).map(|arg| arg.value)
                }
                _ => None,
            };
            let Some(source) = source else { continue };
            if !self.tables.resource_exprs.contains_key(&source) {
                continue;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-as-any",
                    self.ast.expr(source).span,
                    "a resource cannot be passed where any type is accepted",
                )
                .with_fixit(
                    "a generic body could copy or drop it — take the resource by its own type, or hand over what it holds instead",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
        }
    }

    // ---- expressions ----

    /// Walks an expression in value position: a resource name here moves.
    fn expr(&mut self, expr: ExprId) -> Flow {
        if let Some(slot) = self.resource_slot(expr) {
            let span = self.ast.expr(expr).span;
            self.take(slot, span);
            return Flow::Normal;
        }
        self.walk(expr)
    }

    /// Walks an expression that only looks at what it names.
    fn borrow(&mut self, expr: ExprId) -> Flow {
        if let Some(slot) = self.resource_slot(expr) {
            let span = self.ast.expr(expr).span;
            self.read(slot, span);
            return Flow::Normal;
        }
        self.walk(expr)
    }

    fn walk(&mut self, expr: ExprId) -> Flow {
        let span = self.ast.expr(expr).span;
        match self.ast.expr(expr).kind.clone() {
            ExprKind::Missing
            | ExprKind::EmptyCollection { .. }
            | ExprKind::Hole
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => Flow::Normal,
            ExprKind::Str(parts) => {
                for part in &parts {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        self.expr(*expr);
                    }
                }
                Flow::Normal
            }
            ExprKind::Field { base, .. } => {
                if self.tables.resource_exprs.contains_key(&expr) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "resource-field",
                            span,
                            "a resource field cannot be taken out on its own",
                        )
                        .with_fixit(
                            "move the whole value instead — a resource is unique, and so is every resource inside it",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                self.borrow(base)
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                if self.receiver_borrows(expr) {
                    self.borrow(base);
                } else {
                    self.expr(base);
                }
                // `?.` skips the whole call when the receiver is `None`.
                if optional {
                    let entry = self.state.clone();
                    self.args(&args);
                    self.rejoin(entry);
                } else {
                    self.args(&args);
                }
                self.generic_positions(expr, Some(base), &args);
                Flow::Normal
            }
            ExprKind::Call { callee, args } => {
                self.borrow(callee);
                self.args(&args);
                self.generic_positions(expr, None, &args);
                Flow::Normal
            }
            ExprKind::Index { base, index } => {
                self.borrow(base);
                self.expr(index);
                Flow::Normal
            }
            ExprKind::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
                Flow::Normal
            }
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { op, lhs, rhs } => {
                self.expr(lhs);
                // `&&`, `||` and `??` may never reach their right side, so a
                // move there is a move on one path only.
                match op {
                    ast::BinOp::And | ast::BinOp::Or | ast::BinOp::OrElse => self.maybe(rhs),
                    _ => {
                        self.expr(rhs);
                    }
                }
                Flow::Normal
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.expr(cond);
                let entry = self.state.clone();
                let then_flow = self.expr(then_branch);
                let then_state = std::mem::replace(&mut self.state, entry);
                let else_flow = match else_branch {
                    Some(branch) => self.expr(branch),
                    None => Flow::Normal,
                };
                self.join(then_state, then_flow, else_flow)
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                let entry = self.state.clone();
                let mut merged: Option<HashMap<u32, Status>> = None;
                let mut flow = Flow::Diverged;
                for arm in &arms {
                    self.state = entry.clone();
                    self.open_block();
                    self.bind_pattern(arm.pat);
                    if let Some(guard) = arm.guard {
                        let outer = std::mem::replace(&mut self.in_guard, true);
                        self.expr(guard);
                        self.in_guard = outer;
                    }
                    let arm_flow = self.expr(arm.body);
                    self.leave_block(arm_flow);
                    if arm_flow == Flow::Diverged {
                        continue;
                    }
                    flow = Flow::Normal;
                    let taken = self.state.clone();
                    merged = Some(match merged {
                        Some(other) => merge(other, taken),
                        None => taken,
                    });
                }
                self.state = merged.unwrap_or(entry);
                flow
            }
            ExprKind::Block(block) => {
                self.open_block();
                let mut flow = Flow::Normal;
                for stmt in &block.stmts {
                    if self.stmt(stmt) == Flow::Diverged {
                        flow = Flow::Diverged;
                        break;
                    }
                }
                if flow == Flow::Normal
                    && let Some(tail) = block.tail
                {
                    flow = self.expr(tail);
                }
                self.leave_block(flow);
                flow
            }
            ExprKind::Closure { body, .. } => {
                // A closure runs somewhere else: whatever it captures, it
                // captures as data, and a resource is not data.
                // Slots are numbered per body, so the enclosing body's tables
                // would mean something else in here.
                let outer = std::mem::take(&mut self.state);
                let blocks = std::mem::take(&mut self.blocks);
                let closes = std::mem::take(&mut self.closes);
                let floors = std::mem::take(&mut self.loop_floors);
                let closing = self.closing.take();
                self.open_block();
                let flow = self.expr(body);
                self.leave_block(flow);
                self.state = outer;
                self.blocks = blocks;
                self.closes = closes;
                self.loop_floors = floors;
                self.closing = closing;
                Flow::Normal
            }
            ExprKind::Break | ExprKind::Continue => {
                // A jump out of a loop leaves the loop, not the function: what
                // is live above it is still live afterwards.
                let floor = self.loop_floors.last().copied().unwrap_or(0);
                self.record_drops(span, floor);
                Flow::Diverged
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
                self.record_drops(span, 0);
                Flow::Diverged
            }
            ExprKind::Try(inner) => {
                self.expr(inner);
                // `try` leaves the function on its `Err`, so it owes the same
                // cleanup a `return` does.
                self.record_drops(span, 0);
                Flow::Normal
            }
            ExprKind::Spawn(thunk) => {
                let outer = std::mem::replace(&mut self.in_spawn, true);
                let flow = self.walk(thunk);
                self.in_spawn = outer;
                flow
            }
            ExprKind::Scope(body) => self.expr(body),
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for item in &items {
                    self.expr(*item);
                }
                Flow::Normal
            }
            ExprKind::MapLit(pairs) => {
                for (key, value) in &pairs {
                    self.expr(*key);
                    self.expr(*value);
                }
                Flow::Normal
            }
        }
    }

    /// Arguments in source order; `&x` looks without taking.
    fn args(&mut self, args: &[ast::Arg]) {
        for arg in args {
            if arg.is_ref {
                self.borrow(arg.value);
            } else {
                self.expr(arg.value);
            }
        }
    }

    /// Whether a dot-call's receiver goes in by reference.
    fn receiver_borrows(&self, expr: ExprId) -> bool {
        let Some(res) = self.tables.call_res.get(&expr) else {
            return false;
        };
        match res.target {
            CallTarget::Fn(id) => self
                .world
                .fn_info(id)
                .params
                .first()
                .is_some_and(|p| p.inout),
            CallTarget::Builtin(id) => self.world.builtin(id).first_inout,
            CallTarget::Value => true,
            _ => false,
        }
    }

    fn join(&mut self, then_state: HashMap<u32, Status>, then_flow: Flow, else_flow: Flow) -> Flow {
        match (then_flow, else_flow) {
            (Flow::Diverged, Flow::Diverged) => Flow::Diverged,
            (Flow::Diverged, Flow::Normal) => Flow::Normal,
            (Flow::Normal, Flow::Diverged) => {
                self.state = then_state;
                Flow::Normal
            }
            (Flow::Normal, Flow::Normal) => {
                let taken = std::mem::take(&mut self.state);
                self.state = merge(then_state, taken);
                Flow::Normal
            }
        }
    }

    // ---- statements ----

    fn stmt(&mut self, stmt: &ast::Stmt) -> Flow {
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                self.expr(*value);
                if let Some(id) = self.tables.resource_exprs.get(value).copied() {
                    match self.tables.pat_res.get(target) {
                        Some(PatRes::Binding(slot)) => {
                            let slot = *slot;
                            self.declare(slot, self.ast.pat(*target).span, id);
                        }
                        // `let _ = ...` is how an ordinary value is discarded;
                        // a resource is the one thing that cannot be.
                        _ => self.discarded(self.ast.pat(*target).span),
                    }
                }
                Flow::Normal
            }
            StmtKind::Assign { target, value, .. } => {
                self.expr(*value);
                self.assign_target(*target, self.tables.resource_exprs.contains_key(value));
                Flow::Normal
            }
            StmtKind::Expr(expr) => self.expr(*expr),
            StmtKind::For(loop_) => {
                self.for_loop(loop_);
                Flow::Normal
            }
            StmtKind::Assert { cond, message } => {
                self.expr(*cond);
                // The message is built only when the assertion fails.
                if let Some(message) = message {
                    self.maybe(*message);
                }
                Flow::Normal
            }
        }
    }

    fn assign_target(&mut self, target: ExprId, gives_resource: bool) {
        let span = self.ast.expr(target).span;
        if let Some(NameRes::Local(slot)) = self.tables.name_res.get(&target).copied() {
            match self.state.get(&slot) {
                Some(Status::Live { .. }) | Some(Status::Maybe { .. }) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "resource-overwritten",
                            span,
                            "this would overwrite a resource that is still live",
                        )
                        .with_fixit(
                            "consume the one it holds before giving it another",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                Some(Status::Moved { .. }) if gives_resource => {
                    self.state.insert(slot, Status::Live { name: span });
                }
                _ => {}
            }
            return;
        }
        // `a.b = v`, `xs[i] = v`: the place is reached through its root.
        match self.ast.expr(target).kind.clone() {
            ExprKind::Field { base, .. } => {
                self.borrow(base);
            }
            ExprKind::Index { base, index } => {
                self.borrow(base);
                self.expr(index);
            }
            ExprKind::Tuple(targets) => {
                for target in targets {
                    self.assign_target(target, false);
                }
            }
            _ => {}
        }
    }

    fn for_loop(&mut self, loop_: &ast::ForLoop) {
        let (body, before) = match loop_ {
            ast::ForLoop::Iter { iterable, body, .. } => {
                self.expr(*iterable);
                (*body, self.state.clone())
            }
            ast::ForLoop::While { cond, body } => {
                self.expr(*cond);
                (*body, self.state.clone())
            }
            ast::ForLoop::Infinite { body } => (*body, self.state.clone()),
        };
        self.loop_floors.push(self.blocks.len());
        self.expr(body);
        self.loop_floors.pop();
        // A move inside a loop body would happen again on the next turn.
        let mut after = before.clone();
        for (slot, status) in &before {
            if !matches!(status, Status::Live { .. }) {
                continue;
            }
            let moved = match self.state.get(slot) {
                Some(Status::Moved { at }) | Some(Status::Maybe { at }) => *at,
                _ => continue,
            };
            // Reporting it once is enough: leave it moved so the end of the
            // scope does not say the same thing a second way.
            after.insert(*slot, Status::Moved { at: moved });
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-moved-in-loop",
                    moved,
                    "this resource is moved inside a loop, so the next turn would move it again",
                )
                .with_fixit(
                    "move it after the loop, or create it inside the loop",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
        }
        self.state = after;
    }
}

/// Two paths meeting: a slot gone on one side and not the other is `Maybe`,
/// which is neither usable nor droppable.
fn merge(a: HashMap<u32, Status>, b: HashMap<u32, Status>) -> HashMap<u32, Status> {
    let mut out = a;
    for (slot, right) in b {
        let combined = match (out.get(&slot).copied(), right) {
            (None, right) => right,
            (Some(Status::Live { name }), Status::Live { .. }) => Status::Live { name },
            (Some(Status::Moved { at }), Status::Moved { .. }) => Status::Moved { at },
            (Some(Status::Moved { at }), _) | (Some(_), Status::Moved { at }) => {
                Status::Maybe { at }
            }
            (Some(Status::Borrowed), _) | (_, Status::Borrowed) => Status::Borrowed,
            (Some(Status::Maybe { at }), _) => Status::Maybe { at },
            (Some(Status::Live { .. }), Status::Maybe { at }) => Status::Maybe { at },
        };
        out.insert(slot, combined);
    }
    out
}

/// Whether a declared type mentions a type parameter anywhere: a position that
/// accepts any type accepts one it cannot reason about.
fn mentions_param(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) => true,
        Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Task(inner) | Ty::Chan(inner) => {
            mentions_param(inner)
        }
        Ty::Map(key, value) => mentions_param(key) || mentions_param(value),
        Ty::Tuple(elems) => elems.iter().any(mentions_param),
        Ty::Fn(params, ret) => params.iter().any(mentions_param) || mentions_param(ret),
        Ty::Struct(_, args) | Ty::Enum(_, args) => args.iter().any(mentions_param),
        _ => false,
    }
}
