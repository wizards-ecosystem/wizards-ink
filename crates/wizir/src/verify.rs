//! Structural and slot dataflow checks at the lowering and ownership boundaries.

mod borrows;
pub(crate) mod hosts;
mod initialization;
mod ownership;
mod places;
mod sharing;
mod traits;
mod types;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::code::{
    Access, Body, BodyId, Callee, CaptureDecl, CaptureSrc, CaptureStorage, CleanupPlan,
    FailureMetadata, FailureProbe, FailureProbePhase as Phase, FailureSite,
    FailureSiteKind as Kind, Mode, Op, Operand, OwnershipClass, ParamDecl, ParamMode, Place,
    PlanKind, Program, Proj, Reg, Root, Types, Typing, Writeback, binary, can_raise_host_error,
    can_reach_resource_limit, cleanup_boundaries, is_panic_boundary, local_operand, operand, unary,
};
use crate::ids::{Close, FnId, MainAbi, ModuleId};
use crate::types::{branch_target, falls_through};

const SPAWNED_AT_ONCE: &str = "a closure that holds a linear capture is spawned, or supervised without a restart, before any instruction but another register's release";

/// A program the verifier refuses: the invariant it breaks, and the body and instruction where.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InvalidBytecode {
    pub body: Option<u32>,
    pub pc: Option<u32>,
    pub invariant: &'static str,
}

impl fmt::Display for InvalidBytecode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("internal bytecode invariant failed")?;
        if let Some(body) = self.body {
            write!(formatter, " in body {body}")?;
        }
        if let Some(pc) = self.pc {
            write!(formatter, " at instruction {pc}")?;
        }
        write!(formatter, ": {}", self.invariant)
    }
}

impl std::error::Error for InvalidBytecode {}

#[derive(Clone, Copy, Default)]
struct CodeLocation {
    body: Option<u32>,
    pc: Option<u32>,
}

impl CodeLocation {
    fn in_body(index: usize) -> Self {
        Self {
            body: Some(index as u32),
            pc: None,
        }
    }

    #[must_use]
    fn at(self, pc: usize) -> Self {
        Self {
            pc: Some(pc as u32),
            ..self
        }
    }

    fn require(self, valid: bool, invariant: &'static str) -> Result<(), InvalidBytecode> {
        if valid {
            Ok(())
        } else {
            Err(InvalidBytecode {
                body: self.body,
                pc: self.pc,
                invariant,
            })
        }
    }

    fn present<T>(self, value: Option<T>, invariant: &'static str) -> Result<T, InvalidBytecode> {
        self.require(value.is_some(), invariant)?;
        Ok(value.expect("a present value"))
    }

    fn get<'entries, T>(
        self,
        entries: &'entries [T],
        index: u32,
        invariant: &'static str,
    ) -> Result<&'entries T, InvalidBytecode> {
        self.require((index as usize) < entries.len(), invariant)?;
        Ok(&entries[index as usize])
    }
}

struct BodyVerifier<'program> {
    program: &'program Program,
    body: &'program Body,
    site: CodeLocation,
    /// The plans this body's frame already admits, each checked once however many instructions name it.
    plans: RefCell<HashSet<u32>>,
}

