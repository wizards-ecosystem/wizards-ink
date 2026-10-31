//! `wzi explain-memory`: what the memory engine decided, and where.
//!
//! Every decision here is one the compiler actually made, read back out of
//! the code it emitted rather than predicted from the source. What the engine
//! does not decide yet is said plainly at the end of the report: a claim about
//! memory that the compiler cannot back is worse than no claim
//! ([docs/design/memory.md]).

use crate::vm::code::{CaptureSrc, Mode as OperandMode, Operand, OwnershipClass, Place, Root};

use serde::Serialize;

use crate::api::{Location, Session};
use crate::check::{CallTarget, Decline};
use crate::interp::ModuleUnit;
use crate::vm::code::{BodyId, Callee, Op, Proj};

pub use crate::interp::heap::RuntimeCounters;

/// Reference-count and reuse events on the calling OS thread since the last reset.
pub fn runtime_counters() -> RuntimeCounters {
    crate::interp::heap::counters()
}

/// Starts a fresh counter interval without changing live objects or reuse pools.
pub fn reset_runtime_counters() {
    crate::interp::heap::reset_counters();
}

/// Stops event collection. Ownership and reclamation continue unchanged.
pub fn stop_runtime_counters() {
    crate::interp::heap::stop_counters();
}

/// One place the engine decided not to copy, or a value it hands to another
/// task.
#[derive(Clone, Debug, Serialize)]
pub struct Decision {
    /// `threaded`: a `&` argument, moved out of its place and put back.
    /// `written`: an assignment through a path, which threads the same way.
    /// `sliced`: a list or `Bytes` slice, a window that shares its source's
    /// storage and keeps all of it alive while the window lives.
    /// `sent`: a channel send's payload. `captured`: a value a spawned task
    /// takes with it. `general`: a call that runs its callee's general
    /// ownership plan, not the one planned for `Copy` type arguments.
    pub kind: &'static str,
    /// The place as it is written in the source.
    pub place: String,
    /// How many hops of the path are uniquified on the way to the leaf.
    pub hops: usize,
    /// For a threaded argument, what it was handed to; for a general call,
    /// what it calls.
    pub callee: Option<String>,
    /// For a general call: `requirement` when it calls an interface
    /// requirement, whose implementation the dictionary names at run time;
    /// `declined` when the checker declined the callee's Copy plan.
    pub reason: Option<&'static str>,
    /// For a crossing ([ADR-0132]): `move` when its type forbids a copy,
    /// `move-if-unshared` for a last use that moves unless something else
    /// shares its storage, `copy` when the sender keeps using it.
    pub crossing: Option<&'static str>,
    pub at: Location,
}

#[derive(Clone, Debug, Serialize)]
pub struct FnMemory {
    pub function: String,
    pub at: Location,
    pub decisions: Vec<Decision>,
}

#[derive(Debug)]
pub enum ExplainError {
    Compiler(crate::compiler_control::CompilerError),
    Execution(crate::interp::ExecutionError),
}

impl std::fmt::Display for ExplainError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

