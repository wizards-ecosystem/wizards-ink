use super::*;
use crate::vm::code::{FailureOrigin, FailureProbePhase, FailureSiteId, FailureSiteKind};

fn compiled() -> Program {
    let source = include_str!("../../../../../examples/v0.2/resources.wzi");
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
    super::super::compile(&checked, &units).unwrap()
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
        assert_eq!(metadata.entry_probes.len(), 1);
        let site = metadata.sites[metadata.entry_probes[0].site.0 as usize];
        assert_eq!(site.origin, FailureOrigin::HostEntry);
        assert_eq!(site.kind, FailureSiteKind::ResourceLimit);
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