impl BodyVerifier<'_> {
    fn metadata(&self) -> Result<(), InvalidBytecode> {
        let body = self.body;
        self.site.require(
            body.param_count() <= body.registers,
            "parameters fit the register frame",
        )?;
        self.site.require(
            body.entry.len() == body.params.len().max(body.persistent as usize)
                && body.entry.len() <= body.registers as usize,
            "entry types cover the parameters and persistent locals",
        )?;
        self.site.require(
            u32::try_from(body.code.len()).is_ok(),
            "instruction indices fit the bytecode representation",
        )?;
        self.site.require(
            body.shadow_start == body.shadow_end || body.shadow_start as usize >= body.entry.len(),
            "shadow registers are disjoint from entry values",
        )?;
        self.site.require(
            body.persistent == 0
                || self
                    .program
                    .main_fn()
                    .and_then(|id| self.program.fn_body(id))
                    == self.site.body.map(BodyId),
            "only a session main can have persistent locals",
        )?;
        self.site.require(
            body.code.len() == body.spans.len()
                && body.code.len() == body.annotations.len()
                && body.code.len() == body.result_ownership.len(),
            "instruction metadata aligns with code",
        )?;
        self.site.require(
            body.code.len() == body.unwind.len(),
            "instruction plans align with code",
        )?;
        self.site.require(
            body.shadow_start <= body.shadow_end
                && body.shadow_end <= body.registers
                && (body.shadows.is_empty() || body.shadows.len() == body.registers as usize)
                && body
                    .shadows
                    .iter()
                    .all(|&shadow| shadow == Reg::MAX || body.is_shadow(shadow)),
            "shadow registers lie within their frame",
        )?;
        let mut shadows = HashSet::new();
        for (binding, &shadow) in body.shadows.iter().enumerate() {
            if shadow == Reg::MAX {
                continue;
            }
            self.site.require(
                binding < body.shadow_start as usize,
                "only source bindings have shadows",
            )?;
            self.site.require(
                shadows.insert(shadow),
                "each shadow keeps one source binding",
            )?;
        }
        for &plan in &body.shadow_cleanups {
            let plan = self.plan(plan, "a shadow-only cleanup names a plan")?;
            self.site.require(
                plan.retiring.is_none()
                    && plan.vacancies.is_empty()
                    && plan.entries.iter().all(|drop| body.is_shadow(drop.slot)),
                "a shadow-only cleanup names only shadows",
            )?;
        }
        for &cell in &body.cells {
            self.reg(cell)?;
        }
        self.site.require(
            body.cells.is_sorted_by(|left, right| left < right),
            "cell slots are ascending and distinct",
        )?;
        if let Some((module, closure, instance)) = body.site {
            self.site.require(
                module == body.module
                    && self
                        .program
                        .closure_bodies
                        .get(&(module.0, closure, instance))
                        == self.site.body.map(BodyId).as_ref(),
                "a closure body is registered at its site",
            )?;
            // A function value's type has no parameter modes: a call through one passes by value.
            self.site.require(
                body.params
                    .iter()
                    .all(|param| param.mode == ParamMode::ByValue),
                "a closure body takes each parameter by value",
            )?;
        }
        Ok(())
    }

    fn body(&self, body: BodyId) -> Result<&Body, InvalidBytecode> {
        self.site.get(
            &self.program.bodies,
            body.0,
            "an instruction names an existing body",
        )
    }

    fn reg(&self, reg: Reg) -> Result<(), InvalidBytecode> {
        self.site.require(
            reg < self.body.registers,
            "a register lies within its frame",
        )
    }

    fn closure(&self, target: BodyId, index: u32) -> Result<(), InvalidBytecode> {
        let body = self.body(target)?;
        self.site.require(
            body.site.is_some(),
            "a closure instruction names a body with a site",
        )?;
        let captures = self.site.get(
            &self.program.captures,
            index,
            "a capture index names an existing capture list",
        )?;
        self.site.require(
            captures.len() >= body.captures.len(),
            "a closure capture window covers every capture its body uses",
        )?;
        self.site.require(
            captures.len() == body.captures.len(),
            "a closure capture list agrees with its body's declared arity",
        )?;
        let mut shared = HashSet::new();
        for (&capture, declaration) in captures.iter().zip(&body.captures) {
            self.capture_source(capture, *declaration)?;
            if let CaptureSrc::Shared(root) = capture {
                self.site.require(
                    shared.insert(root),
                    "a closure shares a cell under one name",
                )?;
            }
        }
        Ok(())
    }

    fn target(&self, target: u32) -> Result<(), InvalidBytecode> {
        self.site.require(
            (target as usize) < self.body.code.len(),
            "a branch names an instruction",
        )
    }

    fn capture(&self, index: u32) -> Result<(), InvalidBytecode> {
        self.site.require(
            (index as usize) < self.body.captures.len(),
            "a capture root lies within its declared arity",
        )
    }

    fn capture_source(
        &self,
        capture: CaptureSrc,
        declaration: CaptureDecl,
    ) -> Result<(), InvalidBytecode> {
        let (storage, root) = match capture {
            CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => (CaptureStorage::Cell, root),
            CaptureSrc::Snapshot(source) => {
                self.site.require(
                    source.has_empty_path() && matches!(source.mode, Mode::Copy | Mode::Move),
                    "a snapshot uses an empty place and copy or move mode",
                )?;
                (CaptureStorage::Snapshot, source.place.root)
            }
        };
        self.site.require(
            storage == declaration.storage,
            "a closure capture source agrees with its declared storage",
        )?;
        self.root(root)
    }

    /// A snapshot is shared by every run of its closure.
    fn written(&self, root: Root) -> Result<(), InvalidBytecode> {
        self.root(root)?;
        self.site.require(
            !matches!(root, Root::Capture(index)
                if self.body.captures[index as usize].storage == CaptureStorage::Snapshot),
            "a write or an inout place never names a snapshot",
        )
    }

    fn root(&self, root: Root) -> Result<(), InvalidBytecode> {
        match root {
            Root::Local(reg) => self.reg(reg),
            Root::Capture(index) => self.capture(index),
        }
    }

    fn failure_metadata(&self) -> Result<(), InvalidBytecode> {
        let Some(metadata) = &self.body.failure_metadata else {
            return self.site.require(
                self.program.checked_identity.is_none(),
                "source bytecode declares failure origins",
            );
        };
        self.site.require(
            metadata.instructions.len() == self.body.code.len(),
            "failure probes align with instructions",
        )?;
        self.site.require(
            u32::try_from(metadata.sites.len()).is_ok(),
            "failure site indices fit the representation",
        )?;
        self.failure_origins(metadata)?;
        self.entry_probes(metadata)?;
        let cleanup = cleanup_boundaries(self.program, self.body);
        let mut uses = vec![Vec::new(); metadata.sites.len()];
        for probe in &metadata.entry_probes {
            uses[probe.site.0 as usize].push(Phase::Boundary);
        }
        for (pc, probes) in metadata.instructions.iter().enumerate() {
            for (index, probe) in probes.iter().enumerate() {
                self.instruction_probe(metadata, &cleanup, pc, &probes[..index], *probe)?;
                uses[probe.site.0 as usize].push(probe.phase);
            }
            self.instruction_boundaries(metadata, &cleanup, pc)?;
        }
        for (site, phases) in metadata.sites.iter().zip(uses) {
            self.site
                .require(!phases.is_empty(), "failure declarations have a binding")?;
            if matches!(site.kind, Kind::TryPropagation | Kind::Assertion) {
                self.site.require(
                    phases.len() == 2
                        && phases.contains(&Phase::Signal)
                        && phases.contains(&Phase::OutcomeBranch {
                            failure_when_taken: false,
                        }),
                    "semantic outcomes and signals share one declaration",
                )?;
            }
        }
        Ok(())
    }

    fn failure_origins(&self, metadata: &FailureMetadata) -> Result<(), InvalidBytecode> {
        for site in &metadata.sites {
            self.site.require(
                match site.origin {
                    FailureSite::HostEntry => {
                        matches!(site.kind, Kind::ResourceLimit | Kind::Cleanup)
                    }
                    FailureSite::Source { module, span } => {
                        module == self.body.module && span.start <= span.end
                    }
                },
                "failure origins name their body or host entry",
            )?;
        }
        Ok(())
    }

    fn entry_probes(&self, metadata: &FailureMetadata) -> Result<(), InvalidBytecode> {
        let entry_cleanup = self.body.params.iter().copied().any(ParamDecl::owns_linear);
        for (index, probe) in metadata.entry_probes.iter().enumerate() {
            let site = self.site.get(
                &metadata.sites,
                probe.site.0,
                "entry failure probes name declared sites",
            )?;
            self.site.require(
                (site.kind == Kind::ResourceLimit || (site.kind == Kind::Cleanup && entry_cleanup))
                    && site.origin == FailureSite::HostEntry
                    && probe.phase == Phase::Boundary,
                "entry probes declare host call admission or owned arguments",
            )?;
            self.site.require(
                !metadata.entry_probes[..index]
                    .iter()
                    .any(|previous| probe_kind(metadata, *previous) == site.kind),
                "entry failure kinds have one binding",
            )?;
        }
        self.site.require(
            metadata.entry_probes.len() == 1 + usize::from(entry_cleanup),
            "source bodies declare entry admission and any owned arguments",
        )
    }

    fn instruction_probe(
        &self,
        metadata: &FailureMetadata,
        cleanup: &[bool],
        pc: usize,
        earlier: &[FailureProbe],
        probe: FailureProbe,
    ) -> Result<(), InvalidBytecode> {
        let site = self.site.at(pc);
        site.require(
            !earlier.contains(&probe),
            "failure probe bindings are unique",
        )?;
        let declared = site.get(
            &metadata.sites,
            probe.site.0,
            "instruction failure probes name declared sites",
        )?;
        site.require(
            !earlier
                .iter()
                .any(|previous| probe_kind(metadata, *previous) == declared.kind),
            "each continuation binds one probe of each failure kind",
        )?;
        site.require(
            matches!(declared.origin, FailureSite::Source { .. }),
            "instruction probes have source origins",
        )?;
        let op = self.body.code[pc];
        let valid = match (declared.kind, probe.phase) {
            (
                Kind::TryPropagation,
                Phase::OutcomeBranch {
                    failure_when_taken: false,
                },
            ) => matches!(op, Op::JumpIfFalse(..)),
            (Kind::TryPropagation, Phase::Signal) => matches!(op, Op::Return(..)),
            (
                Kind::Assertion,
                Phase::OutcomeBranch {
                    failure_when_taken: false,
                },
            ) => matches!(op, Op::JumpIfTrue(..)),
            (Kind::Assertion | Kind::Panic, Phase::Signal) => matches!(op, Op::Panic(..)),
            (Kind::Panic, Phase::Boundary) => is_panic_boundary(op) && !matches!(op, Op::Panic(..)),
            (Kind::HostError, Phase::Boundary) => can_raise_host_error(self.program, op),
            (Kind::Cleanup, Phase::Boundary) => {
                self.cleanup_probe_reaches_boundary(metadata, cleanup, pc, probe)
            }
            (Kind::ResourceLimit, Phase::Boundary) => can_reach_resource_limit(self.program, op),
            (Kind::Cancellation | Kind::ChildTaskFailure, Phase::Boundary) => true,
            _ => false,
        };
        site.require(
            valid,
            "failure probe kind and phase match the instruction boundary",
        )
    }

    fn cleanup_probe_reaches_boundary(
        &self,
        metadata: &FailureMetadata,
        cleanup: &[bool],
        pc: usize,
        probe: FailureProbe,
    ) -> bool {
        let mut target = pc;
        let mut valid = cleanup[target];
        for _ in 0..self.body.code.len() {
            if valid {
                break;
            }
            target = match self.body.code[target] {
                Op::Release(_) => target + 1,
                Op::Jump(target) | Op::BackEdge(target) => target as usize,
                _ => break,
            };
            if target >= self.body.code.len() {
                break;
            }
            valid = cleanup[target] && metadata.instructions[target].contains(&probe);
        }
        valid
    }

    fn instruction_boundaries(
        &self,
        metadata: &FailureMetadata,
        cleanup: &[bool],
        pc: usize,
    ) -> Result<(), InvalidBytecode> {
        let site = self.site.at(pc);
        let op = self.body.code[pc];
        let probes = &metadata.instructions[pc];
        for kind in [Kind::Cancellation, Kind::ChildTaskFailure] {
            site.require(
                probes.iter().any(|probe| {
                    probe.phase == Phase::Boundary && probe_kind(metadata, *probe) == kind
                }),
                "every continuation declares scheduler failure consultation",
            )?;
        }
        for (kind, expected) in [
            (Kind::Cleanup, cleanup[pc]),
            (
                Kind::ResourceLimit,
                can_reach_resource_limit(self.program, op),
            ),
            (Kind::HostError, can_raise_host_error(self.program, op)),
            (
                Kind::Panic,
                is_panic_boundary(op)
                    && !probes
                        .iter()
                        .any(|probe| probe_kind(metadata, *probe) == Kind::Assertion),
            ),
        ] {
            site.require(
                !expected
                    || probes
                        .iter()
                        .any(|probe| probe_kind(metadata, *probe) == kind),
                "failure-capable instructions declare their boundary",
            )?;
        }
        Ok(())
    }

    fn regs(&self, regs: &[Reg]) -> Result<(), InvalidBytecode> {
        for &reg in regs {
            self.reg(reg)?;
        }
        Ok(())
    }

    fn plan(&self, index: u32, invariant: &'static str) -> Result<&CleanupPlan, InvalidBytecode> {
        let plan = self.site.get(&self.program.cleanups, index, invariant)?;
        if !self.plans.borrow_mut().insert(index) {
            return Ok(plan);
        }
        for vacancy in &plan.vacancies {
            self.root(vacancy.root)?;
            self.site.require(
                matches!(self.path(vacancy.path)?.last(), Some(Proj::Index(_))),
                "a vacancy names a selected list element",
            )?;
        }
        let mut slots: Vec<Reg> = plan.entries.iter().map(|drop| drop.slot).collect();
        slots.extend(plan.retiring);
        self.site.require(
            slots.iter().all(|&slot| slot < self.body.registers),
            "a plan slot lies within its frame",
        )?;
        slots.sort_unstable();
        self.site.require(
            slots.windows(2).all(|pair| pair[0] != pair[1]),
            "a plan names each slot once",
        )?;
        Ok(plan)
    }

    fn scope_plan(
        &self,
        index: u32,
        existing: &'static str,
        scope: &'static str,
    ) -> Result<(), InvalidBytecode> {
        let plan = self.plan(index, existing)?;
        self.site
            .require(matches!(plan.kind, PlanKind::Scope), scope)
    }

    fn instruction_plan(&self, index: u32, op: Op) -> Result<(), InvalidBytecode> {
        let plan = self.plan(index, "an instruction names an existing plan")?;
        match plan.kind {
            PlanKind::PendingCall { resume } => self.scope_plan(
                resume,
                "a resume plan names an existing plan",
                "a resume plan is a scope plan",
            ),
            // A scope plan runs no owner the call has taken from its places.
            PlanKind::Scope => match op {
                Op::Call(.., writebacks) => self.site.require(
                    self.program
                        .writebacks
                        .get(writebacks as usize)
                        .is_none_or(Vec::is_empty),
                    "a call with writebacks names a pending-call plan",
                ),
                _ => Ok(()),
            },
        }
    }

    fn consumed_temporaries(&self, regs: &[Reg]) -> Result<(), InvalidBytecode> {
        self.site.require(
            regs.iter()
                .all(|reg| *reg >= self.body.persistent && !self.body.cells.contains(reg)),
            "a register an instruction consumes is a temporary",
        )
    }

    /// Another holder of a cell reads it at any later call, so a move never empties one.
    fn keeps_cells(&self, op: Op) -> Result<(), InvalidBytecode> {
        let shared = |root| match root {
            Root::Local(reg) => self.body.cells.binary_search(&reg).is_ok(),
            Root::Capture(index) => {
                self.body.captures[index as usize].storage == CaptureStorage::Cell
            }
        };
        let empties = |operand: Operand| {
            operand.mode == Mode::Move && operand.has_empty_path() && shared(operand.place.root)
        };
        let empties = match op {
            Op::Load(_, source) | Op::Decompose(_, source, _) => empties(source),
            Op::Closure(_, _, captures) => self.program.captures[captures as usize]
                .iter()
                .any(|&capture| matches!(capture, CaptureSrc::Snapshot(source) if empties(source))),
            _ if self.body.cells.is_empty() => false,
            _ => op
                .effects(self.program.tables())
                .accesses
                .iter()
                .any(|&(reg, access)| {
                    matches!(access, Access::Take(_)) && shared(Root::Local(reg))
                }),
        };
        self.site
            .require(!empties, "a move never takes a whole shared cell")
    }

    fn window(&self, start: Reg, count: u32) -> Result<(), InvalidBytecode> {
        self.site.require(
            start
                .checked_add(count)
                .is_some_and(|end| end <= self.body.registers),
            "an operand window fits the register frame",
        )
    }

    fn path(&self, index: u32) -> Result<&[Proj], InvalidBytecode> {
        let path = self.site.get(
            &self.program.paths,
            index,
            "a path index names an existing path",
        )?;
        for &proj in path {
            match proj {
                Proj::Field(_) | Proj::Payload(..) => {}
                Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => self.reg(reg)?,
            }
        }
        Ok(path)
    }

    #[expect(clippy::too_many_lines, reason = "one arm per bytecode instruction")]
    #[expect(
        clippy::unnested_or_patterns,
        reason = "an instruction family macro sits beside single instructions"
    )]
    fn op(&self, op: Op) -> Result<(), InvalidBytecode> {
        self.site.require(
            op.uses_operand_domain(),
            "an instruction uses its declared operand domain",
        )?;
        match op {
            Op::Int(dst, _)
            | Op::Number(dst, _)
            | Op::Bool(dst, _)
            | Op::Unit(dst)
            | Op::Set(dst)
            | Op::Deque(dst)
            | Op::None(dst)
            | Op::StructCtorRef(dst, _)
            | Op::VariantRef(dst, _, _)
            | Op::Release(dst)
            | Op::Return(dst)
            | Op::Panic(dst) => self.reg(dst)?,
            Op::Float(dst, value) => {
                self.reg(dst)?;
                self.site
                    .require(value.is_finite(), "a Float literal is finite")?;
            }
            Op::Str(dst, string) => self.reg_and_entry(
                dst,
                &self.program.strings,
                string,
                "a string index names an existing string",
            )?,
            Op::FnRef(dst, id) => {
                self.reg_and_entry(
                    dst,
                    &self.program.fns,
                    id.0,
                    "a function index names an existing function",
                )?;
                self.site.require(
                    self.body(self.program.fns[id.0 as usize])?
                        .params
                        .iter()
                        .all(|param| param.mode == ParamMode::ByValue),
                    "a function value names a function that takes every parameter by value",
                )?;
            }
            Op::BuiltinRef(dst, id) => {
                self.reg_and_entry(
                    dst,
                    &self.program.world.builtins,
                    id.0,
                    "a builtin index names an existing builtin",
                )?;
                let row = self.program.world.builtins[id.0 as usize].row;
                self.site.require(
                    !row.wrapper_only,
                    "a wrapper's primitive is called directly, never through a function value",
                )?;
                self.site.require(
                    !row.first_inout,
                    "a function value names no builtin with an inout parameter",
                )?;
            }
            Op::ConstRef(dst, id) => self.reg_and_entry(
                dst,
                &self.program.consts,
                id.0,
                "a constant index names an existing constant",
            )?,
            Op::Decompose(dst, operand!(root, 0, Mode::Move), declaration) => {
                self.reg(dst)?;
                self.root(root)?;
                let declaration = self.site.get(
                    &self.program.decompositions,
                    declaration,
                    "a decomposition names an existing declaration",
                )?;
                self.site.require(
                    self.body.result_ownership[self.site.pc.expect("an instruction") as usize]
                        == declaration.product(),
                    "a decomposition result agrees with its field product",
                )?;
            }
            Op::Load(dst, operand!(root, path, mode)) => {
                self.reg(dst)?;
                self.root(root)?;
                self.path(path)?;
                self.site.require(
                    mode != Mode::Borrow || matches!(root, Root::Local(_)),
                    "a borrow names a local place",
                )?;
            }
            Op::Store(Place { root, path: 0 }, local_operand!(src, Mode::Copy | Mode::Move)) => {
                self.written(root)?;
                self.reg(src)?;
            }
            Op::Assign(dst, local_operand!(src, Mode::Copy | Mode::Move))
            | unary!(dst, src)
            | Op::Some(dst, local_operand!(src, Mode::Copy | Mode::Move))
            | Op::IterLen(dst, src)
            | Op::IterAdvance(dst, src)
            | Op::IsVariant(dst, src, _, _) => self.regs(&[dst, src])?,
            Op::Spawn(dst, closure) | Op::Supervise(dst, closure, None) => {
                self.regs(&[dst, closure])?;
                self.consumed_temporaries(&[closure])?;
            }
            Op::Supervise(dst, closure, Some(policy)) => {
                self.regs(&[dst, closure, policy])?;
                self.consumed_temporaries(&[closure, policy])?;
            }
            binary!(dst, left, right)
            | Op::IterElem(dst, local_operand!(left, Mode::Copy | Mode::Move), right) => {
                self.regs(&[dst, left, right])?;
            }
            Op::Jump(target) | Op::BackEdge(target) => self.target(target)?,
            Op::JumpIfFalse(reg, target)
            | Op::JumpIfTrue(reg, target)
            | Op::IncrementInt(reg, target) => {
                self.reg(reg)?;
                self.target(target)?;
            }
            Op::JumpIfIntGe(left, right, target) => {
                self.regs(&[left, right])?;
                self.target(target)?;
            }
            Op::Cleanup(scratch, index) => {
                self.reg(scratch)?;
                self.scope_plan(
                    index,
                    "a cleanup index names an existing plan",
                    "a structural cleanup names a scope plan",
                )?;
            }
            Op::List(dst, start, count)
            | Op::Tuple(dst, start, count)
            | Op::Concat(dst, start, count)
            | Op::Dictionary(dst, _, start, count) => {
                self.reg(dst)?;
                self.window(start, count)?;
            }
            Op::MapLit(dst, start, pairs, _) => {
                self.reg(dst)?;
                self.site.require(
                    pairs.checked_mul(2).is_some(),
                    "a map operand count fits the bytecode representation",
                )?;
                self.window(start, pairs * 2)?;
            }
            Op::Closure(dst, target, index) => {
                self.reg(dst)?;
                self.closure(target, index)?;
                // The body moves a linear capture out when it runs, so it runs once, as a task;
                // release placement may put other registers' releases between.
                if self
                    .body(target)?
                    .captures
                    .iter()
                    .any(|capture| capture.ownership.is_linear())
                {
                    let after = self.site.pc.map_or(0, |pc| pc as usize + 1);
                    let consumer = self.body.code[after.min(self.body.code.len())..]
                        .iter()
                        .find(|op| !matches!(op, Op::Release(reg) if *reg != dst));
                    self.site.require(
                        matches!(consumer,
                            Some(Op::Spawn(_, closure) | Op::Supervise(_, closure, None))
                                if *closure == dst),
                        SPAWNED_AT_ONCE,
                    )?;
                }
            }
            Op::ReadPath(dst, local_operand!(src, path, Mode::Copy | Mode::Move)) => {
                self.regs(&[dst, src])?;
                self.path(path)?;
            }
            Op::WritePath(Place { root, path }, local_operand!(src, Mode::Copy | Mode::Move)) => {
                self.written(root)?;
                self.reg(src)?;
                self.path(path)?;
            }
            Op::TupleWrite(root, path, src, source_path, _) => {
                self.written(root)?;
                self.reg(src)?;
                self.path(path)?;
                self.site.require(
                    self.path(source_path)?
                        .iter()
                        .all(|proj| matches!(proj, Proj::Field(_))),
                    "a tuple assignment source path contains only fields",
                )?;
            }
            Op::CheckPlace(root, path) => {
                self.root(root)?;
                self.path(path)?;
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                self.reg(dst)?;
                self.window(start, count)?;
                self.callee(callee, count)?;
                let window = self.program.call_window(callee, count);
                self.window(start, window)?;
                self.consumed_temporaries(&(start + count..start + window).collect::<Vec<_>>())?;
                self.call_writebacks(callee, count, writebacks)?;
            }
            Op::CallDefault(dst, body) => {
                self.reg(dst)?;
                let target = self.body(body)?;
                self.site
                    .require(target.params.is_empty(), "a default body has no parameters")?;
                self.site.require(
                    target.site.is_none(),
                    "a default body needs no closure environment",
                )?;
            }
            Op::Format(dst, src, spec) => {
                self.regs(&[dst, src])?;
                self.site.get(
                    &self.program.specs,
                    spec,
                    "a format index names an existing spec",
                )?;
            }
            Op::ScopeEnter | Op::ScopeExit | Op::Unreachable => {}
            Op::Assign(..)
            | Op::Store(..)
            | Op::WritePath(..)
            | Op::Decompose(..)
            | Op::ReadPath(..)
            | Op::Some(..)
            | Op::IterElem(..) => unreachable!("verified operand domain"),
        }
        Ok(())
    }

    fn reg_and_entry<T>(
        &self,
        reg: Reg,
        entries: &[T],
        index: u32,
        invariant: &'static str,
    ) -> Result<(), InvalidBytecode> {
        self.reg(reg)?;
        self.site.get(entries, index, invariant)?;
        Ok(())
    }

    fn callee(&self, callee: Callee, count: u32) -> Result<(), InvalidBytecode> {
        match callee {
            Callee::Fn(id) => {
                let &body =
                    self.site
                        .get(&self.program.fns, id.0, "a call names an existing function")?;
                self.site.require(
                    self.body(body)?.param_count() == count,
                    "a named call supplies every parameter",
                )?;
            }
            Callee::Dictionary(index) => {
                let declaration = self.site.get(
                    &self.program.dictionary_calls,
                    index,
                    "a dictionary call names an existing declaration",
                )?;
                self.site.require(
                    declaration.params.len() == count as usize,
                    "a dictionary call supplies every erased parameter",
                )?;
            }
            Callee::Builtin(id) => {
                let declaration = self.site.get(
                    &self.program.world.builtins,
                    id.0,
                    "a call names an existing builtin",
                )?;
                self.site.require(
                    declaration.row.params.len() == count as usize,
                    "a builtin call supplies every parameter",
                )?;
            }
            Callee::Value(reg) => self.reg(reg)?,
            Callee::Bound(dictionary, index) => {
                self.reg(dictionary)?;
                let declaration = self.site.get(
                    &self.program.bound_calls,
                    index,
                    "a bound call names an existing declaration",
                )?;
                self.site.require(
                    declaration.params.len() == count as usize,
                    "a bound call supplies every erased parameter",
                )?;
            }
            Callee::Struct(id) => {
                let info = self.site.get(
                    &self.program.world.structs,
                    id.0,
                    "a constructor names an existing struct",
                )?;
                self.site.require(
                    info.fields.len() == count as usize,
                    "a struct constructor supplies every field",
                )?;
            }
            Callee::Variant(_, _) => {}
        }
        Ok(())
    }

    fn call_writebacks(
        &self,
        callee: Callee,
        count: u32,
        index: u32,
    ) -> Result<(), InvalidBytecode> {
        let writebacks = self.site.get(
            &self.program.writebacks,
            index,
            "a writeback index names an existing plan",
        )?;
        let expected = self.expected_writebacks(callee);
        let mut parameters = HashSet::new();
        for writeback in writebacks {
            self.writeback(writeback, count, &mut parameters)?;
        }
        self.places_apart(writebacks)?;
        self.site.require(
            parameters.len() == expected.len()
                && expected.iter().all(|param| parameters.contains(param)),
            "a call's writeback set equals its callee's inout declarations",
        )?;
        if matches!(callee, Callee::Dictionary(_) | Callee::Bound(..)) {
            self.site.require(
                writebacks
                    .iter()
                    .map(|entry| entry.param)
                    .eq(expected.iter().copied()),
                "dictionary writebacks follow erased parameter order",
            )?;
        }
        if matches!(
            callee,
            Callee::Value(_) | Callee::Struct(_) | Callee::Variant(_, _)
        ) {
            self.site.require(
                index == 0,
                "an indirect or constructor call uses the empty writeback entry",
            )?;
        }
        Ok(())
    }

    /// Native code addresses every inout place before the call and writes through the addresses after
    /// it, so nothing the call or an earlier write changes selects one or lies over it.
    fn places_apart(&self, writebacks: &[Writeback]) -> Result<(), InvalidBytecode> {
        const APART: &str = "the inout places of one call do not overlap";
        let mut places: Vec<(Root, &[Proj])> = writebacks
            .iter()
            .map(|writeback| writeback.source.place)
            .map(|place| (place.root, &*self.program.paths[place.path as usize]))
            .collect();
        places.sort_unstable();
        self.site.require(
            places
                .windows(2)
                .all(|pair| pair[0].0 != pair[1].0 || !ownership::overlaps(pair[0].1, pair[1].1)),
            APART,
        )?;
        let settled = |step: &Proj| match *step {
            Proj::Field(_) | Proj::Payload(..) => true,
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => {
                self.body.cells.binary_search(&reg).is_err()
                    && places
                        .binary_search_by_key(&Root::Local(reg), |&(root, _)| root)
                        .is_err()
            }
        };
        self.site.require(
            places.iter().all(|(_, path)| path.iter().all(settled)),
            "no call changes what selects one of its inout places",
        )
    }

    fn expected_writebacks(&self, callee: Callee) -> Vec<u32> {
        match callee {
            Callee::Fn(id) => {
                inout_parameters(&self.program.body(self.program.fns[id.0 as usize]).params)
            }
            Callee::Dictionary(index) => {
                inout_parameters(&self.program.dictionary_calls[index as usize].params)
            }
            Callee::Bound(_, index) => {
                inout_parameters(&self.program.bound_calls[index as usize].params)
            }
            Callee::Builtin(id) => {
                if self.program.world.builtins[id.0 as usize].row.first_inout {
                    vec![0]
                } else {
                    Vec::new()
                }
            }
            Callee::Value(_) | Callee::Struct(_) | Callee::Variant(_, _) => Vec::new(),
        }
    }

    fn writeback(
        &self,
        writeback: &Writeback,
        count: u32,
        parameters: &mut HashSet<u32>,
    ) -> Result<(), InvalidBytecode> {
        self.site.require(
            writeback.param < count,
            "a writeback names a supplied parameter",
        )?;
        self.site.require(
            parameters.insert(writeback.param),
            "a writeback parameter has one destination",
        )?;
        self.site.require(
            matches!(writeback.source.mode, Mode::Copy | Mode::Move),
            "an inout seating operand transfers a copied or moved value",
        )?;
        self.written(writeback.source.place.root)?;
        self.path(writeback.source.place.path)?;
        self.scope_plan(
            writeback.return_plan,
            "a return plan names an existing plan",
            "a return plan is a scope plan",
        )
    }
}

