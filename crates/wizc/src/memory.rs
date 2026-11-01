//! `wzi explain-memory`: what the memory engine decided, and where.
//! Decisions are read back out of the emitted code, never predicted from the source.

pub use crate::interp::heap::RuntimeCounters;

use std::fmt::{self, Write as _};

use crate::api::{Location, Session};
use crate::ast::{ExprId, ExprKind};
use crate::check::types::{FnId, ModuleId};
use crate::check::world::Builtin;
use crate::check::{CallTarget, Decline, NameRes};
use crate::compiler_control::CompilerError;
use crate::interp::{ExecutionError, ModuleUnit};
use crate::span::Span;
use crate::vm::code::{
    Body, BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, OwnershipClass, Place,
    Program, Proj, Root,
};

const EMPTY_REPORT: &str = "nothing here owns anything long enough to decide about.\n\n\
                WIR-M still makes ownership explicit: it borrows read-only arguments,\n\
                transfers last uses, releases dead registers on their exact CFG edge,\n\
                reuses dead exact-type cells within one frame, and budgets large drops\n\
                per green task. See docs/design/memory.md.\n";

const REPORT_FOOTER: &str = "Every threaded or written line above is a value the engine does not copy:\n\
         it moves out of its place, the callee or the write mutates it in place\n\
         because nothing else holds it, and it goes back. A path costs one clone\n\
         per hop that something else really does share. A sent or taken value\n\
         crosses to another task by value: a copy shares its storage until either\n\
         side writes, and runtime observations count each crossing as a move or\n\
         a copy. A sliced value is made in O(1) and keeps its source's whole\n\
         storage alive while it lives; the runtime counters report the bytes a\n\
         `Bytes` slice retains and the bytes a separating write copies. A general\n\
         line is a call that runs its callee's general ownership plan rather than\n\
         the one planned for `Copy` type arguments, so cleaning up a `List<T>`\n\
         argument there is O(n); a resource's `close` that cleanup calls runs the\n\
         general plan too, but it is not a call site and has no line.\n\n\
         WIR-M borrows read-only arguments, transfers last uses, and releases dead\n\
         registers on their exact CFG edge. Raw non-atomic headers answer uniqueness;\n\
         dead exact-type cells may be reused only by the same active frame; large\n\
         drops are drained by budget on their owning green task, and a task\n\
         that retires still holding drops hands them to the scheduler at the same\n\
         budget rather than paying for them in one step. Runtime event totals are\n\
         available through `wizc::memory::runtime_counters`.\n";

/// One place the engine decided not to copy, or a value it hands to another task.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Decision {
    /// `threaded`, `written`, `sliced`, `sent`, `captured` or `general`; [`render`] explains each.
    pub kind: &'static str,
    /// The place as it is written in the source.
    pub place: String,
    /// How many hops of the path are uniquified on the way to the leaf.
    pub hops: usize,
    /// For a threaded argument, what it was handed to; for a general call, what it calls.
    pub callee: Option<String>,
    /// For a general call: `requirement` or `declined`.
    pub reason: Option<&'static str>,
    /// For a crossing ([ADR-0132]): `move`, `move-if-unshared` or `copy`.
    pub crossing: Option<&'static str>,
    pub at: Location,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct FnMemory {
    pub function: String,
    pub at: Location,
    pub decisions: Vec<Decision>,
}

#[derive(Debug)]
pub enum ExplainError {
    Compiler(CompilerError),
    Execution(ExecutionError),
}

impl From<CompilerError> for ExplainError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<ExecutionError> for ExplainError {
    fn from(error: ExecutionError) -> Self {
        Self::Execution(error)
    }
}

impl fmt::Display for ExplainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compiler(error) => error.fmt(formatter),
            Self::Execution(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ExplainError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Compiler(error) => Some(error),
            Self::Execution(error) => Some(error),
        }
    }
}

struct GeneralCall {
    module: ModuleId,
    span: Span,
    callee: String,
    reason: &'static str,
}

struct BodyScan<'scan> {
    session: &'scan Session,
    program: &'scan Program,
    body: &'scan Body,
    module_index: usize,
    copy_plan: bool,
}

