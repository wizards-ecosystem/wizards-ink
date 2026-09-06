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

mod collect;
mod driver;
mod expressions;
mod loops;
mod statements;

#[cfg(test)]
mod tests;

/// One live binding a scope exit cleans structurally.
#[derive(Clone, Debug, PartialEq)]
pub struct Drop {
    pub slot: u32,
    pub moved: Vec<Vec<u32>>,
    pub ty: Ty,
}

/// What every scope exit cleans, keyed by the expression that leaves it.
pub type Drops = HashMap<Span, Vec<Drop>>;

type CallDrops = HashMap<ExprId, Vec<Drop>>;
type Plans = (Drops, Drops, CallDrops);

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
        table.pre_call_drops.extend(drops.2);
        for default in info.params.iter().filter_map(|param| param.default) {
            let mut walk = Walk::new(world, ast, tables_of(tables, info.module));
            walk.open_block();
            let flow = walk.expr(default);
            walk.leave_block(flow, ast.expr(default).span, Some(default));
            let (found, drops) = walk.finish();
            let table = tables_mut(tables, info.module);
            table.diagnostics.extend(found);
            table.drops.extend(drops.0);
            table.unwind_drops.extend(drops.1);
            table.pre_call_drops.extend(drops.2);
        }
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
        table.pre_call_drops.extend(drops.2);
    }
}

fn allocate_temps(world: &World, modules: &[(String, &ast::Module)], tables: &mut [ModuleTables]) {
    for info in &world.fns {
        let ast = module_ast(modules, info.module);
        collect::allocate_body_temps(ast, tables_mut(tables, info.module), info.body, info.body);
        for default in info.params.iter().filter_map(|param| param.default) {
            collect::allocate_body_temps(ast, tables_mut(tables, info.module), default, default);
        }
    }
    for info in &world.tests {
        let ast = module_ast(modules, info.module);
        collect::allocate_body_temps(ast, tables_mut(tables, info.module), info.body, info.body);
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
    pre_call_drops: CallDrops,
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
            pre_call_drops: HashMap::new(),
            closing: None,
            loop_floors: Vec::new(),
            break_states: Vec::new(),
            in_guard: false,
            in_spawn: false,
        }
    }

    fn finish(self) -> (Vec<Diagnostic>, Plans) {
        (
            self.diagnostics,
            (self.drops, self.unwind_drops, self.pre_call_drops),
        )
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
        for pat in collect::pattern_nodes(self.ast, pat) {
            if matches!(self.ast.pat(pat).kind, ast::PatKind::Wildcard(_))
                && self.tables.linear_pats.contains_key(&pat)
                && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat)
            {
                slots.push(*slot);
            }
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

    fn live_drops(&self, excluded: &HashSet<u32>) -> Vec<Drop> {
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
        live
    }

    fn record_unwind_except(&mut self, at: Span, excluded: &HashSet<u32>) {
        let live = self.live_drops(excluded);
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

    fn place(&self, mut expr: ExprId) -> Option<(PlaceRoot, Vec<u32>)> {
        let mut path = Vec::new();
        loop {
            match self.ast.expr(expr).kind {
                ExprKind::Name(_) => {
                    let root = match self.tables.name_res.get(&expr) {
                        Some(NameRes::Local(slot)) => PlaceRoot::Local(*slot),
                        Some(NameRes::Capture(_)) => PlaceRoot::Capture,
                        _ => return None,
                    };
                    path.reverse();
                    return Some((root, path));
                }
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                } => {
                    path.push(*self.tables.field_res.get(&expr)?);
                    expr = base;
                }
                _ => return None,
            }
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
        for pat in collect::pattern_nodes(self.ast, pat) {
            if let Some(ty) = self.tables.linear_pats.get(&pat).cloned()
                && let Some(PatRes::Binding(slot)) = self.tables.pat_res.get(&pat)
            {
                let slot = *slot;
                self.declare(slot, self.ast.pat(pat).span, ty);
            }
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

    fn rejoin(&mut self, entry: HashMap<u32, Status>) {
        let taken = std::mem::take(&mut self.state);
        self.state = merge(entry, taken);
    }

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

    fn record_assign_unwinds(&mut self, target: ExprId) {
        let mut pending = vec![target];
        while let Some(target) = pending.pop() {
            self.record_unwind(self.ast.expr(target).span);
            if let ExprKind::Tuple(targets) = &self.ast.expr(target).kind {
                pending.extend(targets.iter().rev().copied());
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