/// Answers what the verifier proves of each body's registers, and the type table with every type it
/// derived.
pub fn verify(program: &Program) -> Result<(Vec<Typing>, Types), InvalidBytecode> {
    verify_enum_variant_arities(program)?;
    table_anchors(program)?;
    dictionary_declarations(program)?;
    bound_declarations(program)?;
    body_maps(program)?;
    entry_arities(program)?;
    closure_maps(program)?;
    instructions(program)?;
    let (mut typings, types) = types::verify(program)?;
    initialization::verify(program)?;
    ownership::verify(program, &mut typings)?;
    sharing::verify(program)?;
    for (index, body) in program.bodies.iter().enumerate() {
        BodyVerifier {
            program,
            body,
            site: CodeLocation::in_body(index),
            plans: RefCell::default(),
        }
        .failure_metadata()?;
    }
    Ok((typings, types))
}

pub fn verify_session_suffix(
    program: &Program,
    main: BodyId,
    from: usize,
    occupied: &[bool],
) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::in_body(main.0 as usize);
    let body = site.present(
        program.bodies.get(main.0 as usize),
        "a session main body exists",
    )?;
    site.require(
        body.entry.len() == body.persistent as usize
            && program.main_fn().and_then(|id| program.fn_body(id)) == Some(main),
        "a session suffix belongs to its persistent main",
    )?;
    initialization::verify_session_suffix(program, main, from, occupied)
}

