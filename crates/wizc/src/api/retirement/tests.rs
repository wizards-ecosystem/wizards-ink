use super::*;

use crate::api::{At, EvidenceFact, FileRename, WorkspaceEdits};
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};
use crate::diagnostics::TextEdit;
use crate::span::Span;

fn location() -> Location {
    Location {
        file: "main.wzi".to_string(),
        span: Span::new(0, 1),
        start: At { line: 0, column: 0 },
        end: At { line: 0, column: 1 },
    }
}

fn callable() -> CallableFacts {
    CallableFacts {
        inferred: vec!["io".to_string()],
        declared: Some(vec!["io".to_string(), "time".to_string()]),
        behavior: vec!["suspend".to_string()],
        unknown: true,
        origins: vec![CaptureOrigin {
            module: "std".to_string(),
            effect: "io".to_string(),
            provenance: "ambient".to_string(),
        }],
        reserved: vec!["time".to_string()],
        forwards: vec!["callback".to_string()],
        cleanup_forwards: vec!["T".to_string()],
        evidence: Vec::new(),
        row: None,
    }
}

fn context() -> HoleContext {
    let definition = || Definition {
        what: "fn answer".to_string(),
        signature: "fn answer() -> Int".to_string(),
        docs: "Answers.".to_string(),
        at: Some(location()),
    };
    HoleContext {
        hole: HoleAt {
            at: location(),
            expected: "Int".to_string(),
            allowed_effects: vec!["io".to_string()],
            in_scope: vec![Symbol {
                name: "answer".to_string(),
                kind: super::super::SymbolKind::Function,
                ty: Some("fn() -> Int".to_string()),
                assignable: false,
                required: vec!["io".to_string()],
                callable: Some(callable()),
                declared_at: Some(location()),
            }],
            fits: vec![Fit {
                text: "answer()".to_string(),
                kind: "refine",
                ty: "Int".to_string(),
                required: vec!["io".to_string()],
                callable: Some(callable()),
            }],
        },
        enclosing: Some(definition()),
        related: vec![definition()],
        revision: 3,
        authority: crate::api::AuthorityInScope {
            state: crate::api::FactState::Known,
            reason: None,
            origins: vec![CaptureOrigin {
                module: "std".to_string(),
                effect: "io".to_string(),
                provenance: "ambient".to_string(),
            }],
        },
        cleanup: crate::api::CleanupInScope {
            state: crate::api::FactState::Known,
            reason: None,
            obligations: vec![crate::api::CleanupObligation {
                name: "ledger".to_string(),
                ty: "Ledger".to_string(),
                cleanup: crate::api::CleanupKind::Close,
            }],
        },
        ownership: crate::api::OwnershipInScope {
            state: crate::api::FactState::Known,
            reason: None,
            bindings: vec![crate::api::OwnedBinding {
                name: "ledger".to_string(),
                ty: "Ledger".to_string(),
                ownership: crate::api::BindingOwnership::Live,
                declared_at: location(),
            }],
        },
        suspension: crate::api::SuspensionAt {
            state: crate::api::SuspensionState::Admissible,
            reason: "no enclosing context requires non-suspension",
        },
    }
}

fn retire_representative_outputs(request: &CompilerRequest) -> Result<(), CompilerError> {
    context().retire_with_request(request)?;
    Hover {
        what: "answer".to_string(),
        ty: Some("Int".to_string()),
        callable: Some(callable()),
        docs: "Answers.".to_string(),
        span: Some(location()),
    }
    .retire_with_request(request)?;
    FnEffects {
        module: "main".to_string(),
        function: "answer".to_string(),
        public: true,
        inferred: vec!["io".to_string()],
        declared: Some(vec!["io".to_string()]),
        behavior: vec!["suspends".to_string()],
        unknown: false,
        origins: vec![CaptureOrigin {
            module: "main".to_string(),
            effect: "io".to_string(),
            provenance: "declared".to_string(),
        }],
        reserved: vec!["time".to_string()],
        forwards: vec!["callback".to_string()],
        cleanup_forwards: vec!["T".to_string()],
        evidence: Vec::new(),
        fip: false,
    }
    .retire_with_request(request)?;
    FileDiagnostic {
        file: "main.wzi".to_string(),
        start: At { line: 0, column: 0 },
        end: At { line: 0, column: 1 },
        diagnostic: Diagnostic::error("test", Span::new(0, 1), "message"),
    }
    .retire_with_request(request)?;
    WorkspaceChange {
        edits: vec![WorkspaceEdits {
            file: "main.wzi".to_string(),
            revision: 1,
            edits: vec![TextEdit {
                span: Span::new(0, 1),
                replacement: "value".to_string(),
            }],
        }],
        renames: vec![FileRename {
            old_file: "old.wzi".to_string(),
            new_file: "new.wzi".to_string(),
            revision: 1,
        }],
    }
    .retire_with_request(request)
}

