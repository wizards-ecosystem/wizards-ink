//! Structural linearity and the cleanup plans for every exit.
//!
//! A type is linear when it may contain a declared `resource`. This pass tracks
//! whole and partial moves, then records reverse-lexical structural cleanup for
//! normal exits, jumps, and panic unwind ([ADR-0082]). Branches join ownership
//! state; a value moved on only some paths becomes unavailable on every path.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ast::{self, ExprId, ExprKind, StmtKind};
use crate::check::types::{FnId, ModuleId, StructId, Ty};
use crate::check::world::World;
use crate::check::{CallTarget, ModuleTables, NameRes, PatRes};
use crate::diagnostics::{Diagnostic, Label};
use crate::span::Span;

/// One live binding a scope exit cleans structurally.
#[derive(Clone, Debug)]
pub struct Drop {
    pub slot: u32,
    pub moved: Vec<Vec<u32>>,
    pub ty: Ty,
}

/// What every scope exit cleans, keyed by the expression that leaves it.
pub type Drops = HashMap<Span, Vec<Drop>>;

#[derive(Clone, Debug)]
struct Status {
    name: Span,
    ty: Ty,
    ownership: Ownership,
}

#[derive(Clone, Debug)]
enum Ownership {
    Live {
        moved: BTreeMap<Vec<u32>, Span>,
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
    /// The path jumps to the innermost loop's next turn.
    Continue,
    /// The path leaves the innermost loop.
    Break,
    /// The path leaves the function.
    Return,
}

impl Flow {
    fn diverges(self) -> bool {
        self != Flow::Normal
    }