impl BodyScan<'_> {
    fn decisions(&self, general: &mut Vec<GeneralCall>) -> Result<Vec<Decision>, ExplainError> {
        let world = &self.session.checked.world;
        let mut decisions = Vec::new();
        for (pc, (op, span)) in self.body.code.iter().zip(&self.body.spans).enumerate() {
            match op {
                Op::Call(_, Callee::Builtin(id), start, 2, _)
                    if world.builtin(*id).kind == Builtin::ChanSend =>
                {
                    self.push_sent(pc, start + 1, &mut decisions)?;
                }
                Op::Spawn(_, closure) => {
                    self.push_captures(pc, *closure, *span, &mut decisions)?;
                }
                Op::Call(_, callee, _, _, writebacks) => {
                    self.push_threaded(callee, *writebacks as usize, &mut decisions)?;
                    if !self.copy_plan {
                        self.push_general(*span, general, &mut decisions)?;
                    }
                }
                Op::ReadPath(_, Operand { place, .. })
                    if matches!(
                        self.program.paths[place.path as usize].last(),
                        Some(Proj::Slice(_))
                    ) =>
                {
                    decisions.push(self.decision("sliced", place.path, *span)?);
                }
                Op::WritePath(Place { path, .. }, operand) if writes_a_whole_local(*operand) => {
                    decisions.push(self.decision("written", *path, *span)?);
                }
                Op::TupleWrite(_, path, _, _, _) => {
                    decisions.push(self.decision("written", *path, *span)?);
                }
                _ => {}
            }
        }
        Ok(decisions)
    }

    fn push_sent(
        &self,
        pc: usize,
        reg: u32,
        decisions: &mut Vec<Decision>,
    ) -> Result<(), ExplainError> {
        if let Some((seat, mode)) = seat(self.body, pc, reg) {
            let ownership = self.body.result_ownership[seat];
            decisions.push(Decision {
                crossing: Some(crossing(ownership, mode)),
                ..self.decision("sent", 0, self.body.spans[seat])?
            });
        }
        Ok(())
    }

    fn push_captures(
        &self,
        pc: usize,
        closure: u32,
        span: Span,
        decisions: &mut Vec<Decision>,
    ) -> Result<(), ExplainError> {
        let Some((_, Op::Closure(_, target, captures))) = assignment(self.body, pc, closure) else {
            return Ok(());
        };
        let thunk = &self.program.bodies[target.0 as usize];
        let names = capture_names(self.session, self.module_index, thunk);
        for (capture, (source, declaration)) in self.program.captures[captures as usize]
            .iter()
            .zip(&thunk.captures)
            .enumerate()
        {
            let mode = match source {
                CaptureSrc::Snapshot(operand) => operand.mode,
                CaptureSrc::Shared(_) | CaptureSrc::Boxed(_) => OperandMode::Copy,
            };
            let place = names.get(capture).copied().flatten().unwrap_or(span);
            decisions.push(Decision {
                crossing: Some(crossing(declaration.ownership, mode)),
                ..self.decision("captured", 0, place)?
            });
        }
        Ok(())
    }

    fn push_threaded(
        &self,
        callee: &Callee,
        writebacks: usize,
        decisions: &mut Vec<Decision>,
    ) -> Result<(), ExplainError> {
        let world = &self.session.checked.world;
        let callee = match callee {
            Callee::Fn(id) => Some(world.fn_info(*id).name.clone()),
            Callee::Dictionary(call) => Some(
                world
                    .fn_info(self.program.dictionary_calls[*call as usize].function)
                    .name
                    .clone(),
            ),
            Callee::Builtin(id) => Some(world.builtin(*id).name.to_string()),
            _ => None,
        };
        for writeback in &self.program.writebacks[writebacks] {
            decisions.push(Decision {
                callee: callee.clone(),
                ..self.decision("threaded", writeback.source.place.path, writeback.span)?
            });
        }
        Ok(())
    }

    fn push_general(
        &self,
        span: Span,
        general: &mut Vec<GeneralCall>,
        decisions: &mut Vec<Decision>,
    ) -> Result<(), ExplainError> {
        let Some(found) = general
            .iter()
            .position(|call| call.module == self.body.module && call.span == span)
        else {
            return Ok(());
        };
        let call = general.swap_remove(found);
        decisions.push(Decision {
            callee: Some(call.callee),
            reason: Some(call.reason),
            ..self.decision("general", 0, call.span)?
        });
        Ok(())
    }

    fn decision(
        &self,
        kind: &'static str,
        path: u32,
        span: Span,
    ) -> Result<Decision, ExplainError> {
        Ok(Decision {
            kind,
            place: self.session.text_of(self.module_index, span)?,
            hops: self.program.paths[path as usize]
                .iter()
                .filter(|proj| !matches!(proj, Proj::Slice(..)))
                .count(),
            callee: None,
            reason: None,
            crossing: None,
            at: self.session.location_of(self.module_index, span)?,
        })
    }
}

