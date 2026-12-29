//! `wzi explain-memory`: what the memory engine decided, and where.
//! Decisions come from emitted code and checked types.

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::mem::size_of;

use crate::api::{Location, Session};
use crate::ast::{ExprKind, Item};
use crate::check::NameRes;
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::interp::ModuleUnit;
use wizexec::interp::heap::{BlockHeader, RuntimeCounters};
use wizexec::interp::{ExecutionError, value::Value};
use wizir::builtin::Builtin;
use wizir::code::{
    Body, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, OwnershipClass, Place, Program,
    Proj, Root,
};
use wizir::ids::ExprId;
use wizir::span::Span;

const EMPTY_REPORT: &str = "nothing here owns anything long enough to decide about.\n\n\
                WIR-M still makes ownership explicit: it borrows read-only arguments,\n\
                transfers last uses, and releases dead registers on their exact CFG edge.\n\
                The VM reuses dead exact-type cells within one frame and budgets\n\
                large drops per green task. See docs/design/memory.md.\n";

const REPORT_FOOTER: &str = "Every threaded or written line above is a value the engine does not copy:\n\
         it moves out of its place, the callee or the write mutates it in place\n\
         because nothing else holds it, and it goes back. A path costs one clone\n\
         per hop that something else really does share. A sent or taken value\n\
         crosses to another task by value: a copy shares its storage until either\n\
         side writes, and runtime observations count each crossing as a move or\n\
         a copy. A sliced value is made in O(1) and keeps its source's whole\n\
         storage alive while it lives; the runtime counters report the bytes a\n\
         `Bytes` slice retains and the bytes a separating write copies. A built\n\
         value names the VM layout and the native layout where it is known.\n\
         Native aggregate objects have typed fields after a 16-byte header.\n\n\
         WIR-M borrows read-only arguments, transfers last uses, and releases dead\n\
         registers on their exact CFG edge. Raw non-atomic headers answer uniqueness.\n\
         The VM reuses dead exact-type cells only within the same active frame.\n\
         It drains large drops by budget on their owning green task, and a task\n\
         that retires still holding drops hands them to the scheduler at the same\n\
         budget rather than paying for them in one step. Runtime event totals are\n\
         available through `wizc::memory::runtime_counters`.\n";

/// One place the engine decided not to copy, a value it hands to another task, or a value it builds.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Decision {
    /// `threaded`, `shared`, `written`, `sliced`, `sent`, `captured` or `built`; [`render`] explains each.
    pub kind: &'static str,
    /// The place as it is written in the source.
    pub place: String,
    /// How many hops of the path are uniquified on the way to the leaf.
    pub hops: usize,
    /// For a threaded or shared argument, what it was handed to.
    pub callee: Option<String>,
    /// For a crossing ([ADR-0132]): `move`, `move-if-unshared` or `copy`.
    pub crossing: Option<&'static str>,
    /// For a built value, the layout it gets ([ADR-0216]).
    pub layout: Option<String>,
    pub at: Location,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct FnMemory {
    pub function: String,
    pub at: Location,
    pub decisions: Vec<Decision>,
}

#[derive(Debug, serde::Serialize)]
pub struct DeclaredLayout {
    pub declaration: String,
    pub layout: String,
    pub at: Location,
}

#[derive(Debug, serde::Serialize)]
pub struct MemoryReport {
    pub functions: Vec<FnMemory>,
    pub declarations: Vec<DeclaredLayout>,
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

struct BodyScan<'scan> {
    session: &'scan Session,
    program: &'scan Program,
    body: &'scan Body,
    module_index: usize,
    list_elements: &'scan HashMap<Span, &'scan Ty>,
}

