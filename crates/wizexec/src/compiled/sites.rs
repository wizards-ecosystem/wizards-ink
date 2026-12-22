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

impl Site {
    pub fn has_function(self) -> bool {
        self.function.len != 0
    }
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
    if let Cause::Entry(text) = &failure.cause {
        return format!("{text}\n");
    }
    let mut rendered = String::new();
    if !matches!(failure.cause, Cause::Termination(_) | Cause::Flush) {
        if !failure.cause.is_resource_limit() {
            rendered.push_str("panic: ");
        }
        rendered.push_str(
            &failure
                .origin
                .as_ref()
                .filter(|_| !matches!(failure.cause, Cause::ResourceLimit(_)))
                .map_or_else(|| message(&failure.cause), |origin| origin.message.clone()),
        );
        rendered.push('\n');
        writeln!(rendered, "  --> {}", location(failure, sites, names))
            .expect("a String accepts every write");

        let supervisors = failure.supervisors.len();
        let visible = (0..supervisors + failure.trace.len()).filter(|&index| {
            index
                .checked_sub(supervisors)
                .is_none_or(|at| site_at(sites, failure.frame(at)).has_function())
        });
        let frames = visible.clone().count();
        if frames <= TRACE_ENDS * 2 + 1 {
            for index in visible {
                frame(&mut rendered, failure, index, sites, names);
            }
        } else {
            for index in visible.clone().take(TRACE_ENDS) {
                frame(&mut rendered, failure, index, sites, names);
            }
            writeln!(
                rendered,
                "  ... {} more frames ...",
                frames - TRACE_ENDS * 2
            )
            .expect("a String accepts every write");
            for index in visible.skip(frames - TRACE_ENDS) {
                frame(&mut rendered, failure, index, sites, names);
            }
        }
    }

    let flush = matches!(failure.cause, Cause::Flush);
    let termination_view = matches!(failure.cause, Cause::Termination(_) | Cause::Flush);
    let mut pending: Vec<_> = failure
        .suppressed
        .iter()
        .rev()
        .map(|failure| (failure, true))
        .collect();
    while let Some((suppressed, direct)) = pending.pop() {
        pending.extend(
            suppressed
                .suppressed
                .iter()
                .rev()
                .map(|failure| (failure, false)),
        );
        if termination_view && matches!(suppressed.cause, Cause::Interrupted) {
            continue;
        }
        if flush && direct && matches!(suppressed.cause, Cause::Termination(0)) {
            continue;
        }
        if let Cause::Termination(code) = suppressed.cause {
            if termination_view {
                writeln!(rendered, "suppressed exit({code})")
                    .expect("a String accepts every write");
            } else {
                writeln!(rendered, "suppressed panic: exit({code})")
                    .expect("a String accepts every write");
            }
        } else if suppressed.cause.is_resource_limit()
            || matches!(suppressed.cause, Cause::ComponentTrap(_))
        {
            writeln!(rendered, "suppressed {}", message(&suppressed.cause))
                .expect("a String accepts every write");
        } else {
            writeln!(rendered, "suppressed panic: {}", message(&suppressed.cause))
                .expect("a String accepts every write");
        }
        writeln!(rendered, "  --> {}", location(suppressed, sites, names))
            .expect("a String accepts every write");
        if matches!(
            suppressed.cause,
            Cause::Memory(Refused::Exhausted) | Cause::Postponed
        ) && suppressed.suppressed.is_empty()
        {
            let before = pending.len();
            while pending.last().is_some_and(|(next, _)| {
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
    if flush {
        rendered.push_str("panic: write to standard output failed\n");
    }
    rendered
}

pub fn message(cause: &Cause) -> String {
    match cause {
        Cause::Deadlock => "every task is blocked: the program cannot make progress".to_owned(),
        Cause::Interrupted => "task cancelled".to_owned(),
        Cause::Termination(code) => format!("exit({code})"),
        Cause::Flush => "write to standard output failed".to_owned(),
        Cause::Entry(message) | Cause::Panic(message) => message.clone(),
        Cause::ComponentTrap(fault) => fault.to_string(),
        Cause::ResourceLimit(limit) => limit.to_string(),
        Cause::Trap(kind) => kind.message().to_owned(),
        Cause::Depth {
            limit, attempted, ..
        } => format!(
            "resource limit reached: guest-call-depth (limit {limit}, attempted {attempted})"
        ),
        Cause::FrameMemory(refusal) | Cause::Memory(Refused::Limit(refusal)) => {
            let crate::execution::MemoryLimit {
                limit, attempted, ..
            } = **refusal;
            format!("resource limit reached: guest-memory (limit {limit}, attempted {attempted})")
        }
        Cause::Memory(Refused::Exhausted) | Cause::Postponed => "host allocation failed".to_owned(),
    }
}

pub(super) fn location<'data>(
    failure: &'data Failure,
    sites: &'data [Site],
    names: &'data str,
) -> &'data str {
    if let Some(location) = failure
        .origin
        .as_ref()
        .and_then(|origin| origin.location.as_deref())
    {
        return location;
    }
    failure
        .source_site()
        .map_or("host entry (source caller unavailable)", |site| {
            site_at(sites, site).location.text(names)
        })
}

fn frame(rendered: &mut String, failure: &Failure, index: usize, sites: &[Site], names: &str) {
    if index < failure.supervisors.len() {
        let site = failure.supervisors[index];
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
