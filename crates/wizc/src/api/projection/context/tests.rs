use crate::api::{BindingOwnership, CleanupKind, FactState, Session, SuspensionState};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

const LEDGERS: &str = "resource Ledger {
    name: String
}

fn close(ledger: Ledger) uses io {
    match ledger {
        Ledger(name: name) => print(\"closing {name}\")
    }
}

fn archive(ledger: Ledger) uses io {
    close(ledger)
}

fn audit(kept: inout Ledger) -> Int uses io {
    let first = Ledger(name: \"first\")
    let second = Ledger(name: \"second\")
    archive(first)
    let count: Int = ???
    print(\"{kept.name} {second.name}\")
    count
}

fn main() uses io {
    var kept = Ledger(name: \"kept\")
    let _ = audit(&kept)
    close(kept)
}
";

fn session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

#[test]
fn context_reports_ownership_cleanup_authority_and_suspension_at_the_hole() {
    let session = session(LEDGERS);
    assert!(
        !session.checked.has_errors(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let hole = LEDGERS.find("???").unwrap() as u32;
    let context = session.context_for("main.wzi", hole).unwrap().unwrap();
    assert_eq!(context.revision, 0);
    assert_eq!(context.ownership.state, FactState::Known);
    let owned: Vec<_> = context
        .ownership
        .bindings
        .iter()
        .map(|binding| {
            (
                binding.name.as_str(),
                binding.ty.as_str(),
                binding.ownership,
            )
        })
        .collect();
    assert_eq!(
        owned,
        [
            ("kept", "Ledger", BindingOwnership::Borrowed),
            ("first", "Ledger", BindingOwnership::Moved),
            ("second", "Ledger", BindingOwnership::Live),
        ]
    );
    assert_eq!(context.cleanup.state, FactState::Known);
    let cleanup: Vec<_> = context
        .cleanup
        .obligations
        .iter()
        .map(|obligation| (obligation.name.as_str(), obligation.cleanup))
        .collect();
    assert_eq!(cleanup, [("second", CleanupKind::Close)]);
    assert_eq!(
        context.authority.state,
        FactState::Unknown,
        "the hole leaves the enclosing summary a lower bound"
    );
    let summary = session
        .effects()
        .unwrap()
        .into_iter()
        .find(|row| row.function == "audit")
        .unwrap();
    assert_eq!(
        serde_json::to_value(&context.authority.origins).unwrap(),
        serde_json::to_value(&summary.origins).unwrap()
    );
    assert!(summary.unknown);
    assert!(!context.authority.origins.is_empty());
    assert_eq!(context.suspension.state, SuspensionState::Admissible);
}

#[test]
fn a_position_between_tokens_observes_before_its_statement_runs() {
    let gap = LEDGERS.replacen(
        "    archive(first)
",
        "    
    archive(first)
",
        1,
    );
    let session = session(&gap);
    let before = gap
        .find(
            "    
    archive(first)",
        )
        .unwrap() as u32
        + 4;
    let context = session.context_for("main.wzi", before).unwrap().unwrap();
    let first = context
        .ownership
        .bindings
        .iter()
        .find(|binding| binding.name == "first")
        .unwrap();
    assert_eq!(first.ownership, BindingOwnership::Live);
    assert_eq!(context.cleanup.obligations.len(), 2);
}

#[test]
fn marks_leave_ownership_and_cleanup_unknown_rather_than_absent() {
    let broken = LEDGERS.replacen("archive(first)", "archive(missing)", 1);
    let session = session(&broken);
    assert!(session.checked.has_errors());
    let hole = broken.find("???").unwrap() as u32;
    let context = session.context_for("main.wzi", hole).unwrap().unwrap();
    assert_eq!(context.ownership.state, FactState::Unknown);
    assert!(context.ownership.reason.is_some());
    assert!(context.ownership.bindings.is_empty());
    assert_eq!(context.cleanup.state, FactState::Unknown);
    assert_eq!(context.suspension.state, SuspensionState::Admissible);
    let json = serde_json::to_value(&context).unwrap();
    for field in [
        "revision",
        "authority",
        "cleanup",
        "ownership",
        "suspension",
    ] {
        assert!(json.get(field).is_some(), "{field}");
    }
}

#[test]
fn position_facts_stop_at_budget_and_cancellation() {
    let session = session(LEDGERS);
    let hole = LEDGERS.find("???").unwrap() as u32;
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        session.context_for_with_request(&cancelled, "main.wzi", hole),
        Err(CompilerError::Cancelled)
    ));
    let measured = CompilerRequest::new(CompilerProfile::default());
    let context = session
        .context_for_with_request(&measured, "main.wzi", hole)
        .unwrap()
        .unwrap();
    crate::api::RetireWithRequest::retire_with_request(context, &measured).unwrap();
    let work = measured.usage().work;
    let short = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: work - 1,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let refused = session
        .context_for_with_request(&short, "main.wzi", hole)
        .and_then(|context| match context {
            Some(context) => crate::api::RetireWithRequest::retire_with_request(context, &short),
            None => Ok(()),
        });
    assert!(matches!(refused, Err(CompilerError::BudgetExceeded { .. })));
}
