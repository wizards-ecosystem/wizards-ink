use super::*;

use crate::check::types::ModuleId;
use crate::execution::{CallableIdentity, ComponentFault, ResourceLimit, TaskKey};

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

#[test]
fn a_component_trap_travels_the_carrier_with_its_payload() {
    let fault = ComponentFault {
        component: "formatter".to_string(),
        instance: 3,
        code: "unreachable".to_string(),
        message: "wasm trap: wasm `unreachable` instruction executed".to_string(),
    };
    let mut root = failure(FailureCause::ComponentTrap(fault.clone()));
    root.suppressed.push(failure(FailureCause::Cancellation));
    let value = root.to_json();
    assert_eq!(value["kind"], "component-trap");
    assert_eq!(value["component"], "formatter");
    assert_eq!(value["instance"], 3);
    assert_eq!(value["code"], "unreachable");
    assert_eq!(value["suppressed"][0]["kind"], "cancellation");
    assert_eq!(
        fault.to_string(),
        "component trap: formatter (instance 3) trapped with unreachable: wasm trap: wasm `unreachable` instruction executed"
    );
    assert_ne!(root, failure(FailureCause::Panic));
    assert!(!root.cause.is_cancellation() && root.cause.termination().is_none());
}