    /// The livelier of two branch flows: staying beats re-entering the loop,
    /// which beats leaving it, which beats leaving the function.
    fn join(self, other: Flow) -> Flow {
        let rank = |flow| match flow {
            Flow::Normal => 0,
            Flow::Continue => 1,
            Flow::Break => 2,
            Flow::Return => 3,
        };
        if rank(self) <= rank(other) {
            self
        } else {
            other
        }
    }
}

#[derive(Clone, Copy)]
enum PlaceRoot {
    Local(u32),
    Capture,
}

fn overlaps(left: &[u32], right: &[u32]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

/// Checks every function and test body in the program.
pub fn check(world: &World, modules: &[(String, &ast::Module)], tables: &mut [ModuleTables]) {
    allocate_temps(world, modules, tables);
    for index in 0..world.fns.len() {
        let info = &world.fns[index];
        let ast = module_ast(modules, info.module);
        let mut walk = Walk::new(world, ast, tables_of(tables, info.module));
        walk.enter_fn(FnId(index as u32));
        let flow = walk.expr(info.body);
        walk.leave_block(flow, ast.expr(info.body).span, Some(info.body));
        let (found, drops) = walk.finish();
        let table = tables_mut(tables, info.module);
        table.diagnostics.extend(found);
        table.drops.extend(drops.0);
        table.unwind_drops.extend(drops.1);
    }
    for info in &world.tests {
        let ast = module_ast(modules, info.module);
        let mut walk = Walk::new(world, ast, tables_of(tables, info.module));
        walk.open_block();
        let flow = walk.expr(info.body);
        walk.leave_block(flow, ast.expr(info.body).span, Some(info.body));
        let (found, drops) = walk.finish();
        let table = tables_mut(tables, info.module);
        table.diagnostics.extend(found);
        table.drops.extend(drops.0);
        table.unwind_drops.extend(drops.1);
    }
}

fn allocate_temps(world: &World, modules: &[(String, &ast::Module)], tables: &mut [ModuleTables]) {
    for info in &world.fns {
        let ast = module_ast(modules, info.module);
        allocate_body_temps(ast, tables_mut(tables, info.module), info.body, info.body);
    }
    for info in &world.tests {
        let ast = module_ast(modules, info.module);
        allocate_body_temps(ast, tables_mut(tables, info.module), info.body, info.body);
    }
}

fn allocate_body_temps(
    ast: &ast::Module,
    tables: &mut ModuleTables,
    info_key: ExprId,
    body: ExprId,
) {
    let mut expressions = Vec::new();
    collect_body_exprs(ast, body, &mut expressions);
    for expr in expressions {
        let Some(ty) = tables.linear_exprs.get(&expr).cloned() else {
            continue;
        };
        if tables.linear_temps.contains_key(&expr) {
            continue;
        }
        let info = tables
            .bodies
            .get_mut(&info_key)
            .expect("the checker records every body before linear analysis");
        let slot = info.slots;
        info.slots += 1;
        info.slot_tys.push(ty);
        tables.linear_temps.insert(expr, slot);
    }

    let closures: Vec<(ExprId, ExprId)> = expressions_including_closures(ast, body)
        .into_iter()
        .filter_map(|expr| match ast.expr(expr).kind {
            ExprKind::Closure { body, .. } => Some((expr, body)),
            _ => None,
        })
        .collect();
    for (closure, closure_body) in closures {
        allocate_body_temps(ast, tables, closure, closure_body);
    }
}

fn expressions_including_closures(ast: &ast::Module, root: ExprId) -> Vec<ExprId> {
    let mut found = Vec::new();
    collect_body_exprs(ast, root, &mut found);
    found
}

fn collect_body_exprs(ast: &ast::Module, expr: ExprId, found: &mut Vec<ExprId>) {
    found.push(expr);
    match ast.expr(expr).kind.clone() {
        ExprKind::Missing
        | ExprKind::Hole
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_)
        | ExprKind::Closure { .. } => {}
        ExprKind::Return(value) => {
            if let Some(value) = value {
                collect_body_exprs(ast, value, found);
            }
        }
        ExprKind::Str(parts) => {
            for part in parts {
                if let ast::StrPart::Hole { expr, .. } = part {
                    collect_body_exprs(ast, expr, found);
                }
            }
        }
        ExprKind::Field { base, .. }
        | ExprKind::Unary { operand: base, .. }
        | ExprKind::Try(base)
        | ExprKind::Spawn(base)
        | ExprKind::Scope { body: base, .. } => collect_body_exprs(ast, base, found),
        ExprKind::MethodCall { base, args, .. } => {
            collect_body_exprs(ast, base, found);
            for arg in args {
                collect_body_exprs(ast, arg.value, found);
            }
        }
        ExprKind::Call { callee, args, .. } => {
            collect_body_exprs(ast, callee, found);
            for arg in args {
                collect_body_exprs(ast, arg.value, found);
            }
        }
        ExprKind::Index { base, index }
        | ExprKind::Range {
            start: base,
            end: index,
            ..
        }
        | ExprKind::Binary {
            lhs: base,
            rhs: index,
            ..
        } => {
            collect_body_exprs(ast, base, found);
            collect_body_exprs(ast, index, found);
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_body_exprs(ast, cond, found);
            collect_body_exprs(ast, then_branch, found);
            if let Some(else_branch) = else_branch {
                collect_body_exprs(ast, else_branch, found);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_body_exprs(ast, scrutinee, found);
            for arm in arms {
                if let Some(guard) = arm.guard {
                    collect_body_exprs(ast, guard, found);
                }
                collect_body_exprs(ast, arm.body, found);
            }
        }
        ExprKind::Block(block) => {
            for stmt in block.stmts {
                match stmt.kind {
                    StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } => {
                        collect_body_exprs(ast, value, found);
                    }
                    StmtKind::Expr(expr) => collect_body_exprs(ast, expr, found),
                    StmtKind::Loop(loop_) => match loop_ {
                        ast::LoopKind::Iter { iterable, body, .. } => {
                            collect_body_exprs(ast, iterable, found);
                            collect_body_exprs(ast, body, found);
                        }
                        ast::LoopKind::While {
                            condition: cond,
                            body,
                        } => {
                            collect_body_exprs(ast, cond, found);
                            collect_body_exprs(ast, body, found);
                        }
                        ast::LoopKind::Infinite { body } => {
                            collect_body_exprs(ast, body, found);
                        }
                    },
                    StmtKind::Assert { cond, message } => {
                        collect_body_exprs(ast, cond, found);
                        if let Some(message) = message {
                            collect_body_exprs(ast, message, found);
                        }
                    }
                }
            }
            if let Some(tail) = block.tail {
                collect_body_exprs(ast, tail, found);
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => {
            for item in items {
                collect_body_exprs(ast, item, found);
            }
        }
        ExprKind::MapLit(entries) => {
            for (key, value) in entries {
                collect_body_exprs(ast, key, found);
                collect_body_exprs(ast, value, found);
            }
        }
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
    drops: Drops,
    unwind_drops: Drops,
    /// The resource this body is the `close` of, so it cannot abandon its own
    /// argument to itself.
    closing: Option<StructId>,
    /// Cleanup floors for `break` and `continue` in each enclosing loop.
    loop_floors: Vec<(usize, usize)>,
    /// The ownership state at each `break` of the enclosing loops, so a loop
    /// exit joins what its break paths left behind.
    break_states: Vec<Vec<HashMap<u32, Status>>>,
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
            drops: HashMap::new(),
            unwind_drops: HashMap::new(),
            closing: None,
            loop_floors: Vec::new(),
            break_states: Vec::new(),
            in_guard: false,
            in_spawn: false,
        }
    }

    fn finish(self) -> (Vec<Diagnostic>, (Drops, Drops)) {
        (self.diagnostics, (self.drops, self.unwind_drops))
    }

    /// A function's parameters live in the body's own scope: taking a resource
    /// by value is taking ownership, so the body has to consume it.
    fn enter_fn(&mut self, id: FnId) {
        self.open_block();
        let info = self.world.fn_info(id);
        let owned_bare: Vec<(StructId, Span)> = info
            .params
            .iter()
            .filter_map(|p| match &p.ty {
                Ty::Struct(owner, _) if !p.inout && self.world.struct_info(*owner).is_resource => {
                    Some((*owner, p.span))
                }
                _ => None,
            })
            .collect();
        if let Some((owner, _)) = owned_bare.first()
            && self.world.struct_info(*owner).close == Some(id)
        {
            self.closing = Some(*owner);
        }
        for (slot, param) in info.params.iter().enumerate() {
            if param.inout && self.world.is_linear(info.module, &param.ty, &info.bounds) {
                let slot = slot as u32;
                self.state.insert(
                    slot,
                    Status {
                        name: param.span,
                        ty: param.ty.clone(),
                        ownership: Ownership::Borrowed,
                    },
                );
                // In the block, so an unwind plan can find it: a frame that
                // panics never writes back, so it owns what it took ([R-CALL]).
                self.blocks.last_mut().expect("a block").push(slot);
            } else {
                self.bind_pattern(param.pattern);
            }
        }
    }

    fn open_block(&mut self) {
        self.blocks.push(Vec::new());
    }

    fn declare(&mut self, slot: u32, name: Span, ty: Ty) {
        let block = self.blocks.len().checked_sub(1).expect("a block");
        self.declare_in(block, slot, name, ty);
    }

    fn declare_in(&mut self, block: usize, slot: u32, name: Span, ty: Ty) {
        if self.state.contains_key(&slot) {
            return;
        }
        self.state.insert(
            slot,
            Status {
                name,
                ty,
                ownership: Ownership::Live {
                    moved: BTreeMap::new(),
                },
            },
        );
        self.blocks[block].push(slot);
    }

    fn own_result(&mut self, expr: ExprId, flow: Flow) {
        if flow.diverges() {
            return;
        }
        let Some(slot) = self.tables.linear_temps.get(&expr).copied() else {
            return;
        };
        let ty = self.tables.linear_exprs[&expr].clone();
        self.declare(slot, self.ast.expr(expr).span, ty);
    }

    fn consume_result(&mut self, expr: ExprId) {
        let Some(slot) = self.tables.linear_temps.get(&expr).copied() else {
            return;
        };
        if matches!(
            self.state.get(&slot).map(|status| &status.ownership),
            Some(Ownership::Live { .. })
        ) {
            self.take_path(slot, Vec::new(), self.ast.expr(expr).span);
        }
    }

    fn discard_result(&mut self, expr: ExprId, at: Span) {
        let Some(slot) = self.tables.linear_temps.get(&expr).copied() else {
            return;
        };
        self.discard_slots(&[slot], at);
    }

    fn discard_pattern(&mut self, pat: ast::PatId, at: Span) {
        let mut slots = Vec::new();
        self.pattern_wildcards(pat, &mut slots);
        self.discard_slots(&slots, at);
    }

    fn pattern_wildcards(&self, pat: ast::PatId, slots: &mut Vec<u32>) {
        match self.ast.pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) => {
                if self.tables.linear_pats.contains_key(&pat)
                    && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat)
                {
                    slots.push(*slot);
                }
            }
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                for part in parts {
                    self.pattern_wildcards(part, slots);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in args.args {
                    self.pattern_wildcards(arg.pat, slots);
                }
            }
            _ => {}
        }
    }

    fn discard_slots(&mut self, slots: &[u32], at: Span) {
        let mut drops = Vec::new();
        for slot in slots {
            let Some(status) = self.state.get(slot) else {
                continue;
            };
            let Ownership::Live { moved } = &status.ownership else {
                continue;
            };
            if *slot == 0 && self.closing.is_some() {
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
                continue;
            }
            drops.push(Drop {
                slot: *slot,
                moved: moved.keys().cloned().collect(),
                ty: status.ty.clone(),
            });
        }
        drops.reverse();
        if !drops.is_empty() {
            self.drops.entry(at).or_default().extend(drops);
        }
        for slot in slots {
            if let Some(status) = self.state.get_mut(slot)
                && matches!(status.ownership, Ownership::Live { .. })
            {
                status.ownership = Ownership::Moved { at };
            }
        }
    }

    /// What a path leaving here abandons: every live resource in scope, in
    /// reverse declaration order, so the newest goes first.
    fn record_drops(&mut self, at: Span, floor: usize) {
        self.record_drops_except(at, floor, &HashSet::new());
    }

    fn record_drops_except(
        &mut self,
        at: Span,
        floor: usize,
        excluded: &HashSet<u32>,
    ) -> HashSet<u32> {
        let mut live = Vec::new();
        let mut own_argument = false;
        for block in &self.blocks[floor..] {
            for slot in block {
                if excluded.contains(slot) {
                    continue;
                }
                match self.state.get(slot).map(|status| &status.ownership) {
                    Some(Ownership::Live { moved }) => {
                        own_argument |= *slot == 0 && self.closing.is_some();
                        live.push(Drop {
                            slot: *slot,
                            moved: moved.keys().cloned().collect(),
                            ty: self.state[slot].ty.clone(),
                        });
                    }
                    Some(Ownership::Maybe { at }) => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "resource-not-consumed",
                                *at,
                                "a linear value is moved on some paths and not others",
                            )
                            .with_fixit(
                                "move it on every path, or move the consuming operation outside the branch",
                                Vec::new(),
                                crate::diagnostics::Applicability::MaybeIncorrect,
                            ),
                        );
                        return HashSet::new();
                    }
                    _ => {}
                }
            }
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
            return HashSet::new();
        }
        live.reverse();
        let slots = live.iter().map(|drop| drop.slot).collect();
        if !live.is_empty() {
            self.drops.entry(at).or_default().extend(live);
        }
        slots
    }

    fn record_unwind(&mut self, at: Span) {
        self.record_unwind_except(at, &HashSet::new());
    }

    fn record_unwind_except(&mut self, at: Span, excluded: &HashSet<u32>) {
        let mut live = Vec::new();
        for block in &self.blocks {
            for slot in block {
                if excluded.contains(slot) || (*slot == 0 && self.closing.is_some()) {
                    continue;
                }
                let Some(status) = self.state.get(slot) else {
                    continue;
                };
                let live_moves = match &status.ownership {
                    Ownership::Live { moved } => Some(moved.keys().cloned().collect()),
                    // A taken `inout` value is not written back on this path,
                    // so the frame that took it closes it ([R-CALL] step 6).
                    Ownership::Borrowed => Some(Vec::new()),
                    _ => None,
                };
                if let Some(moved) = live_moves {
                    live.push(Drop {
                        slot: *slot,
                        moved,
                        ty: status.ty.clone(),
                    });
                }
            }
        }
        live.reverse();
        if live.is_empty() {
            self.unwind_drops.remove(&at);
        } else {
            self.unwind_drops.insert(at, live);
        }
    }

    /// A non-local exit has already recorded every scope it crosses; a normal
    /// exit records this scope here. The outgoing value leaves with the block,
    /// so neither cleanup table may claim it.
    fn leave_block(&mut self, flow: Flow, at: Span, outgoing: Option<ExprId>) {
        if flow == Flow::Normal {
            let excluded: HashSet<u32> = outgoing
                .and_then(|expr| self.tables.linear_temps.get(&expr).copied())
                .into_iter()
                .collect();
            let mut covered = self.record_drops_except(at, self.blocks.len() - 1, &excluded);
            covered.extend(excluded);
            self.record_unwind_except(at, &covered);
        }
        let slots = self.blocks.pop().expect("a block");
        for slot in slots {
            self.state.remove(&slot);
        }
    }

    // ---- uses ----

    fn take_path(&mut self, slot: u32, path: Vec<u32>, span: Span) {
        let Some(status) = self.state.get(&slot) else {
            return;
        };
        if !path.is_empty() && self.world.is_resource(&status.ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-field",
                    span,
                    "a declared resource is one linear leaf; its fields cannot be moved out separately",
                )
                .with_fixit(
                    "consume the whole resource, usually by pattern matching inside its `close`",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        if matches!(status.ownership, Ownership::Borrowed) {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-moved-out-of-borrow",
                    span,
                    "an `inout` linear value belongs to the caller and cannot be given away",
                )
                .with_fixit(
                    "take it by value if this function is meant to consume it",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        if self.in_guard {
            self.diagnostics.push(
                Diagnostic::error(
                    "resource-moved-in-guard",
                    span,
                    "a `match` guard cannot move a linear value: it runs on arms that are not taken",
                )
                .with_fixit(
                    "test something that does not consume it, and move it inside the arm",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
            return;
        }
        let conflict = match &status.ownership {
            Ownership::Moved { at } => Some(("this linear value was already moved", *at)),
            Ownership::Maybe { at } => Some(("this linear value may already have been moved", *at)),
            Ownership::Live { moved } => moved
                .iter()
                .find(|(other, _)| overlaps(&path, other))
                .map(|(_, at)| ("this part of the value was already moved", *at)),
            Ownership::Borrowed => unreachable!(),
        };
        if let Some((message, at)) = conflict {
            self.move_error(span, at, message);
            self.state.get_mut(&slot).expect("known slot").ownership =
                Ownership::Moved { at: span };
            return;
        }
        let status = self.state.get_mut(&slot).expect("live slot");
        if path.is_empty() {
            status.ownership = Ownership::Moved { at: span };
        } else if let Ownership::Live { moved } = &mut status.ownership {
            moved.insert(path, span);
        }
    }

    fn read_path(&mut self, slot: u32, path: &[u32], span: Span) {
        let conflict = match self.state.get(&slot).map(|status| &status.ownership) {
            Some(Ownership::Moved { at }) => Some(("this linear value was already moved", *at)),
            Some(Ownership::Maybe { at }) => {
                Some(("this linear value may already have been moved", *at))
            }
            Some(Ownership::Live { moved }) => moved
                .iter()
                .find(|(other, _)| overlaps(path, other))
                .map(|(_, at)| ("this part of the value was already moved", *at)),
            _ => None,
        };
        if let Some((message, at)) = conflict {
            self.move_error(span, at, message);
        }
    }

    fn move_error(&mut self, span: Span, at: Span, message: &str) {
        let mut diagnostic = Diagnostic::error("use-after-move", span, message);
        diagnostic.labels.push(Label {
            span: at,
            message: "moved here".to_string(),
        });
        diagnostic.fixits.push(crate::diagnostics::FixIt {
            message: "a linear value is not copyable — use it before the move, or have the callee give it back".to_string(),
            edits: Vec::new(),
            applicability: crate::diagnostics::Applicability::MaybeIncorrect,
        });
        self.diagnostics.push(diagnostic);
    }

    fn place(&self, expr: ExprId) -> Option<(PlaceRoot, Vec<u32>)> {
        match self.ast.expr(expr).kind {
            ExprKind::Name(_) => match self.tables.name_res.get(&expr) {
                Some(NameRes::Local(slot)) => Some((PlaceRoot::Local(*slot), Vec::new())),
                Some(NameRes::Capture(_)) => Some((PlaceRoot::Capture, Vec::new())),
                _ => None,
            },
            ExprKind::Field {
                base,
                optional: false,
                ..
            } => {
                let (root, mut path) = self.place(base)?;
                path.push(*self.tables.field_res.get(&expr)?);
                Some((root, path))
            }
            _ => None,
        }
    }

    fn linear_place(&mut self, expr: ExprId) -> Option<(u32, Vec<u32>)> {
        if !self.tables.linear_exprs.contains_key(&expr) {
            return None;
        }
        match self.place(expr) {
            Some((PlaceRoot::Local(slot), path)) => Some((slot, path)),
            Some((PlaceRoot::Capture, _)) => {
                let (message, help) = if self.in_spawn {
                    (
                        "a spawned task cannot take a linear value with it",
                        "a task's captures are copies — consume the value before spawning, or send data over a channel",
                    )
                } else {
                    (
                        "a closure cannot capture a linear value",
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
        if let Some(ty) = self.tables.linear_pats.get(&pat).cloned()
            && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat)
        {
            let slot = *slot;
            self.declare(slot, self.ast.pat(pat).span, ty);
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

    fn bind_borrowed(&mut self, pat: ast::PatId) {
        let Some(ty) = self.tables.linear_pats.get(&pat).cloned() else {
            return;
        };
        let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat) else {
            return;
        };
        let slot = *slot;
        self.state.insert(
            slot,
            Status {
                name: self.ast.pat(pat).span,
                ty,
                ownership: Ownership::Borrowed,
            },
        );
        self.blocks.last_mut().expect("a block").push(slot);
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

    // ---- expressions ----

    /// Walks an expression in value position: a linear place here moves.
    fn expr(&mut self, expr: ExprId) -> Flow {
        if let Some((slot, path)) = self.linear_place(expr) {
            let span = self.ast.expr(expr).span;
            self.take_path(slot, path, span);
            self.record_unwind(span);
            self.own_result(expr, Flow::Normal);
            return Flow::Normal;
        }
        let flow = self.walk(expr);
        self.own_result(expr, flow);
        flow
    }

    /// Walks an expression that only looks at what it names.
    fn borrow(&mut self, expr: ExprId) -> Flow {
        if let Some((slot, path)) = self.linear_place(expr) {
            let span = self.ast.expr(expr).span;
            self.read_path(slot, &path, span);
            self.record_unwind(span);
            return Flow::Normal;
        }
        let flow = self.walk(expr);
        self.own_result(expr, flow);
        flow
    }

    fn walk(&mut self, expr: ExprId) -> Flow {
        let span = self.ast.expr(expr).span;
        let flow = match self.ast.expr(expr).kind.clone() {
            ExprKind::Missing
            | ExprKind::Hole
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => Flow::Normal,
            ExprKind::Str(parts) => {
                for part in &parts {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        self.expr(*expr);
                        self.consume_result(*expr);
                    }
                }
                Flow::Normal
            }
            ExprKind::Field { base, .. } => {
                let place = self.place(expr);
                if self.tables.linear_exprs.contains_key(&expr) && place.is_none() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "linear-element-copy",
                            span,
                            "this field access cannot transfer its linear result out of the containing value",
                        )
                        .with_fixit(
                            "bind the containing value, then move a direct field, or decompose it with a pattern",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                    self.borrow(base);
                } else if let Some((PlaceRoot::Local(slot), path)) = place {
                    self.read_path(slot, &path, span);
                } else {
                    self.borrow(base);
                }
                self.discard_result(base, span);
                Flow::Normal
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
                    self.consume_args(&args);
                    self.rejoin(entry);
                } else {
                    self.args(&args);
                    self.consume_args(&args);
                }
                if !self.receiver_borrows(expr) {
                    self.consume_result(base);
                } else {
                    self.discard_result(base, span);
                }
                Flow::Normal
            }
            ExprKind::Call { callee, args, .. } => {
                self.borrow(callee);
                self.args(&args);
                self.consume_args(&args);
                self.discard_result(callee, span);
                Flow::Normal
            }
            ExprKind::Index { base, index } => {
                let linear = self.tables.linear_exprs.contains_key(&expr);
                let consuming_slice = linear
                    && matches!(
                        self.tables.index_kind.get(&expr),
                        Some(crate::check::IndexKind::ListSlice)
                    );
                if linear && !consuming_slice {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "linear-element-copy",
                            span,
                            "indexing would copy a linear element",
                        )
                        .with_fixit(
                            "consume it with `pop`, `remove`, or linear iteration",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                if consuming_slice {
                    self.expr(base);
                } else {
                    self.borrow(base);
                }
                self.expr(index);
                self.consume_result(index);
                if consuming_slice {
                    self.consume_result(base);
                } else {
                    self.discard_result(base, span);
                }
                Flow::Normal
            }
            ExprKind::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
                self.consume_result(start);
                self.consume_result(end);
                Flow::Normal
            }
            ExprKind::Unary { operand, .. } => {
                let flow = self.expr(operand);
                self.consume_result(operand);
                flow
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if matches!(
                    op,
                    ast::BinOp::Eq
                        | ast::BinOp::Ne
                        | ast::BinOp::Lt
                        | ast::BinOp::Le
                        | ast::BinOp::Gt
                        | ast::BinOp::Ge
                ) {
                    self.borrow(lhs);
                    self.borrow(rhs);
                    self.discard_result(lhs, span);
                    self.discard_result(rhs, span);
                } else {
                    self.expr(lhs);
                    // `&&`, `||` and `??` may never reach their right side, so
                    // a move there is a move on one path only.
                    match op {
                        ast::BinOp::And | ast::BinOp::Or | ast::BinOp::OrElse => self.maybe(rhs),
                        _ => {
                            self.expr(rhs);
                        }
                    }
                    self.consume_result(lhs);
                    self.consume_result(rhs);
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
                self.consume_result(then_branch);
                let then_state = std::mem::replace(&mut self.state, entry);
                let else_flow = match else_branch {
                    Some(branch) => {
                        let flow = self.expr(branch);
                        self.consume_result(branch);
                        flow
                    }
                    None => Flow::Normal,
                };
                self.join(then_state, then_flow, else_flow)
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                self.consume_result(scrutinee);
                let entry = self.state.clone();
                let mut merged: Option<HashMap<u32, Status>> = None;
                let mut flow = Flow::Return;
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
                    self.consume_result(arm.body);
                    self.leave_block(arm_flow, self.ast.expr(arm.body).span, None);
                    flow = flow.join(arm_flow);
                    if arm_flow.diverges() {
                        continue;
                    }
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
                    let found = self.stmt(stmt);
                    if found.diverges() {
                        flow = found;
                        break;
                    }
                }
                if flow == Flow::Normal
                    && let Some(tail) = block.tail
                {
                    flow = self.expr(tail);
                    self.consume_result(tail);
                }
                self.leave_block(flow, span, None);
                flow
            }
            ExprKind::Closure { params, body, .. } => {
                // A closure runs somewhere else: whatever it captures, it
                // captures as data, and a resource is not data.
                // Slots are numbered per body, so the enclosing body's tables
                // would mean something else in here.
                let outer = std::mem::take(&mut self.state);
                let blocks = std::mem::take(&mut self.blocks);
                let floors = std::mem::take(&mut self.loop_floors);
                let breaks = std::mem::take(&mut self.break_states);
                let closing = self.closing.take();
                self.open_block();
                for param in params {
                    self.bind_pattern(param.pattern);
                }
                let flow = self.expr(body);
                self.consume_result(body);
                self.leave_block(flow, self.ast.expr(body).span, None);
                self.state = outer;
                self.blocks = blocks;
                self.loop_floors = floors;
                self.break_states = breaks;
                self.closing = closing;
                Flow::Normal
            }
            kind @ (ExprKind::Break | ExprKind::Continue) => {
                // A jump out of a loop leaves the loop, not the function: what
                // is live above it is still live afterwards.
                let floors = self.loop_floors.last().copied().unwrap_or((0, 0));
                if matches!(kind, ExprKind::Break) {
                    self.record_drops(span, floors.0);
                    if let Some(states) = self.break_states.last_mut() {
                        states.push(self.state.clone());
                    }
                    Flow::Break
                } else {
                    self.record_drops(span, floors.1);
                    Flow::Continue
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                    self.consume_result(value);
                }
                self.record_drops(span, 0);
                Flow::Return
            }
            ExprKind::Try(inner) => {
                self.expr(inner);
                self.consume_result(inner);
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
            ExprKind::Scope { body, .. } => {
                let flow = self.expr(body);
                self.consume_result(body);
                flow
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for item in &items {
                    self.expr(*item);
                }
                for item in &items {
                    self.consume_result(*item);
                }
                Flow::Normal
            }
            ExprKind::MapLit(pairs) => {
                for (key, value) in &pairs {
                    self.expr(*key);
                    self.expr(*value);
                }
                for (key, value) in &pairs {
                    self.consume_result(*key);
                    self.consume_result(*value);
                }
                Flow::Normal
            }
        };
        self.record_unwind(span);
        flow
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

    fn consume_args(&mut self, args: &[ast::Arg]) {
        for arg in args {
            if !arg.is_ref {
                self.consume_result(arg.value);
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
        match (then_flow.diverges(), else_flow.diverges()) {
            (true, true) | (true, false) => {}
            (false, true) => {
                self.state = then_state;
            }
            (false, false) => {
                let taken = std::mem::take(&mut self.state);
                self.state = merge(then_state, taken);
            }
        }
        then_flow.join(else_flow)
    }

    // ---- statements ----

    fn stmt(&mut self, stmt: &ast::Stmt) -> Flow {
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                self.expr(*value);
                self.bind_pattern(*target);
                self.consume_result(*value);
                self.discard_pattern(*target, stmt.span);
                Flow::Normal
            }
            StmtKind::Assign { target, value, .. } => {
                self.expr(*value);
                self.assign_target(*target, self.tables.linear_exprs.contains_key(value));
                // A store traps at the statement, not at an operand: an
                // out-of-range index or an overflowing compound assignment
                // raises here. The two backends name the raise differently —
                // the VM by the statement, the tree walker by the place — so
                // both spans carry the plan.
                let tuple = matches!(self.ast.expr(*target).kind, ExprKind::Tuple(_));
                if tuple {
                    // The RHS remains an unwind owner, with holes for fields
                    // already transferred, until every target is written.
                    self.record_unwind(stmt.span);
                    self.record_assign_unwinds(*target);
                }
                self.consume_result(*value);
                if !tuple {
                    self.record_unwind(stmt.span);
                    self.record_assign_unwinds(*target);
                }
                Flow::Normal
            }
            StmtKind::Expr(expr) => {
                let flow = self.expr(*expr);
                self.discard_result(*expr, stmt.span);
                flow
            }
            StmtKind::Loop(loop_) => {
                self.loop_stmt(loop_, stmt.span);
                Flow::Normal
            }
            StmtKind::Assert { cond, message } => {
                self.expr(*cond);
                // The message is built only when the assertion fails.
                if let Some(message) = message {
                    self.maybe(*message);
                }
                // A failed assertion panics at the statement itself.
                self.record_unwind(stmt.span);
                Flow::Normal
            }
        }
    }

    fn assign_target(&mut self, target: ExprId, gives_linear: bool) {
        let span = self.ast.expr(target).span;
        if let Some((PlaceRoot::Local(slot), path)) = self.place(target) {
            if gives_linear {
                self.restore_path(slot, &path, span);
            } else {
                self.read_path(slot, &path, span);
            }
            return;
        }
        // `a.b = v`, `xs[i] = v`: the place is reached through its root.
        match self.ast.expr(target).kind.clone() {
            ExprKind::Field { base, .. } => {
                if gives_linear {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "linear-element-overwritten",
                            span,
                            "assigning here cannot restore a linear value through a dynamic place",
                        )
                        .with_fixit(
                            "move the containing value out before assigning its replacement",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                self.borrow(base);
            }
            ExprKind::Index { base, index } => {
                if gives_linear {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "linear-element-overwritten",
                            span,
                            "assigning here would overwrite a live linear element",
                        )
                        .with_fixit(
                            "remove the old element with a consuming operation before inserting the new one",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                self.borrow(base);
                self.expr(index);
            }
            ExprKind::Tuple(targets) => {
                for target in targets {
                    let gives_linear = self.tables.linear_exprs.contains_key(&target);
                    self.assign_target(target, gives_linear);
                }
            }
            _ => {}
        }
    }

    fn record_assign_unwinds(&mut self, target: ExprId) {
        self.record_unwind(self.ast.expr(target).span);
        if let ExprKind::Tuple(targets) = self.ast.expr(target).kind.clone() {
            for target in targets {
                self.record_assign_unwinds(target);
            }
        }
    }

    fn restore_path(&mut self, slot: u32, path: &[u32], span: Span) {
        let Some(status) = self.state.get(&slot) else {
            return;
        };
        let next = match &status.ownership {
            Ownership::Moved { .. } if path.is_empty() => Some(BTreeMap::new()),
            Ownership::Maybe { at } if path.is_empty() => {
                self.move_error(
                    span,
                    *at,
                    "this linear value may still be live on another path, so it cannot be overwritten",
                );
                return;
            }
            Ownership::Moved { at } | Ownership::Maybe { at } => {
                self.move_error(
                    span,
                    *at,
                    "the containing value is not available to assign through",
                );
                return;
            }
            Ownership::Borrowed => {
                self.diagnostics.push(Diagnostic::error(
                    "resource-overwritten",
                    span,
                    "this would overwrite a linear value owned by the caller",
                ));
                return;
            }
            Ownership::Live { moved } => {
                let mut next = moved.clone();
                if let Some((_, at)) = next.iter().find(|(moved, _)| {
                    path != moved.as_slice() && path.starts_with(moved.as_slice())
                }) {
                    self.move_error(span, *at, "the containing part was already moved");
                    return;
                }
                if next.remove(path).is_none() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "resource-overwritten",
                            span,
                            "this would overwrite a linear value that is still live",
                        )
                        .with_fixit(
                            "move that part out before assigning its replacement",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                    return;
                }
                Some(next)
            }
        };
        if let Some(moved) = next {
            self.state.get_mut(&slot).expect("known slot").ownership = Ownership::Live { moved };
        }
    }

    fn loop_stmt(&mut self, loop_: &ast::LoopKind, span: Span) {
        let (body, binder, iterator, inout) = match loop_ {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                if *inout {
                    self.borrow(*iterable);
                } else {
                    self.expr(*iterable);
                }
                let iterator = (!*inout)
                    .then(|| self.tables.linear_exprs.get(iterable).cloned())
                    .flatten()
                    .map(|ty| {
                        (
                            self.tables.iter_slots[iterable],
                            ty,
                            self.ast.expr(*iterable).span,
                        )
                    });
                (*body, Some(*pat), iterator, *inout)
            }
            ast::LoopKind::While {
                condition: cond,
                body,
            } => {
                self.expr(*cond);
                (*body, None, None, false)
            }
            ast::LoopKind::Infinite { body } => (*body, None, None, false),
        };
        let floor = self.blocks.len();
        if let Some((slot, ty, at)) = &iterator {
            self.open_block();
            self.declare(*slot, *at, ty.clone());
        }
        if let ast::LoopKind::Iter {
            inout: false,
            iterable,
            ..
        } = loop_
        {
            self.consume_result(*iterable);
        }
        let before = self.state.clone();
        let continue_floor = self.blocks.len();
        if let Some(pattern) = binder {
            self.open_block();
            if inout {
                self.bind_borrowed(pattern);
            } else {
                self.bind_pattern(pattern);
            }
        }
        self.loop_floors.push((floor, continue_floor));
        self.break_states.push(Vec::new());
        let flow = self.expr(body);
        self.consume_result(body);
        self.loop_floors.pop();
        let mut breaks = self.break_states.pop().expect("this loop's break states");
        if binder.is_some() {
            self.leave_block(flow, self.ast.expr(body).span, None);
        }
        // A body that always leaves the loop has no next turn to re-move
        // anything on; the exit joins the entry state (a zero-turn run, unless
        // the loop is infinite) with what each break path left behind.
        let repeatable = matches!(flow, Flow::Normal | Flow::Continue);
        let zero_run = !matches!(loop_, ast::LoopKind::Infinite { .. });
        let mut post = (zero_run || (!repeatable && breaks.is_empty())).then(|| before.clone());
        let mut flagged = Vec::new();
        if repeatable {
            // A move inside a loop body would happen again on the next turn.
            let mut after = before.clone();
            for (slot, status) in &before {
                let Ownership::Live {
                    moved: before_moved,
                } = &status.ownership
                else {
                    continue;
                };
                let moved = match self.state.get(slot).map(|status| &status.ownership) {
                    Some(Ownership::Moved { at }) | Some(Ownership::Maybe { at }) => *at,
                    Some(Ownership::Live { moved }) if moved != before_moved => moved
                        .values()
                        .find(|at| !before_moved.values().any(|before| before == *at))
                        .copied()
                        .or_else(|| before_moved.values().next().copied())
                        .unwrap_or(status.name),
                    _ => continue,
                };
                // Reporting it once is enough: leave it moved so the end of the
                // scope does not say the same thing a second way.
                after.get_mut(slot).expect("loop entry slot").ownership =
                    Ownership::Moved { at: moved };
                flagged.push((*slot, moved));
                self.diagnostics.push(
                    Diagnostic::error(
                        "resource-moved-in-loop",
                        moved,
                        "this linear value is moved inside a loop, so the next turn would move it again",
                    )
                    .with_fixit(
                        "move it after the loop, or create it inside the loop",
                        Vec::new(),
                        crate::diagnostics::Applicability::MaybeIncorrect,
                    ),
                );
            }
            post = Some(match post {
                Some(state) => merge(state, after),
                None => after,
            });
        }
        for state in breaks.drain(..) {
            let mut state = state;
            state.retain(|slot, _| before.contains_key(slot));
            post = Some(match post {
                Some(joined) => merge(joined, state),
                None => state,
            });
        }
        let mut post = post.expect("a loop exit joins at least one state");
        for (slot, at) in flagged {
            if let Some(status) = post.get_mut(&slot) {
                status.ownership = Ownership::Moved { at };
            }
        }
        self.state = post;
        self.record_unwind(span);
        if let Some((slot, _, _)) = &iterator {
            // A finished consuming iteration has taken every element, so the
            // iterator leaves nothing to clean; break and unwind paths already
            // recorded theirs while it was live. The body span stays the
            // binder block's cleanup key alone.
            if let Some(status) = self.state.get_mut(slot)
                && matches!(status.ownership, Ownership::Live { .. })
            {
                status.ownership = Ownership::Moved { at: span };
            }
            self.leave_block(Flow::Normal, span, None);
        }
    }
}

/// Two paths meeting: a slot gone on one side and not the other is `Maybe`,
/// which is neither usable nor droppable.
fn merge(a: HashMap<u32, Status>, b: HashMap<u32, Status>) -> HashMap<u32, Status> {
    let mut out = a;
    for (slot, right) in b {
        let Some(mut left) = out.remove(&slot) else {
            out.insert(slot, right);
            continue;
        };
        let name = left.name;
        left.ownership = match (&left.ownership, &right.ownership) {
            (Ownership::Live { moved: left }, Ownership::Live { moved: right })
                if left == right =>
            {
                Ownership::Live {
                    moved: left.clone(),
                }
            }
            (Ownership::Live { moved: left }, Ownership::Live { moved: right }) => {
                let at = left
                    .iter()
                    .find(|(path, _)| !right.contains_key(*path))
                    .or_else(|| right.iter().find(|(path, _)| !left.contains_key(*path)))
                    .map(|(_, at)| *at)
                    .unwrap_or(name);
                Ownership::Maybe { at }
            }
            (Ownership::Moved { at }, Ownership::Moved { .. }) => Ownership::Moved { at: *at },
            (Ownership::Moved { at }, _) | (_, Ownership::Moved { at }) => {
                Ownership::Maybe { at: *at }
            }
            (Ownership::Borrowed, _) | (_, Ownership::Borrowed) => Ownership::Borrowed,
            (Ownership::Maybe { at }, _) => Ownership::Maybe { at: *at },
            (Ownership::Live { .. }, Ownership::Maybe { at }) => Ownership::Maybe { at: *at },
        };
        out.insert(slot, left);
    }
    out
}
