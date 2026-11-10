use serde_json::{Value, json};

use crate::execution::{FailureCause, FailureSite};
use crate::span::Span;

use super::Panic;

impl PartialEq for Panic {
    fn eq(&self, other: &Self) -> bool {
        // Cleanup cursors are execution state, not failure identity.
        let mut pending = vec![(self, other)];
        while let Some((left, right)) = pending.pop() {
            if left.message != right.message
                || left.cause != right.cause
                || left.module != right.module
                || left.span != right.span
                || left.stack != right.stack
                || left.suppressed.len() != right.suppressed.len()
            {
                return false;
            }
            pending.extend(left.suppressed.iter().zip(&right.suppressed).rev());
        }
        true
    }
}

impl Eq for Panic {}

impl Panic {
    pub fn to_json(&self) -> Value {
        enum Step<'panic> {
            Enter(&'panic Panic),
            Finish(&'panic Panic),
        }

        let mut steps = vec![Step::Enter(self)];
        let mut values = Vec::new();
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(failure) => {
                    steps.push(Step::Finish(failure));
                    steps.extend(failure.suppressed.iter().rev().map(Step::Enter));
                }
                Step::Finish(failure) => {
                    let suppressed = values.split_off(values.len() - failure.suppressed.len());
                    values.push(failure_json(failure, suppressed));
                }
            }
        }
        values.pop().expect("one root failure")
    }
}

fn failure_json(failure: &Panic, suppressed: Vec<Value>) -> Value {
    let mut value = json!({
        "kind": failure.cause.kind(),
        "message": failure.message,
        "module": failure.module.0,
        "span": span_json(failure.span),
        "stack": failure.stack.iter().map(|entry| json!({
            "name": entry.name,
            "module": entry.module.0,
            "span": span_json(entry.span),
        })).collect::<Vec<_>>(),
    });
    value["suppressed"] = Value::Array(suppressed);
    match &failure.cause {
        FailureCause::ResourceLimit(limit) => {
            value["budget"] = json!(crate::execution::ResourceLimit::BUDGET);
            value["limit"] = json!(limit.limit);
            value["attempted"] = json!(limit.attempted);
            value["task"] = json!({
                "slot": limit.task.slot(),
                "generation": limit.task.generation(),
            });
            value["callee"] = json!({
                "module": limit.callee.module.0,
                "name": limit.callee.name,
                "span": span_json(limit.callee.span),
            });
            value["site"] = match limit.site {
                FailureSite::Source { module, span } => json!({
                    "kind": "source",
                    "module": module.0,
                    "span": span_json(span),
                }),
                FailureSite::HostEntry => json!({ "kind": "host-entry" }),
            };
        }
        FailureCause::ComponentTrap(fault) => {
            value["component"] = json!(fault.component);
            value["instance"] = json!(fault.instance);
            value["code"] = json!(fault.code);
        }
        FailureCause::Termination(code) => value["code"] = json!(code),
        FailureCause::Panic | FailureCause::Deadlock | FailureCause::Cancellation => {}
    }
    value
}

fn span_json(span: Span) -> Value {
    json!({ "start": span.start, "end": span.end })
}

#[cfg(test)]
mod tests;
