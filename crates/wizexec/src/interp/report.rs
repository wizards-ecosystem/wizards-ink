//! How a run ends, the same on every engine: the entry's arguments from its launch, its exit status, and its
//! failure rendered from the program's names and locations.

use std::fmt::Write as _;

use wizir::ids::{FnId, MainAbi, MainEntry, ModuleId, StructId};
use wizir::run_world::{Locations, RunWorld};
use wizir::span::Span;

use crate::authority::Launch;
use crate::execution::{FailureCause, FailureSite};
use crate::runtime::RuntimeDriver;

use super::value::{self, Value, WzList};
use super::{Panic, RunOutcome, StackEntry, builtins};

/// How many frames to print at each end of a long stack trace.
const TRACE_ENDS: usize = 8;

/// Where a module's span is, as a failure shows it.
pub trait Locate {
    fn locate(&self, module: ModuleId, span: Span) -> String;
}

impl Locate for Locations {
    fn locate(&self, module: ModuleId, span: Span) -> String {
        let (path, source) = self
            .module(module)
            .expect("every module the checker saw is in the program's locations");
        position(path, source, span.start as usize)
    }
}

/// What the checked entry ABI takes, the only place a `Caps` is made.
pub fn entry_args(caps: StructId, entry: MainEntry, launch: &Launch) -> Vec<Value> {
    match entry.abi {
        MainAbi::Ambient => Vec::new(),
        MainAbi::RootCaps => vec![root_value(caps, launch)],
    }
}

/// The one `Caps` a launch makes: from the root it was granted, and nowhere else.
pub fn root_value(caps: StructId, launch: &Launch) -> Value {
    let root = launch.root();
    let granted = root.effects().iter().cloned().map(Value::str);
    let bounds = root.bounds().iter().map(|bound| {
        Value::new_tuple([
            Value::str(bound.effect.clone()),
            Value::str(bound.target.clone()),
        ])
    });
    Value::new_struct(
        caps,
        [
            Value::List(WzList::from_values(granted)),
            Value::List(WzList::from_values(bounds)),
        ],
    )
}

pub fn main_outcome(
    result: Result<Value, Box<Panic>>,
    world: &RunWorld,
    units: &(impl Locate + ?Sized),
    driver: &mut dyn RuntimeDriver,
    main: FnId,
) -> RunOutcome {
    let outcome = match result {
        Ok(Value::Enum(payload)) if payload.id() == world.result.0 && payload.variant() == 1 => {
            let text = value::render_display(&payload[0], world);
            RunOutcome {
                entry_error: Some(text),
                ..RunOutcome::exited(1)
            }
        }
        Ok(_) => RunOutcome::exited(0),
        Err(panic) => {
            if let Some(requested) = panic.cause.termination() {
                let cleanup_failed = suppressed_causes(&panic).any(|failure| {
                    failure.cause.termination().is_none() && !failure.cause.is_cancellation()
                });
                let has_suppressed =
                    suppressed_causes(&panic).any(|failure| !failure.cause.is_cancellation());
                let code = if requested == 0 && cleanup_failed {
                    1
                } else {
                    requested
                };
                let failure = has_suppressed.then(|| render_suppressed(&panic, units));
                RunOutcome {
                    failure,
                    failure_detail: Some(*panic),
                    ..RunOutcome::exited(code)
                }
            } else {
                RunOutcome {
                    failure: Some(render_with(&panic, units)),
                    failure_detail: Some(*panic),
                    ..RunOutcome::exited(1)
                }
            }
        }
    };
    match driver.finish() {
        Err(_) if outcome.code == 0 => {
            let entry = &world.fns[main.0 as usize];
            let mut failed = Panic::new(
                builtins::STDOUT_FAILED.to_string(),
                FailureCause::Panic,
                entry.module,
                entry.span,
                Vec::new(),
            );
            failed.suppressed.extend(outcome.failure_detail);
            let flush = format!("panic: {}\n", builtins::STDOUT_FAILED);
            RunOutcome {
                code: 1,
                failure: Some(outcome.failure.unwrap_or_default() + &flush),
                failure_detail: Some(failed),
                ..outcome
            }
        }
        _ => outcome,
    }
}

