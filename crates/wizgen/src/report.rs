use std::sync::Arc;

use wizexec::compiled::abi::SiteId;
use wizexec::compiled::failure::{Cause, Failure};
use wizexec::execution::{
    Budget, CallableIdentity, ConfigurationError, FailureCause, FailureSite, ResourceLimit,
};
use wizexec::interp::{Panic, RunOutcome, StackEntry};
use wizir::code::Program;
use wizir::ids::ModuleId;
use wizir::span::Span;

use crate::lower::Executable;

pub(super) fn outcome(
    program: &Program,
    executable: &Executable,
    result: Result<Result<(), Failure>, ConfigurationError>,
) -> RunOutcome {
    let failure = match result {
        Err(error) => return RunOutcome::configuration_refusal(error),
        Ok(Ok(())) => return RunOutcome::exited(0),
        Ok(Err(failure)) => failure,
    };
    let mut failure = failure;
    if let Cause::Entry(message) = &failure.cause {
        return RunOutcome {
            entry_error: Some(message.clone()),
            ..RunOutcome::exited(1)
        };
    }
    annotate_locations(program, &mut failure);
    let code = failure.exit_code();
    let rendered = if matches!(failure.cause, Cause::Termination(_)) {
        has_visible_suppressed(&failure).then(|| executable.render(&failure))
    } else {
        Some(executable.render(&failure))
    };
    RunOutcome {
        code,
        failure: rendered,
        failure_detail: Some(detail(program, executable, &failure)),
        ..RunOutcome::exited(code)
    }
}

fn annotate_locations(program: &Program, failure: &mut Failure) {
    let mut pending = vec![failure];
    while let Some(node) = pending.pop() {
        if let Some(origin) = &mut node.origin {
            if !matches!(&node.cause, Cause::ResourceLimit(limit) if matches!(limit.site, FailureSite::HostEntry))
            {
                if let Some((path, source)) = program.locations.module(origin.module) {
                    origin.location = Some(wizexec::interp::report::position(
                        path,
                        source,
                        origin.span.start as usize,
                    ));
                }
            }
        }
        pending.extend(&mut node.suppressed);
    }
}

fn has_visible_suppressed(failure: &Failure) -> bool {
    let mut pending: Vec<_> = failure.suppressed.iter().collect();
    while let Some(next) = pending.pop() {
        if !matches!(next.cause, Cause::Interrupted) {
            return true;
        }
        pending.extend(&next.suppressed);
    }
    false
}

fn detail(program: &Program, executable: &Executable, failure: &Failure) -> Panic {
    enum Step<'a> {
        Enter(&'a Failure),
        Finish(&'a Failure),
    }
    let mut pending = vec![Step::Enter(failure)];
    let mut complete = Vec::<Panic>::new();
    while let Some(step) = pending.pop() {
        match step {
            Step::Enter(node) => {
                pending.push(Step::Finish(node));
                pending.extend(node.suppressed.iter().rev().map(Step::Enter));
            }
            Step::Finish(node) => {
                let (module, span) = location(program, executable, node);
                let (message, cause) = cause(program, executable, node);
                let mut panic = Panic::new(
                    message,
                    cause,
                    module,
                    span,
                    stack(program, executable, node),
                );
                panic.suppressed = complete.split_off(complete.len() - node.suppressed.len());
                complete.push(panic);
            }
        }
    }
    complete.pop().expect("one native failure")
}

fn cause(program: &Program, executable: &Executable, failure: &Failure) -> (String, FailureCause) {
    use wizexec::compiled::sites::message;
    let text = failure
        .origin
        .as_ref()
        .map_or_else(|| message(&failure.cause), |origin| origin.message.clone());
    let kind = match &failure.cause {
        Cause::Interrupted => FailureCause::Cancellation,
        Cause::Deadlock => FailureCause::Deadlock,
        Cause::Termination(code) => FailureCause::Termination(*code),
        Cause::ComponentTrap(fault) => FailureCause::ComponentTrap((**fault).clone()),
        Cause::ResourceLimit(limit) => FailureCause::ResourceLimit((**limit).clone()),
        Cause::Depth { limit, attempted } => {
            let (module, span) = location(program, executable, failure);
            let callee = failure
                .trace
                .first()
                .map(|&id| {
                    let (body, _) = executable.site(id);
                    program.body(body)
                })
                .or_else(|| {
                    program
                        .main
                        .map(|entry| program.body(program.fns[entry.function.0 as usize]))
                });
            let callee = callee.map_or(
                CallableIdentity {
                    module,
                    span,
                    name: "host entry".to_owned(),
                },
                |body| CallableIdentity {
                    module: body.module,
                    span: body.span,
                    name: body.name.clone(),
                },
            );
            FailureCause::ResourceLimit(ResourceLimit {
                budget: Budget::CallDepth,
                limit: u64::from(*limit),
                attempted: u64::from(*attempted),
                task: failure.task,
                site: if failure.trace.is_empty() {
                    FailureSite::HostEntry
                } else {
                    FailureSite::Source { module, span }
                },
                callee,
            })
        }
        Cause::Flush | Cause::Entry(_) | Cause::Panic(_) | Cause::Trap(_) | Cause::Memory(_) => {
            FailureCause::Panic
        }
    };
    (text, kind)
}

fn location(program: &Program, executable: &Executable, failure: &Failure) -> (ModuleId, Span) {
    if let Some(origin) = &failure.origin {
        return (origin.module, origin.span);
    }
    let at = usize::from(matches!(failure.cause, Cause::Depth { .. }));
    if let Some(&site) = failure.trace.get(at) {
        return site_location(program, executable, site);
    }
    if let Some(entry) = program.main {
        let body = program.body(program.fns[entry.function.0 as usize]);
        return (body.module, body.span);
    }
    (ModuleId(0), Span::new(0, 0))
}

fn site_location(program: &Program, executable: &Executable, site: SiteId) -> (ModuleId, Span) {
    let (id, pc) = executable.site(site);
    let body = program.body(id);
    (body.module, body.spans[pc as usize])
}

fn stack(program: &Program, executable: &Executable, failure: &Failure) -> Vec<StackEntry> {
    let mut rendered = Vec::new();
    for &site in &failure.supervisors {
        let (module, span) = site_location(program, executable, site);
        rendered.push(StackEntry {
            name: Arc::from("supervise"),
            module,
            span,
        });
    }
    for index in 0..failure.trace.len() {
        let (id, _) = executable.site(failure.frame(index));
        let body = program.body(id);
        let span = failure.trace.get(index + 1).map_or(body.span, |&site| {
            site_location(program, executable, site).1
        });
        rendered.push(StackEntry {
            name: Arc::from(body.name.as_str()),
            module: body.module,
            span,
        });
    }
    rendered.reverse();
    if let Some(origin) = &failure.origin {
        rendered.extend(origin.stack.iter().map(|frame| StackEntry {
            name: frame.name.clone(),
            module: frame.module,
            span: frame.span,
        }));
    }
    rendered
}
