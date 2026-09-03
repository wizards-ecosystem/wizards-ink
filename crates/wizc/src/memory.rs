//! `wzi explain-memory` — what the memory engine decided, and where.
//!
//! Every decision here is one the compiler actually made, read back out of
//! the code it emitted rather than predicted from the source. What the engine
//! does not decide yet is said plainly at the end of the report: a claim about
//! memory that the compiler cannot back is worse than no claim
//! ([docs/design/memory.md]).

use serde::Serialize;

use crate::api::{Location, Session};
use crate::interp::ModuleUnit;
use crate::vm::code::{Body, Callee, Op, Proj};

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

/// One place the engine decided not to copy.
#[derive(Clone, Serialize)]
pub struct Decision {
    /// `threaded` — a `&` argument, moved out of its place and put back.
    /// `written` — an assignment through a path, which threads the same way.
    pub kind: &'static str,
    /// The place as it is written in the source.
    pub place: String,
    /// How many hops of the path are uniquified on the way to the leaf.
    pub hops: usize,
    /// For a threaded argument, what it was handed to.
    pub callee: Option<String>,
    pub at: Location,
}

#[derive(Clone, Serialize)]
pub struct FnMemory {
    pub function: String,
    pub at: Location,
    pub decisions: Vec<Decision>,
}

/// Reads the engine's decisions back out of the compiled program.
pub fn explain(session: &Session) -> Result<Vec<FnMemory>, crate::interp::ExecutionError> {
    let units: Vec<ModuleUnit> = session.modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units)?;

    let mut out = Vec::new();
    for body in &program.bodies {
        let world = &session.checked.world;
        if world.is_prelude(body.module) {
            continue;
        }
        let Some(index) = session.index_of_module(body.module) else {
            continue;
        };
        let decisions: Vec<Decision> = body
            .code
            .iter()
            .zip(&body.spans)
            .enumerate()
            .filter_map(|(at, (op, span))| {
                let (kind, path) = match op {
                    Op::TakePlace(_, _, path) => ("threaded", *path),
                    Op::WritePath(_, path, _)
                    | Op::TakeWritePath(_, path, _)
                    | Op::TupleWrite(_, path, _, _) => ("written", *path),
                    _ => return None,
                };
                let hops = program.paths[path as usize]
                    .iter()
                    .filter(|proj| !matches!(proj, Proj::Slice(..)))
                    .count();
                Some(Decision {
                    kind,
                    place: session.text_of(index, *span),
                    hops,
                    callee: (kind == "threaded")
                        .then(|| callee_after(session, body, at))
                        .flatten(),
                    at: session.location_of(index, *span),
                })
            })
            .collect();
        if decisions.is_empty() {
            continue;
        }
        out.push(FnMemory {
            function: body.name.clone(),
            at: session.location_of(index, body.span),
            decisions,
        });
    }
    out.sort_by(|a, b| (&a.at.file, a.at.span.start).cmp(&(&b.at.file, b.at.span.start)));
    Ok(out)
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
        text.push_str(&format!("{} — {}\n", entry.function, short(&entry.at)));
        let width = entry
            .decisions
            .iter()
            .map(|d| d.place.chars().count())
            .max()
            .unwrap_or(0);
        for decision in &entry.decisions {
            let what = match (decision.kind, &decision.callee) {
                ("threaded", Some(callee)) => format!("moved out and put back around `{callee}`"),
                ("threaded", None) => "moved out and put back".to_string(),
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
        "Every line above is a value the engine does not copy: it moves out of its\n\
         place, the callee or the write mutates it in place because nothing else\n\
         holds it, and it goes back. A path costs one clone per hop that something\n\
         else really does share.\n\n\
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

/// What the call that a take was made for is calling.
///
/// A take is emitted immediately before its call, so the next `Call` in the
/// code is the one it was made for.
fn callee_after(session: &Session, body: &Body, from: usize) -> Option<String> {
    let world = &session.checked.world;
    body.code[from..]
        .iter()
        .find_map(|op| match op {
            Op::Call(_, Callee::Fn(id), ..) => Some(world.fn_info(*id).name.clone()),
            Op::Call(_, Callee::Builtin(id), ..) => Some(world.builtin(*id).name.to_string()),
            Op::Call(..) => Some(String::new()),
            _ => None,
        })
        .filter(|name| !name.is_empty())
}

fn short(at: &Location) -> String {
    format!("{}:{}", at.file, at.start.line + 1)
}