impl From<crate::compiler_control::CompilerError> for ExplainError {
    fn from(error: crate::compiler_control::CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<crate::interp::ExecutionError> for ExplainError {
    fn from(error: crate::interp::ExecutionError) -> Self {
        Self::Execution(error)
    }
}

/// Reads the engine's decisions back out of the compiled program.
pub fn explain(session: &Session) -> Result<Vec<FnMemory>, ExplainError> {
    let units: Vec<ModuleUnit> = session.modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units)?;

    // A derived codec is generated from its declaration and decides nothing
    // the program wrote, like the standard sources.
    let world = &session.checked.world;
    let derived: Vec<usize> = program
        .fns
        .iter()
        .enumerate()
        .filter(|(id, _)| world.is_derived(crate::check::types::FnId(*id as u32)))
        .map(|(_, body)| body.0 as usize)
        .collect();
    let mut general: Vec<_> = session
        .checked
        .general_calls()
        .filter_map(|(module, call, reason)| {
            let index = session.index_of_module(module)?;
            let callee = match session.checked.tables(module).call_res.get(&call)?.target {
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
            Some((module, span, callee, reason))
        })
        .collect();
    let mut out = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        if world.is_prelude(body.module) || derived.contains(&body_index) {
            continue;
        }
        let Some(index) = session.index_of_module(body.module) else {
            continue;
        };
        if session.modules[index].is_standard() {
            continue;
        }
        let copy = program.copy_of.contains_key(&BodyId(body_index as u32));
        let mut decisions = Vec::new();
        let mut add =
            |kind, path: u32, span, callee, crossing, reason| -> Result<(), ExplainError> {
                decisions.push(Decision {
                    kind,
                    place: session.text_of(index, span)?,
                    hops: program.paths[path as usize]
                        .iter()
                        .filter(|proj| !matches!(proj, Proj::Slice(..)))
                        .count(),
                    callee,
                    crossing,
                    reason,
                    at: session.location_of(index, span)?,
                });
                Ok(())
            };
        for (pc, (op, span)) in body.code.iter().zip(&body.spans).enumerate() {
            match op {
                Op::Call(_, Callee::Builtin(id), start, 2, _)
                    if world.builtin(*id).kind == crate::check::world::Builtin::ChanSend =>
                {
                    if let Some((seat, mode)) = seat(body, pc, start + 1) {
                        add(
                            "sent",
                            0,
                            body.spans[seat],
                            None,
                            Some(crossing(body.result_ownership[seat], mode)),
                            None,
                        )?;
                    }
                }
                Op::Spawn(_, closure) => {
                    let Some((_, Op::Closure(_, target, captures))) =
                        assignment(body, pc, *closure)
                    else {
                        continue;
                    };
                    let thunk = &program.bodies[target.0 as usize];
                    let names = capture_names(session, index, thunk);
                    for (capture, (source, declaration)) in program.captures[captures as usize]
                        .iter()
                        .zip(&thunk.captures)
                        .enumerate()
                    {
                        let mode = match source {
                            CaptureSrc::Snapshot(operand) => operand.mode,
                            CaptureSrc::Shared(_) | CaptureSrc::Boxed(_) => OperandMode::Copy,
                        };
                        let place = names.get(capture).copied().flatten().unwrap_or(*span);
                        add(
                            "captured",
                            0,
                            place,
                            None,
                            Some(crossing(declaration.ownership, mode)),
                            None,
                        )?;
                    }
                }
                Op::Call(_, callee, _, _, writebacks) => {
                    let callee = match callee {
                        Callee::Fn(id) => Some(world.fn_info(*id).name.clone()),
                        Callee::Dictionary(index) => Some(
                            world
                                .fn_info(program.dictionary_calls[*index as usize].function)
                                .name
                                .clone(),
                        ),
                        Callee::Builtin(id) => Some(world.builtin(*id).name.to_string()),
                        _ => None,
                    };
                    for writeback in &program.writebacks[*writebacks as usize] {
                        add(
                            "threaded",
                            writeback.source.place.path,
                            writeback.span,
                            callee.clone(),
                            None,
                            None,
                        )?;
                    }
                    if !copy
                        && let Some(found) = general
                            .iter()
                            .position(|(module, at, ..)| *module == body.module && at == span)
                    {
                        let (_, at, callee, reason) = general.swap_remove(found);
                        add("general", 0, at, Some(callee), None, Some(reason))?;
                    }
                }
                Op::ReadPath(_, Operand { place, .. })
                    if matches!(
                        program.paths[place.path as usize].last(),
                        Some(Proj::Slice(_))
                    ) =>
                {
                    add("sliced", place.path, *span, None, None, None)?
                }
                Op::WritePath(
                    Place { root: _, path },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(_),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                )
                | Op::TupleWrite(_, path, _, _, _) => {
                    add("written", *path, *span, None, None, None)?
                }
                _ => {}
            }
        }
        if decisions.is_empty() {
            continue;
        }
        out.push(FnMemory {
            function: body.name.clone(),
            at: session.location_of(index, body.span)?,
            decisions,
        });
    }
    out.sort_by(|a, b| (&a.at.file, a.at.span.start).cmp(&(&b.at.file, b.at.span.start)));
    Ok(out)
}

/// The read of a named place that fed `reg` before `pc`, through register
/// moves, and the operand it read.
fn seat(body: &crate::vm::code::Body, pc: usize, reg: u32) -> Option<(usize, OperandMode)> {
    let (mut pc, mut reg) = (pc, reg);
    loop {
        match assignment(body, pc, reg)? {
            (at, Op::Load(_, operand)) => return Some((at, operand.mode)),
            (
                at,
                Op::Assign(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(source),
                                path: 0,
                            },
                        ..
                    },
                ),
            ) => (pc, reg) = (at, source),
            // A value made for the send has nothing else holding it.
            (at, _) => return Some((at, OperandMode::Move)),
        }
    }
}