/// Reference-count and reuse events on the calling OS thread since the last reset.
pub fn runtime_counters() -> RuntimeCounters {
    crate::interp::heap::counters()
}

/// A fresh counter interval; live objects and reuse pools are unchanged.
pub fn reset_runtime_counters() {
    crate::interp::heap::reset_counters();
}

/// Event collection stops; ownership and reclamation continue unchanged.
pub fn stop_runtime_counters() {
    crate::interp::heap::stop_counters();
}

/// The engine's decisions, read back out of the compiled program.
pub fn explain(session: &Session) -> Result<Vec<FnMemory>, ExplainError> {
    let units: Vec<ModuleUnit<'_>> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units)?;

    let world = &session.checked.world;
    let derived = derived_bodies(session, &program);
    let mut general = general_calls(session);
    let mut reports = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        if world.is_prelude(body.module) || derived.contains(&body_index) {
            continue;
        }
        let Some(module_index) = session.index_of_module(body.module) else {
            continue;
        };
        if session.modules[module_index].is_standard() {
            continue;
        }
        let scan = BodyScan {
            session,
            program: &program,
            body,
            module_index,
            copy_plan: program.copy_of.contains_key(&BodyId(body_index as u32)),
        };
        let decisions = scan.decisions(&mut general)?;
        if decisions.is_empty() {
            continue;
        }
        reports.push(FnMemory {
            function: body.name.clone(),
            at: session.location_of(module_index, body.span)?,
            decisions,
        });
    }
    reports.sort_by(|left, right| {
        (&left.at.file, left.at.span.start).cmp(&(&right.at.file, right.at.span.start))
    });
    Ok(reports)
}

/// The human rendering of [`explain`], which the `--json` twin is the data for.
pub fn render(report: &[FnMemory]) -> String {
    if report.is_empty() {
        return EMPTY_REPORT.to_string();
    }
    let mut text = String::new();
    for entry in report {
        let _ = writeln!(text, "{}: {}", entry.function, short(&entry.at));
        let width = entry
            .decisions
            .iter()
            .map(|decision| decision.place.chars().count())
            .max()
            .unwrap_or(0);
        for decision in &entry.decisions {
            let what = decision_summary(decision);
            let hops = match decision.hops {
                0 => String::new(),
                1 => ", 1 hop uniquified".to_string(),
                hops => format!(", {hops} hops uniquified"),
            };
            let pad = " ".repeat(width - decision.place.chars().count());
            let _ = writeln!(text, "  {}{pad}  {what}{hops}", decision.place);
        }
        text.push('\n');
    }
    text.push_str(REPORT_FOOTER);
    text
}

fn crossing(class: OwnershipClass, mode: OperandMode) -> &'static str {
    match (class, mode) {
        (OwnershipClass::Linear, _) => "move",
        (OwnershipClass::Counted, OperandMode::Move) => "move-if-unshared",
        _ => "copy",
    }
}

fn writes_a_whole_local(operand: Operand) -> bool {
    whole_local(operand.place).is_some()
        && matches!(operand.mode, OperandMode::Copy | OperandMode::Move)
}

/// The read of a named place that fed `reg` before `pc`, through register moves, and its mode.
fn seat(body: &Body, pc: usize, reg: u32) -> Option<(usize, OperandMode)> {
    let (mut pc, mut reg) = (pc, reg);
    loop {
        let (earlier, op) = assignment(body, pc, reg)?;
        let source = match op {
            Op::Load(_, operand) => return Some((earlier, operand.mode)),
            Op::Assign(_, operand) => whole_local(operand.place),
            _ => None,
        };
        // A value made for the send has nothing else holding it.
        let Some(source) = source else {
            return Some((earlier, OperandMode::Move));
        };
        (pc, reg) = (earlier, source);
    }
}

