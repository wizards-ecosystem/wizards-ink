use super::super::*;
use crate::vm::code::{FailureOrigin, FailureProbePhase, FailureSiteId, FailureSiteKind};

fn compiled() -> Program {
    let source = include_str!("../../../../../../examples/v0.2/resources.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units = modules
        .iter()
        .map(|module| module.unit())
        .collect::<Vec<_>>();
    super::super::super::compile(&checked, &units).unwrap()
}

#[test]
fn source_catalogue_declares_all_kinds_and_only_guest_depth_admissions() {
    let program = compiled();
    for kind in [
        FailureSiteKind::TryPropagation,
        FailureSiteKind::Panic,
        FailureSiteKind::Assertion,
        FailureSiteKind::HostError,
        FailureSiteKind::Cleanup,
        FailureSiteKind::Cancellation,
        FailureSiteKind::ResourceLimit,
        FailureSiteKind::ChildTaskFailure,
    ] {
        assert!(
            program.bodies.iter().any(|body| body
                .failure_metadata
                .as_ref()
                .unwrap()
                .sites
                .iter()
                .any(|site| site.kind == kind)),
            "{kind:?}"
        );
    }
    for body in &program.bodies {
        let metadata = body.failure_metadata.as_ref().unwrap();
        for (op, probes) in body.code.iter().zip(&metadata.instructions) {
            if matches!(
                op,
                Op::Call(
                    _,
                    Callee::Builtin(_) | Callee::Struct(_) | Callee::Variant(..),
                    ..
                ) | Op::CallDefault(..)
            ) {
                assert!(
                    probes
                        .iter()
                        .all(|probe| metadata.sites[probe.site.0 as usize].kind
                            != FailureSiteKind::ResourceLimit)
                );
            }
        }
    }
}

#[test]
fn source_metadata_survives_releases_and_retains_shared_semantic_ids() {
    let program = compiled();
    assert!(program.has_failure_metadata());
    assert_eq!(verify(&program), Ok(()));
    for kind in [FailureSiteKind::TryPropagation, FailureSiteKind::Assertion] {
        let mut observed = 0;
        for body in &program.bodies {
            let metadata = body.failure_metadata.as_ref().unwrap();
            for (id, site) in metadata
                .sites
                .iter()
                .enumerate()
                .filter(|(_, site)| site.kind == kind)
            {
                assert!(matches!(site.origin, FailureOrigin::Source { .. }));
                let probes = metadata
                    .instructions
                    .iter()
                    .flatten()
                    .filter(|probe| probe.site.0 as usize == id)
                    .collect::<Vec<_>>();
                assert_eq!(
                    probes
                        .iter()
                        .filter(|probe| matches!(
                            probe.phase,
                            FailureProbePhase::OutcomeBranch {
                                failure_when_taken: false
                            }
                        ))
                        .count(),
                    1
                );
                assert_eq!(
                    probes
                        .iter()
                        .filter(|probe| probe.phase == FailureProbePhase::Signal)
                        .count(),
                    1
                );
                observed += 1;
            }
            for (op, probes) in body.code.iter().zip(&metadata.instructions) {
                if matches!(op, Op::Release(_) | Op::Jump(_)) {
                    assert!(
                        probes
                            .iter()
                            .all(|probe| probe.phase == FailureProbePhase::Boundary)
                    );
                }
            }
        }
        assert!(observed > 0, "{kind:?}");
    }
}

#[test]
fn source_metadata_refuses_missing_alignment_indices_and_wrong_phases() {
    for corrupt in 0..7 {
        let mut program = compiled();
        let body = if corrupt == 5 || corrupt == 6 {
            program
                .bodies
                .iter_mut()
                .find(|body| {
                    body.failure_metadata
                        .as_ref()
                        .unwrap()
                        .sites
                        .iter()
                        .any(|site| {
                            site.kind
                                == if corrupt == 5 {
                                    FailureSiteKind::ResourceLimit
                                } else {
                                    FailureSiteKind::TryPropagation
                                }
                                && matches!(site.origin, FailureOrigin::Source { .. })
                        })
                })
                .unwrap()
        } else {
            &mut program.bodies[0]
        };
        match corrupt {
            0 => body.failure_metadata = None,
            1 => {
                body.failure_metadata.as_mut().unwrap().instructions.pop();
            }
            2 => {
                body.failure_metadata.as_mut().unwrap().instructions[0][0].site =
                    FailureSiteId(u32::MAX)
            }
            3 => {
                body.failure_metadata.as_mut().unwrap().instructions[0][0].phase =
                    FailureProbePhase::Signal
            }
            4 => {
                body.failure_metadata.as_mut().unwrap().entry_probes.clear();
            }
            5 => {
                let metadata = body.failure_metadata.as_mut().unwrap();
                metadata.instructions.iter_mut().for_each(|probes| {
                    probes.retain(|probe| {
                        metadata.sites[probe.site.0 as usize].kind != FailureSiteKind::ResourceLimit
                    })
                });
            }
            _ => {
                let metadata = body.failure_metadata.as_mut().unwrap();
                metadata.instructions.iter_mut().for_each(|probes| {
                    probes.retain(|probe| {
                        metadata.sites[probe.site.0 as usize].kind
                            != FailureSiteKind::TryPropagation
                            || probe.phase != FailureProbePhase::Signal
                    })
                });
            }
        }
        assert!(
            matches!(
                verify(&program),
                Err(ExecutionError::InvalidBytecode { .. })
            ),
            "corruption {corrupt}"
        );
    }
}

#[test]
fn entry_admission_has_an_entry_anchor_without_an_instruction() {
    let program = compiled();
    for body in &program.bodies {
        let metadata = body.failure_metadata.as_ref().unwrap();
        let owned = body
            .params
            .iter()
            .any(|param| param.ownership == crate::vm::code::OwnershipClass::Linear);
        assert_eq!(metadata.entry_probes.len(), 1 + usize::from(owned));
        let site = metadata.sites[metadata.entry_probes[0].site.0 as usize];
        assert_eq!(site.origin, FailureOrigin::HostEntry);
        assert_eq!(site.kind, FailureSiteKind::ResourceLimit);
        if owned {
            let cleanup = metadata.sites[metadata.entry_probes[1].site.0 as usize];
            assert_eq!(cleanup.origin, FailureOrigin::HostEntry);
            assert_eq!(cleanup.kind, FailureSiteKind::Cleanup);
            assert_eq!(metadata.entry_probes[1].phase, FailureProbePhase::Boundary);
        }
        assert!(
            metadata
                .instructions
                .iter()
                .flatten()
                .all(|probe| metadata.sites[probe.site.0 as usize].origin
                    != FailureOrigin::HostEntry)
        );
    }
}

#[test]
fn owned_entry_cleanup_refuses_missing_duplicate_and_source_anchors() {
    use crate::vm::code::OwnershipClass;
    for corrupt in 0..4 {
        let mut program = compiled();
        let index = program
            .bodies
            .iter()
            .position(|body| {
                body.params
                    .iter()
                    .any(|param| param.ownership == OwnershipClass::Linear)
            })
            .unwrap();
        let body = &mut program.bodies[index];
        let metadata = body.failure_metadata.as_mut().unwrap();
        let cleanup = metadata
            .entry_probes
            .iter()
            .copied()
            .find(|probe| metadata.sites[probe.site.0 as usize].kind == FailureSiteKind::Cleanup)
            .unwrap();
        match corrupt {
            0 => metadata.entry_probes.retain(|probe| *probe != cleanup),
            1 => metadata.entry_probes.push(cleanup),
            2 => {
                metadata.sites[cleanup.site.0 as usize].origin = FailureOrigin::Source {
                    module: body.module,
                    span: body.span,
                }
            }
            _ => {
                metadata
                    .entry_probes
                    .iter_mut()
                    .find(|probe| **probe == cleanup)
                    .unwrap()
                    .phase = FailureProbePhase::Signal
            }
        }
        assert!(
            matches!(verify(&program), Err(ExecutionError::InvalidBytecode { body: Some(id), pc: None, .. }) if id == index as u32),
            "corruption {corrupt}"
        );
    }
    let mut program = compiled();
    let index = program
        .bodies
        .iter()
        .position(|body| {
            body.params
                .iter()
                .all(|param| param.ownership != OwnershipClass::Linear)
        })
        .unwrap();
    let metadata = program.bodies[index].failure_metadata.as_mut().unwrap();
    let site = metadata.declare(FailureSiteKind::Cleanup, FailureOrigin::HostEntry);
    metadata.entry_probes.push(crate::vm::code::FailureProbe {
        site,
        phase: FailureProbePhase::Boundary,
    });
    assert!(
        matches!(verify(&program), Err(ExecutionError::InvalidBytecode { body: Some(id), pc: None, .. }) if id == index as u32)
    );
}