pub(super) fn verify_enum_variant_arities(program: &Program) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    site.require(
        u32::try_from(program.world.enums.len()).is_ok()
            && program
                .world
                .enums
                .iter()
                .all(|info| u32::try_from(info.payloads.len()).is_ok()),
        "enum and variant indices fit the bytecode representation",
    )?;
    for (body, code) in program.bodies.iter().enumerate() {
        for (pc, op) in code.code.iter().enumerate() {
            let (id, variant, count) = match *op {
                Op::VariantRef(_, id, variant) | Op::IsVariant(_, _, id, variant) => {
                    (id, variant, None)
                }
                Op::Call(_, Callee::Variant(id, variant), _, count, _) => {
                    (id, variant, Some(count))
                }
                _ => continue,
            };
            let site = CodeLocation::in_body(body).at(pc);
            let info = site.get(
                &program.world.enums,
                id.0,
                "an enum reference names a declared enum",
            )?;
            let payload = site.get(
                &info.payloads,
                variant,
                "an enum reference names a declared variant",
            )?;
            if let Some(count) = count {
                site.require(
                    count as usize == payload.len(),
                    "a variant call supplies its declared payload arity",
                )?;
            }
        }
    }
    Ok(())
}

/// The bindings held to their block's end ([ADR-0209]).
pub(super) fn cleanup_owners(cleanups: &[CleanupPlan], body: &Body) -> Vec<bool> {
    let mut owners = vec![false; body.registers as usize];
    for op in &body.code {
        if let Op::Cleanup(_, plan) = *op {
            for drop in &cleanups[plan as usize].entries {
                if drop.slot < body.shadow_end {
                    owners[drop.slot as usize] = true;
                }
            }
        }
    }
    owners
}