fn assignment(body: &Body, pc: usize, reg: u32) -> Option<(usize, Op)> {
    (0..pc)
        .rev()
        .map(|earlier| (earlier, body.code[earlier]))
        .find(|(_, op)| op.assigned_reg() == Some(reg))
}

/// Where each capture of a spawned body is first named in it.
fn capture_names(session: &Session, module_index: usize, thunk: &Body) -> Vec<Option<Span>> {
    let mut names = vec![None; thunk.captures.len()];
    let Some((module, site)) = thunk.site else {
        return names;
    };
    let ast = session.modules[module_index].ast();
    let tables = session.checked.tables(module);
    let closure = ast.closure_expr(site);
    let within = |inner: Span, outer: Span| outer.start <= inner.start && inner.end <= outer.end;
    let outer = ast.expr(closure).span;
    let nested: Vec<Span> = ast
        .exprs
        .iter()
        .enumerate()
        .filter(|(id, expr)| {
            *id != closure.0 as usize
                && matches!(expr.kind, ExprKind::Closure { .. })
                && within(expr.span, outer)
        })
        .map(|(_, expr)| expr.span)
        .collect();
    for (id, expr) in ast.exprs.iter().enumerate() {
        let Some(NameRes::Capture(capture)) = tables.name_resolutions.get(&ExprId(id as u32))
        else {
            continue;
        };
        if !within(expr.span, outer) || nested.iter().any(|span| within(expr.span, *span)) {
            continue;
        }
        if let Some(slot) = names.get_mut(*capture as usize)
            && slot.is_none_or(|seen: Span| expr.span.start < seen.start)
        {
            *slot = Some(expr.span);
        }
    }
    names
}

/// The bodies of derived codecs, which decide nothing the program wrote.
fn derived_bodies(session: &Session, program: &Program) -> Vec<usize> {
    let world = &session.checked.world;
    program
        .fns
        .iter()
        .enumerate()
        .filter(|(id, _)| world.is_derived(FnId(*id as u32)))
        .map(|(_, body)| body.0 as usize)
        .collect()
}

fn general_calls(session: &Session) -> Vec<GeneralCall> {
    let world = &session.checked.world;
    session
        .checked
        .general_calls()
        .filter_map(|(module, call, reason)| {
            let index = session.index_of_module(module)?;
            let callee = match session
                .checked
                .tables(module)
                .call_resolutions
                .get(&call)?
                .target
            {
                CallTarget::Fn(id) => world.fn_info(id).name.clone(),
                CallTarget::Requirement {
                    interface,
                    requirement,
                    ..
                } => world.interface_info(interface).requirements[requirement as usize]
                    .name
                    .clone(),
                _ => return None,
            };
            let reason = match reason {
                Decline::Requirement => "requirement",
                Decline::Callee => "declined",
                Decline::Unchecked | Decline::Unplanned => return None,
            };
            let span = session.modules[index].ast().expr(call).span;
            Some(GeneralCall {
                module,
                span,
                callee,
                reason,
            })
        })
        .collect()
}

fn short(at: &Location) -> String {
    format!("{}:{}", at.file, at.start.line + 1)
}

fn decision_summary(decision: &Decision) -> String {
    let crossed = match decision.crossing {
        Some("move") => "moves: its type forbids a copy",
        Some("move-if-unshared") => "moves unless something else shares it",
        _ => "is copied, so both sides hold it",
    };
    match (decision.kind, &decision.callee) {
        ("threaded", Some(callee)) => format!("moved out and put back around `{callee}`"),
        ("threaded", None) => "moved out and put back".to_string(),
        ("sent", _) => format!("sent to another task, {crossed}"),
        ("captured", _) => format!("taken by a spawned task, {crossed}"),
        ("general", Some(callee)) if decision.reason == Some("requirement") => format!(
            "runs the general plan of `{callee}`: the dictionary names its implementation at run time"
        ),
        ("general", Some(callee)) => {
            format!("runs the general plan of `{callee}`: the checker declined its Copy plan")
        }
        ("sliced", _) => {
            "a window over shared storage, which it keeps alive while it lives".to_string()
        }
        _ => "written through".to_string(),
    }
}

fn whole_local(place: Place) -> Option<u32> {
    match place.root {
        Root::Local(local) if place.path == 0 => Some(local),
        _ => None,
    }
}