/// A run that failed before its entry returned: the driver finishes, and a failed final flush adds nothing to a
/// failure already reported with status 1.
pub fn finished(driver: &mut dyn RuntimeDriver, outcome: RunOutcome) -> RunOutcome {
    let _ = driver.finish();
    outcome
}

pub fn render_with(panic: &Panic, units: &(impl Locate + ?Sized)) -> String {
    let mut rendered = match &panic.cause {
        FailureCause::ResourceLimit(limit) => format!("{limit}\n"),
        _ => format!("panic: {}\n", panic.message),
    };
    writeln!(rendered, "  --> {}", failure_location(panic, units))
        .expect("a String accepts every write");
    // A runaway recursion repeats one frame, so only the two ends print and the middle is counted.
    let frames: Vec<&StackEntry> = panic.stack.iter().rev().collect();
    let frame = |entry: &StackEntry, rendered: &mut String| {
        writeln!(
            rendered,
            "  in {} at {}",
            entry.name,
            units.locate(entry.module, entry.span)
        )
        .expect("a String accepts every write");
    };
    if frames.len() <= TRACE_ENDS * 2 + 1 {
        for entry in frames {
            frame(entry, &mut rendered);
        }
    } else {
        for entry in &frames[..TRACE_ENDS] {
            frame(entry, &mut rendered);
        }
        writeln!(
            rendered,
            "  ... {} more frames ...",
            frames.len() - TRACE_ENDS * 2
        )
        .expect("a String accepts every write");
        for entry in &frames[frames.len() - TRACE_ENDS..] {
            frame(entry, &mut rendered);
        }
    }
    for suppressed in suppressed_causes(panic) {
        render_one_suppressed(suppressed, units, &mut rendered);
    }
    rendered
}

pub fn suppressed_causes(panic: &Panic) -> impl Iterator<Item = &Panic> {
    let mut pending = panic.suppressed.iter().rev().collect::<Vec<_>>();
    std::iter::from_fn(move || {
        let failure = pending.pop()?;
        pending.extend(failure.suppressed.iter().rev());
        Some(failure)
    })
}

fn render_suppressed(panic: &Panic, units: &(impl Locate + ?Sized)) -> String {
    let mut rendered = String::new();
    for suppressed in suppressed_causes(panic) {
        if let Some(code) = suppressed.cause.termination() {
            writeln!(
                rendered,
                "suppressed exit({code})\n  --> {}",
                units.locate(suppressed.module, suppressed.span)
            )
            .expect("a String accepts every write");
        } else if !suppressed.cause.is_cancellation() {
            render_one_suppressed(suppressed, units, &mut rendered);
        }
    }
    rendered
}

pub fn failure_location(panic: &Panic, units: &(impl Locate + ?Sized)) -> String {
    match &panic.cause {
        FailureCause::ResourceLimit(limit) => match limit.site {
            FailureSite::HostEntry => "host entry (source caller unavailable)".to_string(),
            FailureSite::Source { module, span } => units.locate(module, span),
        },
        _ => units.locate(panic.module, panic.span),
    }
}

/// `path:line:column` of byte `start` in `source`, counting lines as an editor does.
pub fn position(path: &str, source: &str, start: usize) -> String {
    let head = &source[..start];
    let line_ends =
        head.matches('\n').count() + head.matches('\r').count() - head.matches("\r\n").count();
    let line_start = head.rfind(['\n', '\r']).map_or(0, |end| end + 1);
    let column = head[line_start..].chars().count() + 1;
    format!("{path}:{}:{column}", line_ends + 1)
}

fn render_one_suppressed(panic: &Panic, units: &(impl Locate + ?Sized), rendered: &mut String) {
    match &panic.cause {
        FailureCause::ResourceLimit(limit) => writeln!(rendered, "suppressed {limit}"),
        FailureCause::ComponentTrap(fault) => writeln!(rendered, "suppressed {fault}"),
        _ => writeln!(rendered, "suppressed panic: {}", panic.message),
    }
    .expect("a String accepts every write");
    writeln!(rendered, "  --> {}", failure_location(panic, units))
        .expect("a String accepts every write");
}