pub(super) fn block_starts(body: &Body) -> Vec<usize> {
    let mut starts = vec![0, body.code.len()];
    for (pc, &op) in body.code.iter().enumerate() {
        if branch_target(op).is_some() || !falls_through(op) {
            starts.push(pc + 1);
            starts.extend(successors(op, pc + 1).into_iter().flatten());
        }
    }
    starts.sort_unstable();
    starts.dedup();
    starts
}

pub(super) fn successors(op: Op, next: usize) -> [Option<usize>; 2] {
    [
        falls_through(op).then_some(next),
        branch_target(op).map(|target| target as usize),
    ]
}

fn instructions(program: &Program) -> Result<(), InvalidBytecode> {
    for (index, body) in program.bodies.iter().enumerate() {
        let mut verifier = BodyVerifier {
            program,
            body,
            site: CodeLocation::in_body(index),
            plans: RefCell::default(),
        };
        verifier.metadata()?;
        for (pc, &op) in body.code.iter().enumerate() {
            verifier.site.pc = Some(pc as u32);
            verifier.instruction_plan(body.unwind[pc], op)?;
            verifier.op(op)?;
            verifier.keeps_cells(op)?;
        }
        CodeLocation::in_body(index).require(
            cycles_pass_back_edges(body),
            "every cycle of a body passes a loop back-edge",
        )?;
        scopes_nest(body, CodeLocation::in_body(index))?;
    }
    Ok(())
}

