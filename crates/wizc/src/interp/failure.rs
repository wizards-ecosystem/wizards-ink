use serde_json::{Value, json};

use super::Panic;
use crate::execution::{FailureCause, FailureSite};
use crate::span::Span;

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
        enum Step<'a> {
            Enter(&'a Panic),
            Finish(&'a Panic),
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
                    let mut value = json!({
                        "kind": failure.cause.kind(),
                        "message": failure.message,
                        "module": failure.module.0,
                        "span": span(failure.span),
                        "stack": failure.stack.iter().map(|entry| json!({
                            "name": entry.name,
                            "module": entry.module.0,
                            "span": span(entry.span),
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
                                "span": span(limit.callee.span),
                            });
                            value["site"] = match limit.site {
                                FailureSite::Source { module, span: site } => json!({
                                    "kind": "source",
                                    "module": module.0,
                                    "span": span(site),
                                }),
                                FailureSite::HostEntry => json!({ "kind": "host-entry" }),
                            };
                        }
                        FailureCause::Termination(code) => value["code"] = json!(code),
                        FailureCause::Panic
                        | FailureCause::Deadlock
                        | FailureCause::Cancellation => {}
                    }
                    values.push(value);
                }
            }
        }
        values.pop().expect("one root failure")
    }
}

fn span(span: Span) -> Value {
    json!({ "start": span.start, "end": span.end })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::ModuleId;
    use crate::execution::{CallableIdentity, ResourceLimit, TaskKey};

    fn failure(cause: FailureCause) -> Panic {
        Panic {
            message: "the text is not a discriminant".to_string(),
            cause,
            module: ModuleId(7),
            span: Span::new(10, 20),
            stack: Vec::new(),
            suppressed: Vec::new(),
            unwind_module: ModuleId(7),
            unwind_span: Span::new(10, 20),
        }
    }

    #[test]
    fn equality_preserves_public_failure_identity_without_cleanup_cursors() {
        let mut left = failure(FailureCause::Termination(0));
        left.suppressed.push(failure(FailureCause::Cancellation));
        left.suppressed.push(failure(FailureCause::Panic));
        let mut right = left.clone();
        right.unwind_module = ModuleId(9);
        right.unwind_span = Span::new(40, 50);
        right.suppressed[0].unwind_module = ModuleId(10);
        right.suppressed[0].unwind_span = Span::new(60, 70);
        assert_eq!(left, right);
        assert_eq!(left.to_json(), right.to_json());

        right.suppressed[0].span = Span::new(11, 20);
        assert_ne!(left, right);
        right.suppressed[0].span = left.suppressed[0].span;
        right.suppressed.swap(0, 1);
        assert_ne!(left, right);
        right.suppressed.swap(0, 1);
        right.cause = FailureCause::Termination(4);
        assert_ne!(left, right);
    }

    #[test]
    fn projection_retains_typed_causes_and_nested_suppression_order() {
        let limit = ResourceLimit {
            limit: 2,
            attempted: 3,
            task: TaskKey {
                slot: 4,
                generation: 9,
            },
            site: FailureSite::Source {
                module: ModuleId(7),
                span: Span::new(30, 34),
            },
            callee: CallableIdentity {
                module: ModuleId(8),
                span: Span::new(40, 80),
                name: "helper".to_string(),
            },
        };
        let mut root = failure(FailureCause::ResourceLimit(limit));
        let mut first = failure(FailureCause::Termination(5));
        first.suppressed.push(failure(FailureCause::Cancellation));
        root.suppressed.push(first);
        root.suppressed.push(failure(FailureCause::Panic));
        let value = root.to_json();
        assert_eq!(value["kind"], "resource-limit");
        assert_eq!(value["budget"], "guest-call-depth");
        assert_eq!(value["limit"], 2);
        assert_eq!(value["attempted"], 3);
        assert_eq!(value["task"], json!({ "slot": 4, "generation": 9 }));
        assert_eq!(
            value["callee"],
            json!({ "module": 8, "span": {"start": 40, "end": 80}, "name": "helper" })
        );
        assert_eq!(
            value["site"],
            json!({ "kind": "source", "module": 7, "span": { "start": 30, "end": 34 } })
        );
        assert_eq!(value["suppressed"][0]["kind"], "termination");
        assert_eq!(value["suppressed"][0]["code"], 5);
        assert_eq!(
            value["suppressed"][0]["suppressed"][0]["kind"],
            "cancellation"
        );
        assert_eq!(value["suppressed"][1]["kind"], "panic");
    }

    #[test]
    fn host_entry_projection_never_invents_a_source_caller() {
        let root = Panic::resource_limit(
            ResourceLimit {
                limit: 0,
                attempted: 1,
                task: TaskKey::ROOT,
                site: FailureSite::HostEntry,
                callee: CallableIdentity {
                    module: ModuleId(7),
                    span: Span::new(10, 20),
                    name: "entry".to_string(),
                },
            },
            ModuleId(7),
            Span::new(10, 20),
            Vec::new(),
        );
        assert_eq!(root.to_json()["site"], json!({ "kind": "host-entry" }));
    }
}
