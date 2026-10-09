use super::*;

#[test]
fn continuation_keeps_boundaries_without_repeating_decisions_or_signals() {
    let mut metadata = FailureMetadata::default();
    let source = FailureOrigin::Source {
        module: ModuleId(0),
        span: Span::new(3, 7),
    };
    let decision = metadata.declare(FailureSiteKind::Assertion, source);
    let cancellation = metadata.declare(FailureSiteKind::Cancellation, source);
    let call = metadata.declare(FailureSiteKind::ResourceLimit, source);
    metadata.instructions.push(vec![
        FailureProbe {
            site: decision,
            phase: FailureProbePhase::OutcomeBranch {
                failure_when_taken: false,
            },
        },
        FailureProbe {
            site: decision,
            phase: FailureProbePhase::Signal,
        },
        FailureProbe {
            site: cancellation,
            phase: FailureProbePhase::Boundary,
        },
        FailureProbe {
            site: call,
            phase: FailureProbePhase::Boundary,
        },
    ]);
    assert_eq!(
        metadata.continuation(&metadata.instructions[0]),
        vec![FailureProbe {
            site: cancellation,
            phase: FailureProbePhase::Boundary
        }]
    );
    assert_eq!(metadata.sites.len(), 3);
}