/// A spawn runs inside a scope its own body entered, every path leaves each scope it entered before
/// it returns, and paths that join agree on the scopes they are in ([R-SCOPE]).
fn scopes_nest(body: &Body, site: CodeLocation) -> Result<(), InvalidBytecode> {
    let mut depths: Vec<Option<usize>> = vec![None; body.code.len()];
    let mut pending = Vec::new();
    if let Some(entry) = depths.first_mut() {
        *entry = Some(0);
        pending.push(0);
    }
    while let Some(pc) = pending.pop() {
        let site = site.at(pc);
        let op = body.code[pc];
        let depth = depths[pc].expect("a pending instruction has its depth");
        let after = match op {
            Op::ScopeEnter => depth + 1,
            Op::ScopeExit => site.present(
                depth.checked_sub(1),
                "a scope exit closes a scope its body entered",
            )?,
            _ => depth,
        };
        site.require(
            depth > 0 || !matches!(op, Op::Spawn(..)),
            "a spawn runs inside a scope its body entered",
        )?;
        site.require(
            depth == 0 || !matches!(op, Op::Return(_)),
            "a return leaves every scope its body entered",
        )?;
        for next in successors(op, pc + 1).into_iter().flatten() {
            let Some(known) = depths.get_mut(next) else {
                continue;
            };
            match *known {
                None => {
                    *known = Some(after);
                    pending.push(next);
                }
                Some(joined) => site.require(
                    joined == after,
                    "paths that join are inside the same scopes",
                )?,
            }
        }
    }
    Ok(())
}