fn transition_graph() -> super::super::AuthorityTransition {
    use super::super::*;
    let atom = || NominalAuthority {
        module: "main".into(),
        file: Some("main.wzi".into()),
        effect: "cache.read".into(),
    };
    let origin = || CaptureOrigin {
        module: "main".into(),
        effect: "cache.read".into(),
        provenance: "ambient".into(),
    };
    let snapshot = || TransitionSnapshot {
        outcome: TransitionOutcome::Checked,
        inference_complete: true,
        diagnostics: Vec::new(),
        declaration: Some(TransitionDeclaration {
            module: "main".into(),
            name: "answer".into(),
            is_pub: true,
            declared_at: location(),
            callable: callable(),
            ground: vec![atom()],
            effective_bound: vec![atom()],
            forwarding_positions: vec![0],
            cleanup_positions: vec![0],
            nonescaping_positions: vec![0],
        }),
    };
    let position = || PositionDelta {
        complete: true,
        added: vec![0],
        removed: vec![1],
    };
    AuthorityTransition {
        source_pair: TransitionSourcePair {
            entry: "main.wzi".into(),
            file: "main.wzi".into(),
            base_revision: 0,
            before_offset: 7,
            after_offset: 7,
            replacement: "pub fn answer() { 2 }".into(),
            context: vec![TransitionSource {
                module: "main".into(),
                file: "main.wzi".into(),
                source: "pub fn answer() { 1 }".into(),
                revision: Some(0),
            }],
        },
        profile: TransitionProfile {
            accounting_version: 1,
            limits: CompilerLimits::V1,
        },
        before: snapshot(),
        after: snapshot(),
        assessed: true,
        reason: None,
        exercise: AuthorityDelta {
            complete: true,
            change: AuthorityChange::Mixed,
            added: vec![atom()],
            removed: vec![atom()],
        },
        ceiling: CeilingDelta {
            complete: true,
            change: CeilingChange::Mixed,
            added: vec![atom()],
            removed: vec![atom()],
        },
        forwarding: position(),
        cleanup: position(),
        nonescaping: position(),
        behavior: TextDelta {
            complete: true,
            added: vec!["suspend".into()],
            removed: vec!["state".into()],
        },
        provenance: OriginDelta {
            complete: true,
            added: vec![origin()],
            removed: vec![origin()],
        },
        public_compatibility: PublicCompatibility::Assessed(crate::api::Verdict::ClauseBreaking(
            crate::api::Clause::Effect,
        )),
        overall: TransitionOverall::Changed,
    }
}

fn manifest_graph() -> crate::authority::Manifest {
    let category = |name: &str, callable| crate::authority::ManifestCategory {
        inferred: vec![crate::authority::Requirement {
            effect: "io".to_string(),
            full_authority: false,
            reached_by: vec!["main.first".to_string(), "main.second".to_string()],
        }],
        declarations: vec![crate::authority::ManifestDeclaration {
            module: "main".to_string(),
            name: name.to_string(),
            declared_at: location(),
            callable,
        }],
    };
    let test_facts = CallableFacts {
        declared: None,
        reserved: Vec::new(),
        forwards: Vec::new(),
        cleanup_forwards: Vec::new(),
        ..callable()
    };
    crate::authority::Manifest {
        program: category("main", callable()),
        package: category("answer", callable()),
        tests: category("output", test_facts),
        full_authority: false,
        unsound: Some("incomplete capture summary".to_string()),
    }
}