impl BodyScan<'_> {
    fn decisions(&self) -> Result<Vec<Decision>, ExplainError> {
        let builtins = &self.program.world.builtins;
        let mut decisions = Vec::new();
        for (pc, (op, span)) in self.body.code.iter().zip(&self.body.spans).enumerate() {
            if let Some(layout) = self.built_layout(op, *span) {
                decisions.push(Decision {
                    layout: Some(layout),
                    ..self.decision("built", 0, *span)?
                });
                continue;
            }
            match op {
                Op::Call(_, Callee::Builtin(id), start, 2, _)
                    if builtins[id.0 as usize].row.kind == Builtin::ChanSend =>
                {
                    self.push_sent(pc, start + 1, &mut decisions)?;
                }
                Op::Spawn(_, closure) => {
                    self.push_captures(pc, *closure, *span, &mut decisions)?;
                }
                Op::Call(_, callee, _, _, writebacks) => {
                    self.push_threaded(callee, *writebacks as usize, &mut decisions)?;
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

    /// The VM layout and the native layout facts known from a construction.
    fn built_layout(&self, op: &Op, span: Span) -> Option<String> {
        let (fields, variant) = match *op {
            Op::Call(_, Callee::Struct(_), _, count, 0) | Op::Tuple(_, _, count) => (count, false),
            Op::Call(_, Callee::Variant(..), _, count, 0) => (count, true),
            Op::Some(..) => (1, true),
            Op::None(..) | Op::VariantRef(..) => (0, true),
            Op::List(_, _, count) => return list_layout(self.list_elements.get(&span)?, count),
            Op::Call(_, Callee::Builtin(id), _, _, _)
                if self.program.world.builtins[id.0 as usize].row.kind == Builtin::ListNew =>
            {
                return list_layout(self.list_elements.get(&span)?, 0);
            }
            _ => return None,
        };
        Some(aggregate_layout(fields as usize, variant))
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
            Callee::Builtin(id) => Some(
                self.program.world.builtins[id.0 as usize]
                    .row
                    .name
                    .to_string(),
            ),
            _ => None,
        };
        for writeback in &self.program.writebacks[writebacks] {
            let kind = match writeback.source.mode {
                OperandMode::Copy => "shared",
                OperandMode::Move | OperandMode::Borrow => "threaded",
            };
            decisions.push(Decision {
                callee: callee.clone(),
                ..self.decision(kind, writeback.source.place.path, writeback.span)?
            });
        }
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
            crossing: None,
            layout: None,
            at: self.session.location_of(self.module_index, span)?,
        })
    }
}

/// Reference-count and reuse events on the calling OS thread since the last reset.
pub fn runtime_counters() -> RuntimeCounters {
    wizexec::interp::heap::counters()
}

/// A fresh counter interval; live objects and reuse pools are unchanged.
pub fn reset_runtime_counters() {
    wizexec::interp::heap::reset_counters();
}

/// Event collection stops; ownership and reclamation continue unchanged.
pub fn stop_runtime_counters() {
    wizexec::interp::heap::stop_counters();
}

/// The engine's decisions, read back out of the compiled program.
fn function_reports(session: &Session) -> Result<Vec<FnMemory>, ExplainError> {
    let units: Vec<ModuleUnit<'_>> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile_every(&session.checked, &units)?;

    let world = &session.checked.world;
    let derived = derived_bodies(session, &program);
    let list_elements: Vec<_> = session
        .modules
        .iter()
        .zip(session.checked.module_tables())
        .map(|(module, tables)| {
            if module.is_standard() {
                return HashMap::new();
            }
            let expressions = module.ast().written_exprs();
            tables
                .expr_tys
                .iter()
                .filter_map(|(id, ty)| {
                    let Ty::List(element) = ty else {
                        return None;
                    };
                    let expression = expressions.get(id.0 as usize)?;
                    matches!(expression.kind, ExprKind::List(_) | ExprKind::Call { .. })
                        .then_some((expression.span, element.as_ref()))
                })
                .collect()
        })
        .collect();
    let tests: std::collections::HashSet<_> =
        program.tests.iter().map(|body| body.0 as usize).collect();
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
            list_elements: &list_elements[module_index],
        };
        let decisions = scan.decisions()?;
        if decisions.is_empty() {
            continue;
        }
        reports.push(FnMemory {
            function: if tests.contains(&body_index) {
                format!("test \"{}\"", body.name)
            } else {
                body.name.clone()
            },
            at: session.location_of(module_index, body.span)?,
            decisions,
        });
    }
    reports.sort_by(|left, right| {
        (&left.at.file, left.at.span.start).cmp(&(&right.at.file, right.at.span.start))
    });
    Ok(reports)
}