/// A task that loops reaches a fuel checkpoint on every iteration ([R-SCHEDULE]).
fn cycles_pass_back_edges(body: &Body) -> bool {
    const OPEN: u8 = 1;
    const DONE: u8 = 2;
    let edges = |pc: usize| match body.code[pc] {
        Op::BackEdge(_) | Op::IncrementInt(..) => [None, None],
        op => successors(op, pc + 1),
    };
    let mut marks = vec![0_u8; body.code.len()];
    for root in 0..body.code.len() {
        if marks[root] != 0 {
            continue;
        }
        marks[root] = OPEN;
        let mut path = vec![(root, 0)];
        while let Some((pc, edge)) = path.last_mut() {
            let (pc, taken) = (*pc, *edge);
            *edge += 1;
            match edges(pc).get(taken) {
                None => {
                    marks[pc] = DONE;
                    path.pop();
                }
                Some(&Some(next)) if next < marks.len() && marks[next] == OPEN => return false,
                Some(&Some(next)) if next < marks.len() && marks[next] == 0 => {
                    marks[next] = OPEN;
                    path.push((next, 0));
                }
                Some(_) => {}
            }
        }
    }
    true
}

fn probe_kind(metadata: &FailureMetadata, probe: FailureProbe) -> Kind {
    metadata.sites[probe.site.0 as usize].kind
}

