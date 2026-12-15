//! Sparse instruction typing for native lowering.

use wizir::code::{Access, Body, Op, Reg, Shape, Type};
use wizir::types::{self, Event};

#[derive(Default)]
struct Instruction {
    before: Vec<(Reg, Type)>,
    vacant: Option<Reg>,
    result: Option<Type>,
    continues: bool,
    scope: Option<usize>,
}

/// The verified types a lowering actually reads, not a register-by-instruction matrix.
pub(super) struct Typing {
    instructions: Vec<Option<Instruction>>,
}

impl Typing {
    pub(super) fn reference(params: &[wizir::code::TypeId], result: wizir::code::TypeId) -> Self {
        let before = params
            .iter()
            .enumerate()
            .map(|(reg, &ty)| (reg as Reg, Type::Owned(ty)))
            .collect();
        Self {
            instructions: vec![Some(Instruction {
                before,
                result: Some(Type::Owned(result)),
                ..Instruction::default()
            })],
        }
    }

    /// Walks one verified body with a context the caller reuses for the complete program.
    pub(super) fn new(context: &types::Context<'_>, body: &Body) -> Result<Self, String> {
        let mut instructions: Vec<Option<Instruction>> =
            (0..body.code.len()).map(|_| None).collect();
        let mut joins = vec![false; body.code.len()];
        for frame in &body.frames {
            joins[frame.pc as usize] = true;
        }
        let mut block = 0;
        let mut cleared = vec![Some(0); body.registers as usize];
        cleared[..body.params.len()].fill(None);
        let walked = types::walk(
            context,
            body,
            &body.frames,
            |event| match event {
                Event::Before(pc, state) => {
                    if joins[pc] {
                        block = pc + 1;
                    }
                    let effects = body.code[pc].effects(context.tables);
                    let mut instruction = Instruction::default();
                    for &(reg, access) in &effects.accesses {
                        let ty = state.get(reg as usize).copied().unwrap_or(Type::Void);
                        let slot = &mut cleared[reg as usize];
                        match access {
                            Access::Write => {
                                if slot.is_some_and(|point| (block..=pc).contains(&point)) {
                                    instruction.vacant = Some(reg);
                                }
                                *slot = None;
                            }
                            Access::Take(_) | Access::Drop => *slot = Some(pc + 1),
                            Access::Clobber | Access::Update(_) => *slot = None,
                            Access::Read(_) | Access::Inspect => {}
                        }
                        if access.reads()
                            && ty != Type::Void
                            && !instruction.before.iter().any(|&(seen, _)| seen == reg)
                        {
                            instruction.before.push((reg, ty));
                        }
                    }
                    instructions[pc] = Some(instruction);
                    Ok(())
                }
                Event::Arrives(..) | Event::Branches(..) => Ok(()),
            },
            true,
        )
        .map_err(|refused| {
            format!(
                "native typing refuses instruction {}: {}",
                refused.pc, refused.invariant
            )
        })?;
        for (instruction, result) in instructions.iter_mut().zip(walked.typing.results) {
            if let Some(instruction) = instruction {
                instruction.result = result;
            }
        }
        let types = context.types.borrow();
        if body.code.is_empty() {
            return Err("native body has no instructions".to_owned());
        }
        let mut live = vec![false; body.code.len()];
        let mut scopes: Vec<Option<Option<usize>>> = vec![None; body.code.len()];
        let mut parents = vec![None; body.code.len()];
        scopes[0] = Some(None);
        let mut next = vec![0usize];
        while let Some(pc) = next.pop() {
            if live[pc] {
                continue;
            }
            live[pc] = true;
            let scope = scopes[pc].expect("a queued instruction has an incoming scope");
            let instruction = instructions[pc]
                .as_mut()
                .ok_or("a live instruction has no type state")?;
            instruction.scope = scope;
            let op = body.code[pc];
            let outgoing = match op {
                Op::ScopeEnter => {
                    parents[pc] = scope;
                    Some(pc)
                }
                Op::ScopeExit => {
                    let enter = scope.ok_or_else(|| {
                        format!("native scope exit at instruction {pc} has no entry")
                    })?;
                    parents[enter]
                }
                _ => scope,
            };
            instruction.continues = types::falls_through(op)
                && !matches!(
                    instruction
                        .result
                        .and_then(Type::id)
                        .and_then(|ty| types.get(ty)),
                    Some(Shape::Never)
                );
            let mut arrive = |target: usize| -> Result<(), String> {
                let incoming = scopes
                    .get_mut(target)
                    .ok_or_else(|| format!("native branch targets unknown instruction {target}"))?;
                match incoming {
                    Some(previous) if *previous != outgoing => Err(format!(
                        "native scope differs on paths to instruction {target}"
                    )),
                    Some(_) => Ok(()),
                    None => {
                        *incoming = Some(outgoing);
                        next.push(target);
                        Ok(())
                    }
                }
            };
            if let Some(target) = types::branch_target(op) {
                arrive(target as usize)?;
            }
            if instruction.continues && pc + 1 < body.code.len() {
                arrive(pc + 1)?;
            }
        }
        for (row, live) in instructions.iter_mut().zip(live) {
            if !live {
                *row = None;
            }
        }
        Ok(Self { instructions })
    }

    pub(super) fn specialize(
        &mut self,
        layouts: &mut super::Layouts,
        instance: super::Instance,
    ) -> Result<(), String> {
        for instruction in self.instructions.iter_mut().flatten() {
            for ty in instruction
                .before
                .iter_mut()
                .map(|(_, ty)| ty)
                .chain(&mut instruction.result)
            {
                *ty = layouts.resolve_type(instance, *ty)?;
            }
        }
        Ok(())
    }

    pub(super) fn continues(&self, pc: usize) -> bool {
        self.instructions[pc]
            .as_ref()
            .is_some_and(|instruction| instruction.continues)
    }

    pub(super) fn reachable(&self, pc: usize) -> bool {
        self.instructions.get(pc).is_some_and(Option::is_some)
    }

    pub(super) fn scope(&self, pc: usize) -> Option<usize> {
        self.instructions.get(pc)?.as_ref()?.scope
    }

    /// The type a reachable instruction reads from `reg`, including its access checks and selectors.
    pub(super) fn before(&self, pc: usize, reg: Reg) -> Option<Type> {
        self.instructions
            .get(pc)?
            .as_ref()?
            .before
            .iter()
            .find_map(|&(seen, ty)| (seen == reg).then_some(ty))
    }

    /// A register omitted at a join can still have an owner on an incoming edge.
    pub(super) fn vacant(&self, pc: usize, reg: Reg) -> bool {
        self.instructions[pc]
            .as_ref()
            .is_some_and(|step| step.vacant == Some(reg))
    }

    /// The type an instruction writes after its operands have been checked.
    pub(super) fn result(&self, pc: usize) -> Option<Type> {
        self.instructions.get(pc)?.as_ref()?.result
    }
}