#[test]
fn prepaid_arc_query_handles_retire_without_new_usage_and_keep_refusal_sticky() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let lexed = crate::syntax::lex_with_request(&measured, "let answer = 42\n").unwrap();
    let usage = measured.usage();
    lexed.retire_with_request(&measured).unwrap();
    assert_eq!(measured.usage(), usage);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let lexed = crate::syntax::lex_with_request(&exact, "let answer = 42\n").unwrap();
    lexed.retire_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = crate::syntax::lex_with_request(&one_under, "let answer = 42\n").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let lexed = crate::syntax::lex_with_request(&cancelled, "let answer = 42\n").unwrap();
    let usage = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        lexed.retire_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), usage);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn public_query_graphs_follow_the_exact_nested_owner_formula() {
    // Position facts add 4 owners and one origin, obligation and binding: 22.
    const RETIREMENT_WORK: u64 = 191;
    let exact = CompilerRequest::new(
        CompilerLimits {
            work: RETIREMENT_WORK,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    retire_representative_outputs(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: RETIREMENT_WORK,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: RETIREMENT_WORK - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = retire_representative_outputs(&one_under).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, RETIREMENT_WORK - 1);
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        retire_representative_outputs(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn authority_transitions_follow_an_independent_nested_owner_count() {
    // Root/profile/source pair 12, snapshots 102, deltas 26/15/7/13.
    const WORK: u64 = 175;
    let exact = CompilerRequest::new(
        CompilerLimits {
            work: WORK,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    transition_graph().retire_with_request(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: WORK,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();
    let short = CompilerRequest::new(
        CompilerLimits {
            work: WORK - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(
        transition_graph()
            .retire_with_request(&short)
            .unwrap_err()
            .code(),
        "compiler-budget-exceeded"
    );
    assert_eq!(short.usage().work, WORK - 1);
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        transition_graph().retire_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn boxed_authority_transition_retires_its_additional_owner() {
    for work in [176, 175] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = Box::new(transition_graph()).retire_with_request(&request);
        if work == 176 {
            result.unwrap();
            assert_eq!(request.usage().work, 176);
            request.try_publish().unwrap();
        } else {
            assert_eq!(result.unwrap_err().code(), "compiler-budget-exceeded");
            assert_eq!(request.usage().work, 175);
        }
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    request.cancel_handle().cancel();
    assert_eq!(
        Box::new(transition_graph()).retire_with_request(&request),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.usage(), CompilerUsage::default());
}

#[test]
fn manifest_graphs_follow_an_independent_nested_owner_count() {
    // Function categories cost 44 each, test category 30, root and reason 2.
    const RETIREMENT_WORK: u64 = 120;
    let exact = CompilerRequest::new(
        CompilerLimits {
            work: RETIREMENT_WORK,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    manifest_graph().retire_with_request(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: RETIREMENT_WORK,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();
    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: RETIREMENT_WORK - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = manifest_graph()
        .retire_with_request(&one_under)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().work, RETIREMENT_WORK - 1);
    assert_eq!(one_under.try_publish(), Err(error));
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        manifest_graph().retire_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn hole_fit_transfer_retires_every_discarded_owner_at_an_exact_boundary() {
    let run = |request: &CompilerRequest| context().hole.into_fits_with_request(request);

    let measured = CompilerRequest::new(CompilerProfile::default());
    let fits = run(&measured).unwrap();
    assert_eq!(fits.len(), 1);
    let usage = measured.usage();
    assert!(usage.work > 0);
    measured.try_publish().unwrap();
    drop(fits);

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let fits = run(&exact).unwrap();
    assert_eq!(fits.len(), 1);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(fits);

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let Err(error) = run(&one_under) else {
        panic!("a one-under transfer must be refused")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(run(&cancelled), Err(CompilerError::Cancelled)));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn evidence_facts_retire_with_their_callable() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let facts = CallableFacts {
        evidence: vec![EvidenceFact {
            class: "trusted-native".to_string(),
            via: "binding zstd.compress".to_string(),
        }],
        ..callable()
    };
    let bare = CallableFacts {
        evidence: Vec::new(),
        ..callable()
    };
    retire_callable(request.control(), &bare).unwrap();
    let without = request.usage().work;
    retire_callable(request.control(), &facts).unwrap();
    assert!(
        request.usage().work - without > without,
        "the evidence is walked and retired too"
    );
}
