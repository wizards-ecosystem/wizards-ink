use super::*;

use crate::vm::code::{
    BodyId, CaptureDecl, CaptureStorage, CleanupDrop, CleanupPlan, ParamDecl, ParamMode, Place,
    PlanKind, Root, Writeback,
};

fn body(code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "cleanup-capability".into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: Vec::new(),
        captures: Vec::new(),
        registers: 2,
        scalar: vec![false; 2],
        scalar_types: vec![None; 2],
        scalar_results: vec![None; code.len()],
        result_scalar: None,
        result_ownership: vec![OwnershipClass::None; code.len()],
        unwind: vec![0; code.len()],
        reuse_capacity: 0,
        copy_calls: Vec::new(),
        retires_argument: false,
        cells: Vec::new(),
        spans: vec![Span::new(0, 0); code.len()],
        code,
    }
}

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

#[test]
fn every_linear_producer_fact_prevents_the_no_linear_fast_path() {
    let scalar = body(vec![Op::Int(0, 1), Op::Return(0)]);
    assert!(!scalar.has_linear());
    for acquisition in [
        Op::Call(0, Callee::Value(1), 1, 0, 0),
        Op::CallDefault(0, BodyId(0)),
        Op::Load(
            0,
            crate::vm::code::Operand {
                place: crate::vm::code::Place {
                    root: crate::vm::code::Root::Local(1),
                    path: 1,
                },
                mode: crate::vm::code::Mode::Move,
            },
        ),
        Op::List(0, 1, 1),
    ] {
        let mut linear = body(vec![acquisition, Op::Return(0)]);
        linear.result_ownership[0] = OwnershipClass::Linear;
        assert!(linear.has_linear(), "{acquisition:?}");
    }
    let mut parameter = scalar;
    parameter.params.push(ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Linear,
    });
    assert!(parameter.has_linear());
    parameter.params.clear();
    parameter.captures.push(CaptureDecl {
        storage: CaptureStorage::Snapshot,
        ownership: OwnershipClass::Linear,
    });
    assert!(parameter.has_linear());
}

#[test]
fn no_linear_capability_scan_still_preserves_nonempty_plans_and_map_cleanup() {
    let mut program = Program::default();
    program.cleanups.push(CleanupPlan {
        retiring: None,
        entries: vec![CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        }],
        vacancies: Vec::new(),
        kind: PlanKind::Scope,
    });
    program.cleanups.push(CleanupPlan {
        retiring: None,
        entries: Vec::new(),
        vacancies: vec![Place {
            root: Root::Local(0),
            path: 1,
        }],
        kind: PlanKind::Scope,
    });
    program.writebacks.push(vec![Writeback {
        param: 0,
        source: crate::vm::code::Operand::local(0, crate::vm::code::Mode::Move),
        ownership: OwnershipClass::None,
        span: Span::new(0, 0),
        return_plan: 2,
    }]);
    let mut declarations = body(vec![
        Op::Unit(0),
        Op::Cleanup(0, 1),
        Op::MapLit(1, 0, 0, true),
        Op::Unit(1),
        Op::Call(1, Callee::Value(0), 0, 1, 1),
        Op::Return(0),
    ]);
    declarations.unwind[0] = 1;
    declarations.unwind[3] = 2;
    assert!(!declarations.has_linear());
    assert_eq!(
        cleanup_boundaries(&program, &declarations),
        [true, true, true, true, true, false]
    );
}
