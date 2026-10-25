//! Structural and slot dataflow checks at the lowering and ownership boundaries.

mod borrows;
mod initialization;
mod ownership;
mod places;
mod representations;

#[cfg(test)]
mod borrow_tests;
#[cfg(test)]
mod failure_tests;
#[cfg(test)]
mod ownership_tests;
#[cfg(test)]
mod place_tests;
#[cfg(test)]
mod representation_tests;

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use crate::interp::ExecutionError;

use super::code::{
    Body, BodyId, Callee, CaptureSrc, CaptureStorage, CleanupPlan, Op, ParamMode, PlanKind,
    Program, Proj, Reg, Root,
};

#[derive(Clone, Copy, Default)]
struct Site {
    body: Option<u32>,
    pc: Option<u32>,
}

impl Site {
    fn require(self, valid: bool, invariant: &'static str) -> Result<(), ExecutionError> {
        if valid {
            Ok(())
        } else {
            Err(ExecutionError::InvalidBytecode {
                body: self.body,
                pc: self.pc,
                invariant,
            })
        }
    }

    fn get<'a, T>(
        self,
        entries: &'a [T],
        index: u32,
        invariant: &'static str,
    ) -> Result<&'a T, ExecutionError> {
        self.require((index as usize) < entries.len(), invariant)?;
        Ok(&entries[index as usize])
    }
}

pub(super) fn verify(program: &Program) -> Result<(), ExecutionError> {
    verify_enum_variant_arities(program)?;
    let site = Site::default();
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
        u32::try_from(program.dictionary_calls.len()).is_ok(),
        "dictionary declaration indices fit the bytecode representation",
    )?;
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
    for builtin in &program.builtins {
        site.require(
            builtin.first_inout == crate::check::world::builtin_first_inout(builtin.kind)
                && builtin.first_read == crate::check::world::builtin_first_read(builtin.kind),
            "a builtin declaration matches its canonical parameter mode",
        )?;
    }
    for body in program
        .fns
        .iter()
        .chain(&program.tests)
        .chain(&program.consts)
    {
        site.get(&program.bodies, body.0, "a body map names an existing body")?;
    }
    site.require(
        program.copy_fns.len() <= program.fns.len(),
        "a function has at most one Copy body",
    )?;
    for (function, copy) in program.copy_fns.iter().enumerate() {
        if let Some(copy) = copy {
            site.require(
                program.copy_of.get(copy) == Some(&program.fns[function]),
                "a function's Copy body is planned from its general body",
            )?;
        }
    }
    for (default, &function) in &program.default_fns {
        let general = site.get(
            &program.fns,
            function.0,
            "a default body names an existing function",
        )?;
        let owner = site.get(
            &program.bodies,
            default.0,
            "a default map names an existing body",
        )?;
        site.require(
            owner.module == program.bodies[general.0 as usize].module
                && program
                    .copy_of
                    .get(default)
                    .is_none_or(|planned| program.default_fns.get(planned) == Some(&function)),
            "a default body belongs to its function's module and plan pair",
        )?;
    }
    for (&(module, closure), body) in &program.copy_closure_bodies {
        let copy = site.get(
            &program.bodies,
            body.0,
            "a Copy closure map names an existing body",
        )?;
        site.require(
            copy.site == Some((crate::check::types::ModuleId(module), closure)),
            "a Copy closure map agrees with its body's site",
        )?;
        site.require(
            program.copy_of.contains_key(body)
                && program.copy_of.get(body) == program.closure_bodies.get(&(module, closure)),
            "a Copy closure body is planned from its site's general body",
        )?;
    }
    for (copy, general) in &program.copy_of {
        site.require(
            !program.copy_of.contains_key(general),
            "a Copy body is planned from a general body",
        )?;
        let copy = site.get(
            &program.bodies,
            copy.0,
            "a Copy body names an existing body",
        )?;
        let general = site.get(
            &program.bodies,
            general.0,
            "a Copy body's general body exists",
        )?;
        let shape = |body: &Body| {
            (
                body.params
                    .iter()
                    .map(|param| param.mode)
                    .collect::<Vec<_>>(),
                body.scalar_types
                    .get(..body.params.len())
                    .map(<[_]>::to_vec),
                body.result_scalar,
                body.cells
                    .iter()
                    .filter(|cell| (**cell as usize) < body.params.len())
                    .copied()
                    .collect::<Vec<_>>(),
            )
        };
        site.require(
            shape(copy) == shape(general),
            "a Copy body is entered exactly as its general body is",
        )?;
    }
    for (index, body) in program.bodies.iter().enumerate() {
        let site = Site {
            body: Some(index as u32),
            pc: None,
        };
        site.require(
            body.copy_calls.windows(2).all(|pair| pair[0] < pair[1]),
            "Copy call sites are recorded once, in order",
        )?;
        for &pc in &body.copy_calls {
            site.require(
                matches!(
                    body.code.get(pc as usize),
                    Some(Op::Call(_, Callee::Fn(function), ..))
                        if program.copy_fns.get(function.0 as usize).copied().flatten().is_some()
                ),
                "a Copy call site names a function with a Copy body",
            )?;
        }
    }
    for body in program.tests.iter().chain(&program.consts) {
        Site {
            body: Some(body.0),
            pc: None,
        }
        .require(
            program.bodies[body.0 as usize].params.is_empty(),
            "a constant or test body takes no arguments",
        )?;
    }
    for (&(module, closure), body) in &program.closure_bodies {
        let body = site.get(
            &program.bodies,
            body.0,
            "a closure map names an existing body",
        )?;
        site.require(
            body.site == Some((crate::check::types::ModuleId(module), closure)),
            "a closure map agrees with its body's site",
        )?;
    }
    for (index, body) in program.bodies.iter().enumerate() {
        let mut verifier = BodyVerifier {
            program,
            body,
            site: Site {
                body: Some(index as u32),
                pc: None,
            },
        };
        verifier.metadata()?;
        for (pc, &op) in body.code.iter().enumerate() {
            verifier.site.pc = Some(pc as u32);
            verifier.instruction_plan(body.unwind[pc], op)?;
            verifier.op(op)?;
        }
    }
    initialization::verify(program)?;
    representations::verify(program)?;
    ownership::verify(program)?;
    for (index, body) in program.bodies.iter().enumerate() {
        BodyVerifier {
            program,
            body,
            site: Site {
                body: Some(index as u32),
                pc: None,
            },
        }
        .failure_metadata()?;
    }
    Ok(())
}

