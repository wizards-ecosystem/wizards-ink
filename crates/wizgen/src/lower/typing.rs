//! Sparse instruction typing for native lowering.

use wizir::code::{Access, Binding, Body, Reg, Shape, Type, TypeId, Types};
use wizir::types::{self, Event};

#[derive(Default)]
struct Instruction {
    before: Vec<(Reg, Type)>,
    displaced: Vec<(Reg, Type)>,
    result: Option<Type>,
    continues: bool,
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
        let walked = types::walk(
            context,
            body,
            &body.frames,
            |event| match event {
                Event::Before(pc, state) => {
                    let effects = body.code[pc].effects(context.tables);
                    let mut instruction = Instruction::default();
                    for &(reg, access) in &effects.accesses {
                        let ty = state.get(reg as usize).copied().unwrap_or(Type::Void);
                        if access.reads()
                            && ty != Type::Void
                            && !instruction.before.iter().any(|&(seen, _)| seen == reg)
                        {
                            instruction.before.push((reg, ty));
                        }
                        if matches!(access, Access::Write)
                            && ty != Type::Void
                            && !instruction.displaced.iter().any(|&(seen, _)| seen == reg)
                        {
                            instruction.displaced.push((reg, ty));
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
        let mut live = vec![false; body.code.len()];
        let mut next = vec![0usize];
        while let Some(pc) = next.pop() {
            if live[pc] {
                continue;
            }
            live[pc] = true;
            let instruction = instructions[pc]
                .as_mut()
                .ok_or("a live instruction has no type state")?;
            let op = body.code[pc];
            if let Some(target) = types::branch_target(op) {
                next.push(target as usize);
            }
            instruction.continues = types::falls_through(op)
                && !matches!(
                    instruction
                        .result
                        .and_then(Type::id)
                        .and_then(|ty| types.get(ty)),
                    Some(Shape::Never)
                );
            if instruction.continues && pc + 1 < body.code.len() {
                next.push(pc + 1);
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
        types: &mut Types,
        template: TypeId,
        receiver: TypeId,
    ) -> Result<(), String> {
        let mut binding = Binding::default();
        if !types.bind(template, receiver, &mut binding) {
            return Err("closer does not accept its concrete receiver".to_owned());
        }
        let mut resolved = std::collections::HashMap::new();
        for instruction in self.instructions.iter_mut().flatten() {
            for ty in instruction
                .before
                .iter_mut()
                .chain(&mut instruction.displaced)
                .map(|(_, ty)| ty)
                .chain(&mut instruction.result)
            {
                let Some(id) = ty.id() else {
                    continue;
                };
                let actual = *resolved
                    .entry(id)
                    .or_insert_with(|| types.instantiate(id, &binding));
                *ty = ty.with(actual.ok_or("unbound type in a resource closer")?);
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

    /// The type a reachable instruction reads from `reg`, including its access checks and selectors.
    pub(super) fn before(&self, pc: usize, reg: Reg) -> Option<Type> {
        self.instructions
            .get(pc)?
            .as_ref()?
            .before
            .iter()
            .find_map(|&(seen, ty)| (seen == reg).then_some(ty))
    }

    /// The type an instruction writes after its operands have been checked.
    pub(super) fn result(&self, pc: usize) -> Option<Type> {
        self.instructions.get(pc)?.as_ref()?.result
    }

    /// A live destination the instruction overwrites and whose old owned value lowering releases.
    pub(super) fn displaced(&self, pc: usize, reg: Reg) -> Option<Type> {
        self.instructions
            .get(pc)?
            .as_ref()?
            .displaced
            .iter()
            .find_map(|&(seen, ty)| (seen == reg).then_some(ty))
    }
}