/// Where each capture of a spawned body is first named in it, so a report
/// can call the value by the name the program gave it.
fn capture_names(
    session: &Session,
    index: usize,
    thunk: &crate::vm::code::Body,
) -> Vec<Option<crate::span::Span>> {
    let mut names = vec![None; thunk.captures.len()];
    let Some((module, site)) = thunk.site else {
        return names;
    };
    let ast = session.modules[index].ast();
    let tables = session.checked.tables(module);
    let closure = ast.closure_expr(site);
    let within = |inner: crate::span::Span, outer: crate::span::Span| {
        outer.start <= inner.start && inner.end <= outer.end
    };
    let outer = ast.expr(closure).span;
    let nested: Vec<crate::span::Span> = ast
        .exprs
        .iter()
        .enumerate()
        .filter(|(id, expr)| {
            *id != closure.0 as usize
                && matches!(expr.kind, crate::ast::ExprKind::Closure { .. })
                && within(expr.span, outer)
        })
        .map(|(_, expr)| expr.span)
        .collect();
    for (id, expr) in ast.exprs.iter().enumerate() {
        let Some(crate::check::NameRes::Capture(capture)) =
            tables.name_res.get(&crate::ast::ExprId(id as u32))
        else {
            continue;
        };
        if !within(expr.span, outer) || nested.iter().any(|span| within(expr.span, *span)) {
            continue;
        }
        if let Some(slot) = names.get_mut(*capture as usize)
            && slot.is_none_or(|seen: crate::span::Span| expr.span.start < seen.start)
        {
            *slot = Some(expr.span);
        }
    }
    names
}

fn assignment(body: &crate::vm::code::Body, pc: usize, reg: u32) -> Option<(usize, Op)> {
    (0..pc)
        .rev()
        .map(|at| (at, body.code[at]))
        .find(|(_, op)| op.assigned_reg() == Some(reg))
}

fn crossing(class: OwnershipClass, mode: OperandMode) -> &'static str {
    match (class, mode) {
        (OwnershipClass::Linear, _) => "move",
        (OwnershipClass::Counted, OperandMode::Move) => "move-if-unshared",
        _ => "copy",
    }
}

/// The human rendering of [`explain`], which the `--json` twin is the data for.
pub fn render(report: &[FnMemory]) -> String {
    let mut text = String::new();
    if report.is_empty() {
        return "nothing here owns anything long enough to decide about.\n\n\
                WIR-M still makes ownership explicit: it borrows read-only arguments,\n\
                transfers last uses, releases dead registers on their exact CFG edge,\n\
                reuses dead exact-type cells within one frame, and budgets large drops\n\
                per green thread. See docs/design/memory.md.\n"
            .to_string();
    }
    for entry in report {
        text.push_str(&format!("{}: {}\n", entry.function, short(&entry.at)));
        let width = entry
            .decisions
            .iter()
            .map(|d| d.place.chars().count())
            .max()
            .unwrap_or(0);
        for decision in &entry.decisions {
            let crossed = match decision.crossing {
                Some("move") => "moves: its type forbids a copy",
                Some("move-if-unshared") => "moves unless something else shares it",
                _ => "is copied, so both sides hold it",
            };
            let what = match (decision.kind, &decision.callee) {
                ("threaded", Some(callee)) => format!("moved out and put back around `{callee}`"),
                ("threaded", None) => "moved out and put back".to_string(),
                ("sent", _) => format!("sent to another task, {crossed}"),
                ("captured", _) => format!("taken by a spawned task, {crossed}"),
                ("general", Some(callee)) if decision.reason == Some("requirement") => format!(
                    "runs the general plan of `{callee}`: the dictionary names its implementation at run time"
                ),
                ("general", Some(callee)) => {
                    format!(
                        "runs the general plan of `{callee}`: the checker declined its Copy plan"
                    )
                }
                ("sliced", _) => {
                    "a window over shared storage, which it keeps alive while it lives".to_string()
                }
                _ => "written through".to_string(),
            };
            let hops = match decision.hops {
                0 => String::new(),
                1 => ", 1 hop uniquified".to_string(),
                n => format!(", {n} hops uniquified"),
            };
            let pad = " ".repeat(width - decision.place.chars().count());
            text.push_str(&format!("  {}{pad}  {what}{hops}\n", decision.place));
        }
        text.push('\n');
    }
    text.push_str(
        "Every threaded or written line above is a value the engine does not copy:\n\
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
         drops are drained by budget on their owning green thread, and a thread\n\
         that retires still holding drops hands them to the scheduler at the same\n\
         budget rather than paying for them in one step. Runtime event totals are\n\
         available through `wizc::memory::runtime_counters`.\n",
    );
    text
}

fn short(at: &Location) -> String {
    format!("{}:{}", at.file, at.start.line + 1)
}
