use std::fmt::Write as _;

use crate::machine::{Failure, Kind};
use crate::term::{Program, Site};

/// A long recursion repeats one frame, so its two ends show and the middle is counted.
const TRACE_ENDS: usize = 8;

/// The root's failure as spec/07 shows it: the first line, the site, the stack innermost first, then
/// every suppressed cause in order.
pub(crate) fn failure(program: &Program, failure: &Failure) -> String {
    let mut text = format!("{}\n", summary(failure));
    line(&mut text, &format!("  --> {}", site(program, failure.site)));
    let frames: Vec<_> = failure.stack.iter().rev().collect();
    let shown = |text: &mut String, (name, at): &(std::rc::Rc<str>, Site)| {
        line(text, &format!("  in {name} at {}", site(program, *at)));
    };
    if frames.len() <= TRACE_ENDS * 2 + 1 {
        for frame in frames {
            shown(&mut text, frame);
        }
    } else {
        for frame in &frames[..TRACE_ENDS] {
            shown(&mut text, frame);
        }
        line(
            &mut text,
            &format!("  ... {} more frames ...", frames.len() - TRACE_ENDS * 2),
        );
        for frame in &frames[frames.len() - TRACE_ENDS..] {
            shown(&mut text, frame);
        }
    }
    for cause in causes(failure) {
        suppressed_cause(program, cause, &mut text);
    }
    text
}

/// What a termination shows: only its suppressed causes, when it has any.
pub(crate) fn suppressed(program: &Program, failure: &Failure) -> Option<String> {
    let mut text = String::new();
    for cause in causes(failure) {
        if let Kind::Terminate(code) = cause.kind {
            line(&mut text, &format!("suppressed exit({code})"));
            line(&mut text, &format!("  --> {}", site(program, cause.site)));
        } else if cause.kind != Kind::Cancel {
            suppressed_cause(program, cause, &mut text);
        }
    }
    (!text.is_empty()).then_some(text)
}

/// Every cause suppressed under `failure`, each followed by its own, in the order they were suppressed.
pub(crate) fn causes(failure: &Failure) -> impl Iterator<Item = &Failure> {
    let mut pending: Vec<&Failure> = failure.suppressed.iter().rev().collect();
    std::iter::from_fn(move || {
        let cause = pending.pop()?;
        pending.extend(cause.suppressed.iter().rev());
        Some(cause)
    })
}

fn suppressed_cause(program: &Program, cause: &Failure, text: &mut String) {
    match cause.kind {
        Kind::Limit { .. } | Kind::ComponentFuel(_) | Kind::ComponentTrap => {
            line(text, &format!("suppressed {}", headline(cause)));
        }
        Kind::Panic | Kind::Terminate(_) | Kind::Cancel | Kind::Deadlock => {
            line(text, &format!("suppressed panic: {}", cause.message));
        }
    }
    line(text, &format!("  --> {}", site(program, cause.site)));
}

/// The first line of a failure's report, which `Fault.summary()` answers.
pub(crate) fn summary(failure: &Failure) -> String {
    match failure.kind {
        Kind::Limit { .. } | Kind::ComponentFuel(_) => headline(failure),
        Kind::Panic | Kind::ComponentTrap | Kind::Terminate(_) | Kind::Cancel | Kind::Deadlock => {
            format!("panic: {}", failure.message)
        }
    }
}

pub(crate) fn headline(failure: &Failure) -> String {
    match failure.kind {
        Kind::Limit { limit, attempted } => format!(
            "resource limit reached: guest-call-depth (limit {limit}, attempted {attempted})"
        ),
        Kind::ComponentFuel(limit) => format!(
            "resource limit reached: component-fuel (limit {limit}, attempted {})",
            limit + 1
        ),
        Kind::Panic | Kind::ComponentTrap | Kind::Terminate(_) | Kind::Cancel | Kind::Deadlock => {
            failure.message.clone()
        }
    }
}

pub(crate) fn site(program: &Program, site: Site) -> &str {
    &program.sites[site.0 as usize]
}

fn line(text: &mut String, content: &str) {
    writeln!(text, "{content}").expect("a String accepts every write");
}
