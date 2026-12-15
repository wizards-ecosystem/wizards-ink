use std::fmt::Write as _;

use super::abi::SiteId;
use super::alloc::Refused;
use super::failure::{Cause, Failure};

const TRACE_ENDS: usize = 8;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub offset: u32,
    pub len: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    pub function: Name,
    pub location: Name,
    pub declaration: Name,
}

impl Name {
    pub(super) fn text(self, names: &str) -> &str {
        let start = self.offset as usize;
        let end = start
            .checked_add(self.len as usize)
            .expect("compiled name length fits the table");
        names
            .get(start..end)
            .expect("compiled name is UTF-8 within the table")
    }
}

pub fn render(failure: &Failure, sites: &[Site], names: &str) -> String {
    let mut rendered = String::new();
    let limit = matches!(failure.cause, Cause::Depth { .. } | Cause::Memory(_));
    if !limit {
        rendered.push_str("panic: ");
    }
    rendered.push_str(&message(&failure.cause));
    rendered.push('\n');
    writeln!(rendered, "  --> {}", location(failure, sites, names))
        .expect("a String accepts every write");

    let frames = failure.trace.len() + failure.supervisors.len();
    if frames <= TRACE_ENDS * 2 + 1 {
        for index in 0..frames {
            frame(&mut rendered, failure, index, sites, names);
        }
    } else {
        for index in 0..TRACE_ENDS {
            frame(&mut rendered, failure, index, sites, names);
        }
        writeln!(
            rendered,
            "  ... {} more frames ...",
            frames - TRACE_ENDS * 2
        )
        .expect("a String accepts every write");
        for index in frames - TRACE_ENDS..frames {
            frame(&mut rendered, failure, index, sites, names);
        }
    }

    let mut pending: Vec<_> = failure.suppressed.iter().rev().collect();
    while let Some(suppressed) = pending.pop() {
        pending.extend(suppressed.suppressed.iter().rev());
        if matches!(suppressed.cause, Cause::Interrupted) {
            continue;
        }
        if matches!(suppressed.cause, Cause::Depth { .. } | Cause::Memory(_)) {
            writeln!(rendered, "suppressed {}", message(&suppressed.cause))
                .expect("a String accepts every write");
        } else {
            writeln!(rendered, "suppressed panic: {}", message(&suppressed.cause))
                .expect("a String accepts every write");
        }
        writeln!(rendered, "  --> {}", location(suppressed, sites, names))
            .expect("a String accepts every write");
        if matches!(suppressed.cause, Cause::Memory(Refused::Exhausted))
            && suppressed.suppressed.is_empty()
        {
            let before = pending.len();
            while pending.last().is_some_and(|next| {
                next.cause == suppressed.cause
                    && next.suppressed.is_empty()
                    && next.trace.first() == suppressed.trace.first()
            }) {
                pending.pop();
            }
            if pending.len() < before {
                writeln!(
                    rendered,
                    "  ... {} more identical failures ...",
                    before - pending.len()
                )
                .expect("a String accepts every write");
            }
        }
    }
    rendered
}

pub(super) fn message(cause: &Cause) -> String {
    match cause {
        Cause::Deadlock => "every task is blocked: the program cannot make progress".to_owned(),
        Cause::Interrupted => "task cancelled".to_owned(),
        Cause::Panic(message) => message.clone(),
        Cause::Trap(kind) => kind.message().to_owned(),
        Cause::Depth { limit, attempted } => format!(
            "resource limit reached: guest-call-depth (limit {limit}, attempted {attempted})"
        ),
        Cause::Memory(Refused::Limit { limit, attempted }) => {
            format!("resource limit reached: guest-memory (limit {limit}, attempted {attempted})")
        }
        Cause::Memory(Refused::Exhausted) => {
            "resource limit reached: guest-memory (allocation failed)".to_owned()
        }
    }
}

pub(super) fn location<'data>(
    failure: &Failure,
    sites: &'data [Site],
    names: &'data str,
) -> &'data str {
    let caller = usize::from(matches!(failure.cause, Cause::Depth { .. }));
    failure
        .trace
        .get(caller)
        .map_or("host entry (source caller unavailable)", |&site| {
            site_at(sites, site).location.text(names)
        })
}

fn frame(rendered: &mut String, failure: &Failure, index: usize, sites: &[Site], names: &str) {
    if index < failure.supervisors.len() {
        let site = failure.supervisors[failure.supervisors.len() - 1 - index];
        let at = site_at(sites, site).location.text(names);
        writeln!(rendered, "  in supervise at {at}").expect("a String accepts every write");
        return;
    }
    let index = index - failure.supervisors.len();
    let trace = &failure.trace;
    let current = site_at(sites, failure.frame(index));
    let at = trace.get(index + 1).map_or_else(
        || current.declaration.text(names),
        |&caller| site_at(sites, caller).location.text(names),
    );
    writeln!(rendered, "  in {} at {at}", current.function.text(names))
        .expect("a String accepts every write");
}

fn site_at(sites: &[Site], id: SiteId) -> Site {
    sites
        .get(id.0 as usize)
        .copied()
        .expect("compiled site belongs to the table")
}
