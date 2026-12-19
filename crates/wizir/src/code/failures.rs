use crate::builtin::{Builtin, CapOp};
use crate::ids::ModuleId;
use crate::span::Span;

use super::{Body, Callee, Op, ParamDecl, Program};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FailureSite {
    Source { module: ModuleId, span: Span },
    HostEntry,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FailureSiteId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FailureSiteKind {
    TryPropagation,
    Panic,
    Assertion,
    HostError,
    Cleanup,
    Cancellation,
    ResourceLimit,
    ChildTaskFailure,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FailureDeclaration {
    pub kind: FailureSiteKind,
    pub origin: FailureSite,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FailureProbePhase {
    OutcomeBranch { failure_when_taken: bool },
    Signal,
    Boundary,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FailureProbe {
    pub site: FailureSiteId,
    pub phase: FailureProbePhase,
}

#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct FailureMetadata {
    pub sites: Vec<FailureDeclaration>,
    pub entry_probes: Vec<FailureProbe>,
    pub instructions: Vec<Vec<FailureProbe>>,
}

impl FailureMetadata {
    pub fn declare(&mut self, kind: FailureSiteKind, origin: FailureSite) -> FailureSiteId {
        let id = FailureSiteId(u32::try_from(self.sites.len()).expect("failure site indices fit"));
        self.sites.push(FailureDeclaration { kind, origin });
        id
    }

    pub fn source(&mut self, kind: FailureSiteKind, module: ModuleId, span: Span) -> FailureSiteId {
        self.declare(kind, FailureSite::Source { module, span })
    }

    pub fn complete(&mut self, program: &Program, body: &Body) {
        let cleanup = cleanup_boundaries(program, body);
        let site = self.declare(FailureSiteKind::ResourceLimit, FailureSite::HostEntry);
        self.entry_probes.push(FailureProbe {
            site,
            phase: FailureProbePhase::Boundary,
        });
        if body.params.iter().copied().any(ParamDecl::owns_linear) {
            let site = self.declare(FailureSiteKind::Cleanup, FailureSite::HostEntry);
            self.entry_probes.push(FailureProbe {
                site,
                phase: FailureProbePhase::Boundary,
            });
        }
        for (pc, &op) in body.code.iter().enumerate() {
            self.boundary(pc, FailureSiteKind::Cancellation, body);
            self.boundary(pc, FailureSiteKind::ChildTaskFailure, body);
            if cleanup[pc] {
                self.boundary(pc, FailureSiteKind::Cleanup, body);
            }
            if can_reach_resource_limit(program, op) {
                self.boundary(pc, FailureSiteKind::ResourceLimit, body);
            }
            if can_raise_host_error(program, op) {
                self.boundary(pc, FailureSiteKind::HostError, body);
            }
            let assertion_signal = self.instructions[pc]
                .iter()
                .any(|probe| self.sites[probe.site.0 as usize].kind == FailureSiteKind::Assertion);
            if is_panic_boundary(op) && !assertion_signal {
                let site = self.source(FailureSiteKind::Panic, body.module, body.spans[pc]);
                self.instructions[pc].push(FailureProbe {
                    site,
                    phase: if matches!(op, Op::Panic(..)) {
                        FailureProbePhase::Signal
                    } else {
                        FailureProbePhase::Boundary
                    },
                });
            }
        }
    }

    pub fn continuation(&self, probes: &[FailureProbe]) -> Vec<FailureProbe> {
        probes
            .iter()
            .copied()
            .filter(|probe| {
                probe.phase == FailureProbePhase::Boundary
                    && matches!(
                        self.sites[probe.site.0 as usize].kind,
                        FailureSiteKind::Cancellation
                            | FailureSiteKind::ChildTaskFailure
                            | FailureSiteKind::Cleanup
                    )
            })
            .collect()
    }

    fn boundary(&mut self, pc: usize, kind: FailureSiteKind, body: &Body) {
        let site = self.source(kind, body.module, body.spans[pc]);
        self.instructions[pc].push(FailureProbe {
            site,
            phase: FailureProbePhase::Boundary,
        });
    }
}

impl Program {
    pub fn complete_failure_metadata(&mut self) {
        for index in 0..self.bodies.len() {
            let mut metadata = self.bodies[index]
                .failure_metadata
                .take()
                .expect("source body metadata");
            metadata.complete(self, &self.bodies[index]);
            self.bodies[index].failure_metadata = Some(metadata);
        }
    }

    pub fn has_failure_metadata(&self) -> bool {
        self.bodies
            .iter()
            .all(|body| body.failure_metadata.is_some())
    }
}

pub fn can_raise_host_error(program: &Program, op: Op) -> bool {
    let Op::Call(_, callee, ..) = op else {
        return false;
    };
    if matches!(callee, Callee::Value(_)) {
        return true;
    }
    let Callee::Builtin(id) = program.resolve_callee(callee) else {
        return false;
    };
    matches!(
        program.world.builtins[id.0 as usize].row.kind,
        Builtin::FsReadText
            | Builtin::FsWriteText
            | Builtin::FsReadBytes
            | Builtin::FsWriteBytes
            | Builtin::FsListDir
            | Builtin::FsCanonical
            | Builtin::FsCanonicalEntry
            | Builtin::Print
            | Builtin::IoEprint
            | Builtin::IoReadLine
            | Builtin::IoReadBytes
            | Builtin::IoReadUntil
            | Builtin::IoWrite
            | Builtin::IoWriteBytes
            | Builtin::IoFlush
            | Builtin::Cap(
                CapOp::IoPrint
                    | CapOp::IoEprint
                    | CapOp::IoReadLine
                    | CapOp::IoReadBytes
                    | CapOp::IoReadUntil
                    | CapOp::IoWrite
                    | CapOp::IoWriteBytes
                    | CapOp::IoFlush
            )
    )
}

pub fn can_reach_resource_limit(program: &Program, op: Op) -> bool {
    matches!(op, Op::Spawn(..) | Op::Supervise(..))
        || matches!(op, Op::Call(_, callee, ..)
            if matches!(program.resolve_callee(callee), Callee::Fn(_) | Callee::Value(_) | Callee::Bound(..)))
}

pub fn cleanup_boundaries(program: &Program, body: &Body) -> Vec<bool> {
    let mut boundaries = (0..body.code.len())
        .map(|pc| cleans_up_at(program, body, pc))
        .collect::<Vec<_>>();
    if !body.has_linear() {
        return boundaries;
    }
    crate::memory::OwnershipFlow::new(program, body).walk(program, body, |pc, classes| {
        if let Op::Call(_, _, start, count, _) = body.code[pc] {
            boundaries[pc] |= classes[start as usize..(start + count) as usize]
                .iter()
                .any(|class| class.is_linear());
        }
    });
    boundaries
}

pub fn is_panic_boundary(op: Op) -> bool {
    matches!(
        op,
        Op::Panic(..)
            | Op::Call(..)
            | Op::CallDefault(..)
            | Op::AddInt(..)
            | Op::SubInt(..)
            | Op::MulInt(..)
            | Op::DivInt(..)
            | Op::RemInt(..)
            | Op::AddIntImm(..)
            | Op::SubIntImm(..)
            | Op::MulIntImm(..)
            | Op::DivIntImm(..)
            | Op::RemIntImm(..)
            | Op::NegInt(..)
            | Op::AddFloat(..)
            | Op::SubFloat(..)
            | Op::MulFloat(..)
            | Op::DivFloat(..)
            | Op::RemFloat(..)
            | Op::IncrementInt(..)
            | Op::ScopeExit
            | Op::ReadPath(..)
            | Op::WritePath(..)
            | Op::CheckPlace(..)
            | Op::TupleWrite(..)
    ) || matches!(op, Op::Load(_, operand) if operand.place.path != 0)
}

fn cleans_up_at(program: &Program, body: &Body, pc: usize) -> bool {
    let nonempty = |index: u32| {
        let plan = &program.cleanups[index as usize];
        !plan.entries.is_empty() || !plan.vacancies.is_empty() || plan.retiring.is_some()
    };
    if nonempty(body.unwind[pc]) {
        return true;
    }
    match body.code[pc] {
        Op::Cleanup(_, plan) => nonempty(plan),
        Op::MapLit(_, _, _, cleanup_displaced) => cleanup_displaced,
        Op::Call(_, _, _, _, writebacks) => {
            body.result_ownership[pc].is_linear()
                || program.writebacks[writebacks as usize]
                    .iter()
                    .any(|entry| entry.ownership.is_linear() || nonempty(entry.return_plan))
        }
        _ => false,
    }
}