pub(crate) fn verify_enum_variant_arities(program: &Program) -> Result<(), ExecutionError> {
    let site = Site::default();
    site.require(
        u32::try_from(program.enum_variant_arities.len()).is_ok()
            && program
                .enum_variant_arities
                .iter()
                .all(|variants| u32::try_from(variants.len()).is_ok()),
        "enum and variant indices fit the bytecode representation",
    )?;
    if program.enum_variant_arities.is_empty() && program.checked_identity.is_none() {
        return Ok(());
    }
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
            let site = Site {
                body: Some(body as u32),
                pc: Some(pc as u32),
            };
            let variants = site.get(
                &program.enum_variant_arities,
                id.0,
                "an enum reference names a declared enum",
            )?;
            let &arity = site.get(
                variants,
                variant,
                "an enum reference names a declared variant",
            )?;
            if let Some(count) = count {
                site.require(
                    count == arity,
                    "a variant call supplies its declared payload arity",
                )?;
            }
        }
    }
    Ok(())
}

struct BodyVerifier<'a> {
    program: &'a Program,
    body: &'a Body,
    site: Site,
}

impl BodyVerifier<'_> {
    fn metadata(&self) -> Result<(), ExecutionError> {
        let body = self.body;
        self.site.require(
            body.param_count() <= body.registers,
            "parameters fit the register frame",
        )?;
        self.site.require(
            body.scalar.len() == body.registers as usize
                && body.scalar_types.len() == body.registers as usize,
            "register metadata covers the frame",
        )?;
        self.site.require(
            u32::try_from(body.code.len()).is_ok(),
            "instruction indices fit the bytecode representation",
        )?;
        self.site.require(
            body.code.len() == body.spans.len()
                && body.code.len() == body.scalar_results.len()
                && body.code.len() == body.result_ownership.len(),
            "instruction metadata aligns with code",
        )?;
        self.site.require(
            body.code.len() == body.unwind.len(),
            "instruction plans align with code",
        )?;
        for (pc, (&class, scalar)) in body
            .result_ownership
            .iter()
            .zip(&body.scalar_results)
            .enumerate()
        {
            Site {
                pc: Some(pc as u32),
                ..self.site
            }
            .require(
                (scalar.is_none()
                    && body.code[pc].assigned_reg().is_some()
                    && !matches!(body.code[pc], Op::Store(..)))
                    || class == super::code::OwnershipClass::None,
                "non-results and scalar results have no ownership",
            )?;
        }
        for &cell in &body.cells {
            self.reg(cell)?;
        }
        if let Some((module, closure)) = body.site {
            let registered = match self.site.body.map(BodyId) {
                Some(id) if self.program.copy_of.contains_key(&id) => {
                    &self.program.copy_closure_bodies
                }
                _ => &self.program.closure_bodies,
            };
            self.site.require(
                module == body.module
                    && registered.get(&(module.0, closure)) == self.site.body.map(BodyId).as_ref(),
                "a closure body is registered at its site",
            )?;
        }
        Ok(())
    }

    fn failure_metadata(&self) -> Result<(), ExecutionError> {
        use super::code::{FailureOrigin, FailureProbePhase as Phase, FailureSiteKind as Kind};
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
        for site in &metadata.sites {
            self.site.require(
                match site.origin {
                    FailureOrigin::HostEntry => {
                        matches!(site.kind, Kind::ResourceLimit | Kind::Cleanup)
                    }
                    FailureOrigin::Source { module, span } => {
                        module == self.body.module && span.start <= span.end
                    }
                },
                "failure origins name their body or host entry",
            )?;
        }
        let entry_cleanup = self
            .body
            .params
            .iter()
            .any(super::code::ParamDecl::owns_linear);
        for (index, probe) in metadata.entry_probes.iter().enumerate() {
            let site = self.site.get(
                &metadata.sites,
                probe.site.0,
                "entry failure probes name declared sites",
            )?;
            self.site.require(
                (site.kind == Kind::ResourceLimit || (site.kind == Kind::Cleanup && entry_cleanup))
                    && site.origin == FailureOrigin::HostEntry
                    && probe.phase == Phase::Boundary,
                "entry probes declare host call admission or owned arguments",
            )?;
            self.site.require(
                !metadata.entry_probes[..index]
                    .iter()
                    .any(|previous| metadata.sites[previous.site.0 as usize].kind == site.kind),
                "entry failure kinds have one binding",
            )?;
        }
        self.site.require(
            metadata.entry_probes.len() == 1 + usize::from(entry_cleanup),
            "source bodies declare entry admission and any owned arguments",
        )?;
        let cleanup = super::code::cleanup_boundaries(self.program, self.body);
        let mut uses = vec![Vec::new(); metadata.sites.len()];
        for probe in &metadata.entry_probes {
            uses[probe.site.0 as usize].push(Phase::Boundary);
        }
        for (pc, probes) in metadata.instructions.iter().enumerate() {
            let at = Site {
                pc: Some(pc as u32),
                ..self.site
            };
            let op = self.body.code[pc];
            for (index, probe) in probes.iter().enumerate() {
                at.require(
                    !probes[..index].contains(probe),
                    "failure probe bindings are unique",
                )?;
                let site = at.get(
                    &metadata.sites,
                    probe.site.0,
                    "instruction failure probes name declared sites",
                )?;
                at.require(
                    !probes[..index]
                        .iter()
                        .any(|previous| metadata.sites[previous.site.0 as usize].kind == site.kind),
                    "each continuation binds one probe of each failure kind",
                )?;
                uses[probe.site.0 as usize].push(probe.phase);
                at.require(
                    matches!(site.origin, FailureOrigin::Source { .. }),
                    "instruction probes have source origins",
                )?;
                let valid = match (site.kind, probe.phase) {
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
                    (Kind::Panic, Phase::Boundary) => {
                        super::code::panic_boundary(op) && !matches!(op, Op::Panic(..))
                    }
                    (Kind::HostError, Phase::Boundary) => super::code::host_error(self.program, op),
                    (Kind::Cleanup, Phase::Boundary) => {
                        let mut target = pc;
                        let mut valid = cleanup[target];
                        for _ in 0..self.body.code.len() {
                            if valid {
                                break;
                            }
                            target = match self.body.code[target] {
                                Op::Release(_) => target + 1,
                                Op::Jump(target) => target as usize,
                                _ => break,
                            };
                            if target >= self.body.code.len() {
                                break;
                            }
                            valid =
                                cleanup[target] && metadata.instructions[target].contains(probe);
                        }
                        valid
                    }
                    (Kind::ResourceLimit, Phase::Boundary) => {
                        super::code::resource_limit(self.program, op)
                    }
                    (Kind::Cancellation | Kind::ChildTaskFailure, Phase::Boundary) => true,
                    _ => false,
                };
                at.require(
                    valid,
                    "failure probe kind and phase match the instruction boundary",
                )?;
            }
            for kind in [Kind::Cancellation, Kind::ChildTaskFailure] {
                at.require(
                    probes.iter().any(|probe| {
                        probe.phase == Phase::Boundary
                            && metadata.sites[probe.site.0 as usize].kind == kind
                    }),
                    "every continuation declares scheduler failure consultation",
                )?;
            }
            for (kind, expected) in [
                (Kind::Cleanup, cleanup[pc]),
                (
                    Kind::ResourceLimit,
                    super::code::resource_limit(self.program, op),
                ),
                (Kind::HostError, super::code::host_error(self.program, op)),
                (
                    Kind::Panic,
                    super::code::panic_boundary(op)
                        && !probes.iter().any(|probe| {
                            metadata.sites[probe.site.0 as usize].kind == Kind::Assertion
                        }),
                ),
            ] {
                at.require(
                    !expected
                        || probes
                            .iter()
                            .any(|probe| metadata.sites[probe.site.0 as usize].kind == kind),
                    "failure-capable instructions declare their boundary",
                )?;
            }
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

    fn reg(&self, reg: Reg) -> Result<(), ExecutionError> {
        self.site.require(
            reg < self.body.registers,
            "a register lies within its frame",
        )
    }

    fn regs(&self, regs: &[Reg]) -> Result<(), ExecutionError> {
        for &reg in regs {
            self.reg(reg)?;
        }
        Ok(())
    }

    fn plan(&self, index: u32, invariant: &'static str) -> Result<&CleanupPlan, ExecutionError> {
        let plan = self.site.get(&self.program.cleanups, index, invariant)?;
        for vacancy in &plan.vacancies {
            self.root(vacancy.root)?;
            self.site.require(
                matches!(self.path(vacancy.path)?.last(), Some(Proj::Index(_))),
                "a vacancy names a selected list element",
            )?;
        }
        for drop in &plan.entries {
            self.site.require(
                drop.slot < self.body.registers,
                "a plan slot lies within its frame",
            )?;
        }
        Ok(plan)
    }

    fn scope_plan(
        &self,
        index: u32,
        existing: &'static str,
        scope: &'static str,
    ) -> Result<(), ExecutionError> {
        let plan = self.plan(index, existing)?;
        self.site
            .require(matches!(plan.kind, PlanKind::Scope), scope)
    }

    fn instruction_plan(&self, index: u32, op: Op) -> Result<(), ExecutionError> {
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

    fn window(&self, start: Reg, count: u32) -> Result<(), ExecutionError> {
        self.site.require(
            start
                .checked_add(count)
                .is_some_and(|end| end <= self.body.registers),
            "an operand window fits the register frame",
        )
    }

    fn root(&self, root: Root) -> Result<(), ExecutionError> {
        match root {
            Root::Local(reg) => self.reg(reg),
            Root::Capture(index) => self.capture(index),
        }
    }

    fn capture(&self, index: u32) -> Result<(), ExecutionError> {
        self.site.require(
            (index as usize) < self.body.captures.len(),
            "a capture root lies within its declared arity",
        )
    }

    fn path(&self, index: u32) -> Result<&[Proj], ExecutionError> {
        let path = self.site.get(
            &self.program.paths,
            index,
            "a path index names an existing path",
        )?;
        for &proj in path {
            match proj {
                Proj::Field(_) => {}
                Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => self.reg(reg)?,
            }
        }
        Ok(path)
    }

    fn target(&self, target: u32) -> Result<(), ExecutionError> {
        self.site.require(
            target as usize <= self.body.code.len(),
            "a branch names an instruction or the body end",
        )
    }

    /// Whether the body being verified runs a Copy plan.
    fn runs_copy_plan(&self) -> bool {
        self.site
            .body
            .is_some_and(|body| self.program.copy_of.contains_key(&BodyId(body)))
    }

    /// A default body's plan is the plan of the call whose argument window
    /// receives it, directly or lent from `owner`: that call names the default's
    /// function, and enters its Copy body only for a Copy default.
    fn default_plan_agrees(&self, owner: Reg, default: BodyId) -> bool {
        let Some(&function) = self.program.default_fns.get(&default) else {
            return !self.program.copy_of.contains_key(&default);
        };
        let Some(pc) = self.site.pc else {
            return false;
        };
        let mut held = vec![owner];
        for (offset, op) in self.body.code[pc as usize + 1..].iter().enumerate() {
            match *op {
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Borrow,
                    },
                ) if held.contains(&src) => held.push(dst),
                Op::Call(_, callee, start, count, _)
                    if held.iter().any(|reg| (start..start + count).contains(reg)) =>
                {
                    return callee == Callee::Fn(function)
                        && self.body.enters_copy(pc as usize + 1 + offset)
                            == self.program.copy_of.contains_key(&default);
                }
                _ => {}
            }
        }
        false
    }

    fn body(&self, body: BodyId) -> Result<&Body, ExecutionError> {
        self.site.get(
            &self.program.bodies,
            body.0,
            "an instruction names an existing body",
        )
    }

    fn op(&self, op: Op) -> Result<(), ExecutionError> {
        self.site.require(
            op.operand_domain(),
            "an instruction uses its declared operand domain",
        )?;
        match op {
            Op::Int(dst, _)
            | Op::Float(dst, _)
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
            Op::Str(dst, string) => {
                self.reg(dst)?;
                self.site.get(
                    &self.program.strings,
                    string,
                    "a string index names an existing string",
                )?;
            }
            Op::FnRef(dst, id) => {
                self.reg(dst)?;
                self.site.get(
                    &self.program.fns,
                    id.0,
                    "a function index names an existing function",
                )?;
            }
            Op::BuiltinRef(dst, id) => {
                self.reg(dst)?;
                self.site.get(
                    &self.program.builtins,
                    id.0,
                    "a builtin index names an existing builtin",
                )?;
            }
            Op::ConstRef(dst, id) => {
                self.reg(dst)?;
                self.site.get(
                    &self.program.consts,
                    id.0,
                    "a constant index names an existing constant",
                )?;
            }
            Op::Decompose(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Move,
                },
                declaration,
            ) => {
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
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path },
                    mode,
                },
            ) if path != 0 => {
                self.reg(dst)?;
                self.root(root)?;
                self.path(path)?;
                self.site.require(
                    mode != OperandMode::Borrow || matches!(root, Root::Local(_)),
                    "projected borrows name local places",
                )?;
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                },
            ) => {
                self.reg(dst)?;
                self.root(root)?;
            }
            Op::Store(
                Place { root, path: 0 },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                self.root(root)?;
                self.reg(src)?;
            }
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            )
            | Op::NegInt(dst, src)
            | Op::NegFloat(dst, src)
            | Op::NumericUnary(dst, src, _)
            | Op::Not(dst, src)
            | Op::Some(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            )
            | Op::IterLen(dst, src)
            | Op::IterAdvance(dst, src)
            | Op::Spawn(dst, src)
            | Op::AddIntImm(dst, src, _)
            | Op::SubIntImm(dst, src, _)
            | Op::MulIntImm(dst, src, _)
            | Op::DivIntImm(dst, src, _)
            | Op::RemIntImm(dst, src, _)
            | Op::IsVariant(dst, src, _, _) => self.regs(&[dst, src])?,
            Op::AddInt(dst, a, b)
            | Op::SubInt(dst, a, b)
            | Op::MulInt(dst, a, b)
            | Op::DivInt(dst, a, b)
            | Op::RemInt(dst, a, b)
            | Op::AddFloat(dst, a, b)
            | Op::SubFloat(dst, a, b)
            | Op::MulFloat(dst, a, b)
            | Op::DivFloat(dst, a, b)
            | Op::RemFloat(dst, a, b)
            | Op::Numeric(dst, a, b, _)
            | Op::Eq(dst, a, b)
            | Op::Ne(dst, a, b)
            | Op::Lt(dst, a, b)
            | Op::Le(dst, a, b)
            | Op::Gt(dst, a, b)
            | Op::Ge(dst, a, b)
            | Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(a),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
                b,
            ) => self.regs(&[dst, a, b])?,
            Op::Jump(target) => self.target(target)?,
            Op::JumpIfFalse(reg, target)
            | Op::JumpIfTrue(reg, target)
            | Op::IncrementInt(reg, target) => {
                self.reg(reg)?;
                self.target(target)?;
            }
            Op::JumpIfIntGe(a, b, target) => {
                self.regs(&[a, b])?;
                self.target(target)?;
            }
            Op::Cleanup(reg, index) => {
                self.reg(reg)?;
                self.scope_plan(
                    index,
                    "a cleanup index names an existing plan",
                    "a structural cleanup names a scope plan",
                )?;
            }
            Op::List(dst, start, count)
            | Op::Tuple(dst, start, count)
            | Op::Concat(dst, start, count) => {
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
                self.site.require(
                    self.program.copy_of.contains_key(&target) == self.runs_copy_plan(),
                    "a closure runs the plan of the body that creates it",
                )?;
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
                for (&capture, declaration) in captures.iter().zip(&body.captures) {
                    self.site.require(
                        match capture {
                            CaptureSrc::Snapshot(source) => {
                                source.empty()
                                    && matches!(source.mode, OperandMode::Copy | OperandMode::Move)
                            }
                            CaptureSrc::Shared(_) | CaptureSrc::Boxed(_) => true,
                        },
                        "a snapshot uses an empty place and copy or move mode",
                    )?;
                    let storage = match capture {
                        CaptureSrc::Shared(Root::Local(_))
                        | CaptureSrc::Boxed(Root::Local(_))
                        | CaptureSrc::Shared(Root::Capture(_))
                        | CaptureSrc::Boxed(Root::Capture(_)) => CaptureStorage::Cell,
                        CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(_),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(_),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(_),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(_),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => CaptureStorage::Snapshot,
                        CaptureSrc::Snapshot(_) => unreachable!("validated snapshot operand"),
                    };
                    self.site.require(
                        storage == declaration.storage,
                        "a closure capture source agrees with its declared storage",
                    )?;
                    match capture {
                        CaptureSrc::Shared(Root::Local(reg))
                        | CaptureSrc::Boxed(Root::Local(reg))
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => self.reg(reg)?,
                        CaptureSrc::Shared(Root::Capture(index))
                        | CaptureSrc::Boxed(Root::Capture(index))
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(index),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(index),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => self.capture(index)?,
                        CaptureSrc::Snapshot(_) => unreachable!("validated snapshot operand"),
                    }
                }
            }
            Op::ReadPath(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                self.regs(&[dst, src])?;
                self.path(path)?;
            }
            Op::WritePath(
                Place { root, path },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                self.root(root)?;
                self.reg(src)?;
                self.path(path)?;
            }
            Op::TupleWrite(root, path, src, source_path, _) => {
                self.root(root)?;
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
            Op::Call(dst, callee, start, count, index) => {
                self.reg(dst)?;
                self.window(start, count)?;
                match callee {
                    Callee::Fn(id) => {
                        let &body = self.site.get(
                            &self.program.fns,
                            id.0,
                            "a call names an existing function",
                        )?;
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
                        self.site.get(
                            &self.program.builtins,
                            id.0,
                            "a call names an existing builtin",
                        )?;
                    }
                    Callee::Value(reg) => self.reg(reg)?,
                    Callee::Struct(_) | Callee::Variant(_, _) => {}
                }
                let writebacks = self.site.get(
                    &self.program.writebacks,
                    index,
                    "a writeback index names an existing plan",
                )?;
                let expected: Vec<u32> = match callee {
                    Callee::Fn(id) => self
                        .program
                        .body(self.program.fns[id.0 as usize])
                        .params
                        .iter()
                        .enumerate()
                        .filter_map(|(index, param)| {
                            (param.mode == ParamMode::Inout).then_some(index as u32)
                        })
                        .collect(),
                    Callee::Dictionary(index) => self.program.dictionary_calls[index as usize]
                        .params
                        .iter()
                        .enumerate()
                        .filter_map(|(index, param)| {
                            (param.mode == ParamMode::Inout).then_some(index as u32)
                        })
                        .collect(),
                    Callee::Builtin(id) => {
                        if self.program.builtins[id.0 as usize].first_inout {
                            vec![0]
                        } else {
                            Vec::new()
                        }
                    }
                    Callee::Value(_) | Callee::Struct(_) | Callee::Variant(_, _) => Vec::new(),
                };
                let mut parameters = std::collections::HashSet::new();
                for writeback in writebacks {
                    self.site.require(
                        writeback.param < count,
                        "a writeback names a supplied parameter",
                    )?;
                    self.site.require(
                        parameters.insert(writeback.param),
                        "a writeback parameter has one destination",
                    )?;
                    self.site.require(
                        matches!(writeback.source.mode, OperandMode::Copy | OperandMode::Move),
                        "an inout seating operand transfers a copied or moved value",
                    )?;
                    self.root(writeback.source.place.root)?;
                    self.path(writeback.source.place.path)?;
                    self.scope_plan(
                        writeback.return_plan,
                        "a return plan names an existing plan",
                        "a return plan is a scope plan",
                    )?;
                }
                self.site.require(
                    parameters.len() == expected.len()
                        && expected.iter().all(|param| parameters.contains(param)),
                    "a call's writeback set equals its callee's inout declarations",
                )?;
                if matches!(callee, Callee::Dictionary(_)) {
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
            }
            Op::CallDefault(dst, body) => {
                self.reg(dst)?;
                self.site.require(
                    self.body(body)?.params.is_empty(),
                    "a default body has no parameters",
                )?;
                self.site.require(
                    self.default_plan_agrees(dst, body),
                    "a default runs the plan of the call it fills",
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
            | Op::Load(..)
            | Op::Store(..)
            | Op::WritePath(..)
            | Op::Decompose(..)
            | Op::ReadPath(..)
            | Op::Some(..)
            | Op::IterElem(..) => unreachable!("verified operand domain"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod initialization_tests;