fn inout_parameters(params: &[ParamDecl]) -> Vec<u32> {
    params
        .iter()
        .enumerate()
        .filter_map(|(index, param)| (param.mode == ParamMode::Inout).then_some(index as u32))
        .collect()
}

fn table_anchors(program: &Program) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    site.require(
        u32::try_from(program.bodies.len()).is_ok(),
        "body indices fit the bytecode representation",
    )?;
    site.require(
        program.writebacks.first().is_some_and(Vec::is_empty),
        "writeback entry zero is empty",
    )?;
    site.require(
        program.cleanups.first() == Some(&CleanupPlan::EMPTY_SCOPE),
        "plan entry zero is the empty scope plan",
    )?;
    site.require(
        program.paths.first().is_some_and(Vec::is_empty),
        "path entry zero is empty",
    )?;

    site.require(
        u32::try_from(program.dictionary_calls.len()).is_ok()
            && u32::try_from(program.bound_calls.len()).is_ok(),
        "dictionary declaration indices fit the bytecode representation",
    )
}

fn dictionary_declarations(program: &Program) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    for declaration in &program.dictionary_calls {
        let &body = site.get(
            &program.fns,
            declaration.function.0,
            "a dictionary declaration names an existing function",
        )?;
        let target = site.get(
            &program.bodies,
            body.0,
            "a dictionary target names an existing body",
        )?;
        site.require(
            declaration.params.len() == target.params.len(),
            "a dictionary declaration supplies its target's total arity",
        )?;
        site.require(
            declaration
                .params
                .iter()
                .zip(&target.params)
                .all(|(erased, concrete)| erased.mode == concrete.mode),
            "dictionary parameter modes match the target",
        )?;
    }
    Ok(())
}

fn bound_declarations(program: &Program) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    for declaration in &program.bound_calls {
        site.require(
            declaration.types.len() == declaration.params.len(),
            "a bound call's requirement types each erased parameter",
        )?;
        for &arm in &declaration.arms {
            let arm = site.get(
                &program.dictionary_calls,
                arm,
                "a bound call's arms name existing declarations",
            )?;
            site.require(
                arm.params.starts_with(&declaration.params)
                    && arm.params[declaration.params.len()..].iter().all(|param| {
                        param.mode == ParamMode::ByValue
                            && param.ownership == OwnershipClass::Counted
                    }),
                "a bound call's arm takes its erased parameters, then its dictionaries",
            )?;
        }
    }
    Ok(())
}

fn body_maps(program: &Program) -> Result<(), InvalidBytecode> {
    for body in program
        .fns
        .iter()
        .chain(&program.tests)
        .chain(&program.consts)
    {
        let entry = CodeLocation::default().get(
            &program.bodies,
            body.0,
            "a body map names an existing body",
        )?;
        CodeLocation::in_body(body.0 as usize).require(
            entry.site.is_none() && entry.captures.is_empty(),
            "a function, test or constant needs no closure environment",
        )?;
    }
    Ok(())
}

/// The bodies the host enters by index take exactly the arguments the host passes.
fn entry_arities(program: &Program) -> Result<(), InvalidBytecode> {
    for body in program.tests.iter().chain(&program.consts) {
        CodeLocation::in_body(body.0 as usize).require(
            program.bodies[body.0 as usize].params.is_empty(),
            "a constant or test body takes no arguments",
        )?;
    }
    if let Some(main) = program.main {
        let count = match main.abi {
            MainAbi::Ambient => 0,
            MainAbi::RootCaps => 1,
        };
        takes_by_value(
            program,
            main.function,
            count,
            "the entry takes what its calling form passes",
        )?;
    }
    for info in &program.world.structs {
        if let Some(Close::Fn(close)) = info.close {
            takes_by_value(
                program,
                close,
                1,
                "a resource's close takes the resource by value",
            )?;
        }
    }
    Ok(())
}

fn takes_by_value(
    program: &Program,
    function: FnId,
    count: usize,
    invariant: &'static str,
) -> Result<(), InvalidBytecode> {
    let &body = CodeLocation::default().get(
        &program.fns,
        function.0,
        "an entry names an existing function",
    )?;
    let params = &program.bodies[body.0 as usize].params;
    CodeLocation::in_body(body.0 as usize).require(
        params.len() == count && params.iter().all(|param| param.mode == ParamMode::ByValue),
        invariant,
    )
}

fn closure_maps(program: &Program) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    for (&(module, closure, instance), body) in in_key_order(&program.closure_bodies) {
        let body = site.get(
            &program.bodies,
            body.0,
            "a closure map names an existing body",
        )?;
        site.require(
            body.site == Some((ModuleId(module), closure, instance)),
            "a closure map agrees with its body's site",
        )?;
    }
    Ok(())
}

// A failure names the first bad entry by key, never this process's hash order.
fn in_key_order<K: Ord, V>(map: &HashMap<K, V>) -> Vec<(&K, &V)> {
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
    entries
}