/// The emitted decisions and the layouts of the program's declared aggregates.
pub fn explain(session: &Session) -> Result<MemoryReport, ExplainError> {
    let functions = function_reports(session)?;
    let mut declarations = Vec::new();
    let world = session.checked.world();
    for structure in &world.structs {
        let Some(module) = session.index_of_module(structure.module) else {
            continue;
        };
        if structure.item.is_none() || structure.generated || session.modules[module].is_standard()
        {
            continue;
        }
        declarations.push(DeclaredLayout {
            declaration: structure.name.clone(),
            layout: aggregate_layout(structure.fields.len(), false),
            at: session.location_of(module, structure.name_span)?,
        });
    }
    for enumeration in &world.enums {
        let Some((module, item)) = session
            .index_of_module(enumeration.module)
            .zip(enumeration.item)
        else {
            continue;
        };
        let source = &session.modules[module];
        if source.is_standard() {
            continue;
        }
        let Some(Item::Enum(written)) = source.ast().written_items().get(item as usize) else {
            continue;
        };
        if enumeration.variants.is_empty() {
            declarations.push(DeclaredLayout {
                declaration: enumeration.name.clone(),
                layout: "no values".to_string(),
                at: session.location_of(module, enumeration.name_span)?,
            });
        }
        for ((name, payload), variant) in enumeration.variants.iter().zip(&written.variants) {
            declarations.push(DeclaredLayout {
                declaration: format!("{}.{name}", enumeration.name),
                layout: aggregate_layout(payload.len(), true),
                at: session.location_of(module, variant.name.span)?,
            });
        }
    }
    declarations.sort_by(|left, right| {
        (&left.at.file, left.at.span.start).cmp(&(&right.at.file, right.at.span.start))
    });
    Ok(MemoryReport {
        functions,
        declarations,
    })
}

/// The human rendering of [`explain`], which the `--json` twin is the data for.
pub fn render(memory: &MemoryReport) -> String {
    let report = &memory.functions;
    let declarations = &memory.declarations;
    if report.is_empty() && declarations.is_empty() {
        return EMPTY_REPORT.to_string();
    }
    let mut text = String::new();
    for entry in declarations {
        let _ = writeln!(
            text,
            "{}: {}\n  {}\n",
            entry.declaration,
            short(&entry.at),
            entry.layout
        );
    }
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

fn aggregate_layout(fields: usize, variant: bool) -> String {
    if fields == 0 {
        if variant {
            "VM and native: no guest allocation, each value shares a static block".to_string()
        } else {
            "VM: no guest allocation, each value shares a process-wide block; native: one 16-byte block".to_string()
        }
    } else {
        let header = size_of::<BlockHeader>();
        format!(
            "VM: one block, a {header}-byte header and {fields} field{}, {} bytes; native: one typed block with a 16-byte header and type-sized fields",
            plural(fields),
            header + size_of::<Value>() * fields
        )
    }
}

fn list_layout(element: &Ty, count: u32) -> Option<String> {
    let Some((name, width)) = flat_width(element) else {
        return (count != 0).then(|| match element {
            Ty::Param(_) | Ty::Var(_) => {
                "VM and native: a list whose storage follows its element type".to_string()
            }
            _ => format!(
                "VM: a list of {}-byte values, one per element; native: a typed buffer with an element stride set by its type",
                size_of::<Value>()
            ),
        });
    };
    let form = if count == 0 {
        "an empty list, flat when populated with"
    } else {
        "a flat list of"
    };
    Some(format!(
        "VM and native: {form} {name}, {width} byte{} per element",
        plural(width)
    ))
}

/// A scalar element's name and width in a flat list.
fn flat_width(kind: &Ty) -> Option<(&'static str, usize)> {
    Some(match kind {
        Ty::Int => ("Int", size_of::<i64>()),
        Ty::Float => ("Float", size_of::<f64>()),
        Ty::Bool => ("Bool", 1),
        Ty::Fixed(kind) => (kind.name(), (kind.bits() / 8) as usize),
        Ty::Raw(kind) => (kind.name(), (kind.bits_kind().bits() / 8) as usize),
        _ => return None,
    })
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn crossing(class: OwnershipClass, mode: OperandMode) -> &'static str {
    match (class, mode) {
        (OwnershipClass::Linear | OwnershipClass::Resource, _) => "move",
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
    let Some((module, site, _)) = thunk.site else {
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
        .zip(&program.world.fns)
        .filter(|(_, lowered)| world.is_derived(world.fn_id(lowered.module, lowered.site)))
        .map(|(body, _)| body.0 as usize)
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
        ("shared", Some(callee)) => {
            format!("shared with its place around `{callee}`, so a write there copies it")
        }
        ("shared", None) => "shared with its place, so a write there copies it".to_string(),
        ("sent", _) => format!("sent to another task, {crossed}"),
        ("captured", _) => format!("taken by a spawned task, {crossed}"),
        ("sliced", _) => {
            "a window over shared storage, which it keeps alive while it lives".to_string()
        }
        ("built", _) => decision.layout.clone().unwrap_or_default(),
        _ => "written through".to_string(),
    }
}

fn whole_local(place: Place) -> Option<u32> {
    match place.root {
        Root::Local(local) if place.path == 0 => Some(local),
        _ => None,
    }
}
