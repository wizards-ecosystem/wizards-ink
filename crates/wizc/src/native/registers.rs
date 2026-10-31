use std::cell::RefCell;

use cranelift::codegen::ir::MemFlagsData;
use cranelift::frontend::Variable;
use cranelift::prelude::{FunctionBuilder, InstBuilder, Value, types};

use crate::check::types::BuiltinId;
use crate::check::world::Builtin;
use crate::vm::Program;
use crate::vm::code::{
    Body, BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root,
};

use super::dataflow::{forward, kills};
use super::eligibility::{DirectParameterKind, path_is_empty};
use super::emit::{initialized_offset, register_offset, store_exit};
use super::{
    EXIT_FUEL, EXIT_PC, EXIT_STATUS, EXIT_TRAP_BODY, SLOT_OPAQUE, SLOT_TREE_OBJECT, SLOT_UNINIT,
    STATUS_HANDOFF,
};

pub(super) struct NativeRegisters {
    pub(super) base: Value,
    values: Vec<Variable>,
    tags: Vec<Variable>,
    fuel: Variable,
    pub(super) body_id: BodyId,
    /// The registers an exit at each instruction publishes: every live register
    /// and every register that may own a value.
    pub(super) published: Vec<Vec<bool>>,
    pub(super) unwind: Vec<Vec<bool>>,
    /// Whether this is a direct call's entry, which returns its result in
    /// machine registers and marks every other exit with an opaque tag.
    pub(super) direct_entry: bool,
    pub(super) handoffs: RefCell<Vec<usize>>,
}

impl NativeRegisters {
    pub(super) fn new(builder: &mut FunctionBuilder<'_>, init: NativeRegisterInit<'_>) -> Self {
        let NativeRegisterInit {
            base,
            exit,
            body_id,
            count,
            published,
            unwind,
            direct_entry,
        } = init;
        let mut values = Vec::with_capacity(count as usize);
        let mut tags = Vec::with_capacity(count as usize);
        let mut arguments = direct_entry
            .as_ref()
            .map(|entry| entry.arguments.iter().copied());
        for reg in 0..count {
            let value_var = builder.declare_var(types::I64);
            let tag_var = builder.declare_var(types::I64);
            let (value, tag) = match (&direct_entry, &mut arguments) {
                (Some(entry), Some(arguments)) => match entry.kinds.get(reg as usize) {
                    Some(kind) => {
                        let value = arguments.next().expect("a direct argument per parameter");
                        let tag = match kind {
                            DirectParameterKind::Scalar(kind) => {
                                builder.ins().iconst(types::I64, kind.tag())
                            }
                            DirectParameterKind::Tree => {
                                builder.ins().iconst(types::I64, SLOT_TREE_OBJECT)
                            }
                            DirectParameterKind::Tagged => {
                                arguments.next().expect("a tagged direct argument")
                            }
                        };
                        (value, tag)
                    }
                    None => (
                        builder.ins().iconst(types::I64, 0),
                        builder.ins().iconst(types::I64, SLOT_UNINIT),
                    ),
                },
                _ => (
                    builder.ins().load(
                        types::I64,
                        MemFlagsData::trusted(),
                        base,
                        register_offset(reg),
                    ),
                    builder.ins().load(
                        types::I64,
                        MemFlagsData::trusted(),
                        base,
                        initialized_offset(reg),
                    ),
                ),
            };
            builder.def_var(value_var, value);
            builder.def_var(tag_var, tag);
            values.push(value_var);
            tags.push(tag_var);
        }
        let fuel = builder.declare_var(types::I32);
        let initial_fuel = match &direct_entry {
            Some(entry) => entry.fuel,
            None => builder
                .ins()
                .load(types::I32, MemFlagsData::trusted(), exit, EXIT_FUEL),
        };
        builder.def_var(fuel, initial_fuel);
        Self {
            base,
            values,
            tags,
            fuel,
            body_id,
            published,
            unwind,
            direct_entry: direct_entry.is_some(),
            handoffs: RefCell::new(Vec::new()),
        }
    }

    /// Hands a direct call's frame to its body's resumable entry at `pc`.
    pub(super) fn handoff_if(
        &self,
        builder: &mut FunctionBuilder<'_>,
        condition: Value,
        exit: Value,
        pc: usize,
    ) {
        debug_assert!(self.direct_entry);
        let handoff = builder.create_block();
        let continued = builder.create_block();
        builder.set_cold_block(handoff);
        builder.ins().brif(condition, handoff, &[], continued, &[]);
        builder.switch_to_block(handoff);
        self.spill_published(builder, pc);
        self.spill_fuel(builder, exit);
        let pc_value = builder.ins().iconst(types::I32, pc as i64);
        store_exit(builder, exit, EXIT_PC, pc_value);
        let status = builder.ins().iconst(types::I32, STATUS_HANDOFF as i64);
        store_exit(builder, exit, EXIT_STATUS, status);
        self.return_control(builder);
        builder.switch_to_block(continued);
        let mut handoffs = self.handoffs.borrow_mut();
        if !handoffs.contains(&pc) {
            handoffs.push(pc);
        }
    }

    pub(super) fn value(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.values[reg as usize])
    }

    pub(super) fn tag(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.tags[reg as usize])
    }

    pub(super) fn set(
        &self,
        builder: &mut FunctionBuilder<'_>,
        reg: Reg,
        value: Value,
        tag: Value,
    ) {
        builder.def_var(self.values[reg as usize], value);
        builder.def_var(self.tags[reg as usize], tag);
    }

    pub(super) fn clear(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) {
        let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
        builder.def_var(self.tags[reg as usize], tag);
    }

    pub(super) fn spill(
        &self,
        builder: &mut FunctionBuilder<'_>,
        selected: impl IntoIterator<Item = Reg>,
    ) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = self.value(builder, reg);
            let tag = self.tag(builder, reg);
            builder.ins().store(
                MemFlagsData::trusted(),
                value,
                self.base,
                register_offset(reg),
            );
            builder.ins().store(
                MemFlagsData::trusted(),
                tag,
                self.base,
                initialized_offset(reg),
            );
        }
    }

    pub(super) fn spill_published(&self, builder: &mut FunctionBuilder<'_>, pc: usize) {
        self.spill_live(builder, &self.published[pc]);
    }

    pub(super) fn spill_live(&self, builder: &mut FunctionBuilder<'_>, live: &[bool]) {
        debug_assert_eq!(live.len(), self.values.len());
        for (reg, live) in live.iter().copied().enumerate() {
            if live {
                self.spill(builder, [reg as Reg]);
            } else {
                let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
                builder.ins().store(
                    MemFlagsData::trusted(),
                    tag,
                    self.base,
                    initialized_offset(reg as Reg),
                );
            }
        }
    }

    pub(super) fn spill_return(
        &self,
        builder: &mut FunctionBuilder<'_>,
        live: &[bool],
        params: u32,
    ) {
        let mut retained = live.to_vec();
        retained[..params as usize].fill(true);
        self.spill_live(builder, &retained);
    }

    pub(super) fn return_control(&self, builder: &mut FunctionBuilder<'_>) {
        if self.direct_entry {
            let value = builder.ins().iconst(types::I64, 0);
            let opaque = builder.ins().iconst(types::I64, SLOT_OPAQUE);
            builder.ins().return_(&[value, opaque]);
        } else {
            builder.ins().return_(&[]);
        }
    }

    /// Returns a direct call's result with its tag, and the fuel left above it.
    pub(super) fn return_value(&self, builder: &mut FunctionBuilder<'_>, value: Value, tag: Value) {
        debug_assert!(self.direct_entry);
        let fuel = self.fuel(builder);
        let fuel = builder.ins().uextend(types::I64, fuel);
        let fuel = builder.ins().ishl_imm_u(fuel, 32);
        let metadata = builder.ins().bor(tag, fuel);
        builder.ins().return_(&[value, metadata]);
    }

    pub(super) fn store_trap_body(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let body = builder.ins().iconst(types::I32, self.body_id.0 as i64);
        store_exit(builder, exit, EXIT_TRAP_BODY, body);
    }

    pub(super) fn reload(
        &self,
        builder: &mut FunctionBuilder<'_>,
        selected: impl IntoIterator<Item = Reg>,
    ) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                register_offset(reg),
            );
            let tag = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                initialized_offset(reg),
            );
            builder.def_var(self.values[reg as usize], value);
            builder.def_var(self.tags[reg as usize], tag);
        }
    }

    pub(super) fn fuel(&self, builder: &mut FunctionBuilder<'_>) -> Value {
        builder.use_var(self.fuel)
    }

    pub(super) fn set_fuel(&self, builder: &mut FunctionBuilder<'_>, value: Value) {
        builder.def_var(self.fuel, value);
    }

    pub(super) fn spill_fuel(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let fuel = self.fuel(builder);
        store_exit(builder, exit, EXIT_FUEL, fuel);
    }
}

pub(super) struct NativeRegisterInit<'direct_entry> {
    pub(super) base: Value,
    pub(super) exit: Value,
    pub(super) body_id: BodyId,
    pub(super) count: u32,
    pub(super) published: Vec<Vec<bool>>,
    pub(super) unwind: Vec<Vec<bool>>,
    pub(super) direct_entry: Option<DirectEntry<'direct_entry>>,
}

/// What a direct call passes its callee: the remaining fuel and each
/// parameter's value, with its tag unless the parameter's kind fixes it.
pub(super) struct DirectEntry<'arguments> {
    pub(super) fuel: Value,
    pub(super) arguments: &'arguments [Value],
    pub(super) kinds: &'arguments [DirectParameterKind],
}

pub(super) fn native_regs(op: Op, program: &Program) -> Vec<Reg> {
    match op {
        Op::Cleanup(dst, plan) => std::iter::once(dst)
            .chain(
                program.cleanups[plan as usize]
                    .entries
                    .iter()
                    .map(|drop| drop.slot),
            )
            .collect(),
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                ..
            },
        ) if path != 0 => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::Int(dst, _) | Op::Float(dst, _) | Op::Bool(dst, _) | Op::Unit(dst) => vec![dst],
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
        | Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _)
        | Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::NumericUnary(dst, src, _)
        | Op::Not(dst, src) => vec![dst, src],
        Op::Release(reg) => vec![reg],
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => vec![dst, src],
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => vec![dst],
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => vec![dst, src],
        Op::CheckPlace(Root::Local(root), path) => std::iter::once(root)
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => std::iter::once(root)
            .chain(std::iter::once(value))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::List(dst, _, 0) => vec![dst],
        Op::Closure(dst, _, captures) => std::iter::once(dst)
            .chain(
                program
                    .captures
                    .get(captures as usize)
                    .into_iter()
                    .flatten()
                    .filter_map(|source| match source {
                        CaptureSrc::Snapshot(Operand {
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
                        }) => Some(*reg),
                        _ => None,
                    }),
            )
            .collect(),
        Op::Spawn(dst, src) => vec![dst, src],
        Op::IterLen(dst, src) => vec![dst, src],
        Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
            at,
        ) => vec![dst, src, at],
        Op::VariantRef(dst, _, _) => vec![dst],
        Op::IsVariant(dst, src, _, _) => vec![dst, src],
        Op::Call(dst, Callee::Struct(_), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Variant(_, _), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::ListPush) =>
        {
            std::iter::once(dst)
                .chain(start.checked_add(1))
                .chain(list_push_writeback(program, writebacks))
                .collect()
        }
        Op::Call(dst, Callee::Builtin(_), start, count, writebacks) => std::iter::once(dst)
            .chain(start..start + count)
            .chain(list_push_writeback(program, writebacks))
            .collect(),
        Op::AddInt(dst, a, b)
        | Op::SubInt(dst, a, b)
        | Op::MulInt(dst, a, b)
        | Op::DivInt(dst, a, b)
        | Op::RemInt(dst, a, b)
        | Op::AddFloat(dst, a, b)
        | Op::SubFloat(dst, a, b)
        | Op::MulFloat(dst, a, b)
        | Op::DivFloat(dst, a, b)
        | Op::Numeric(dst, a, b, _)
        | Op::Eq(dst, a, b)
        | Op::Ne(dst, a, b)
        | Op::Lt(dst, a, b)
        | Op::Le(dst, a, b)
        | Op::Gt(dst, a, b)
        | Op::Ge(dst, a, b) => vec![dst, a, b],
        Op::Jump(_) => Vec::new(),
        Op::JumpIfFalse(reg, _)
        | Op::JumpIfTrue(reg, _)
        | Op::IncrementInt(reg, _)
        | Op::Return(reg) => vec![reg],
        Op::JumpIfIntGe(value, limit, _) => vec![value, limit],
        _ => Vec::new(),
    }
}

pub(super) fn is_builtin(program: &Program, id: BuiltinId, kind: &Builtin) -> bool {
    program
        .builtins
        .get(id.0 as usize)
        .map(|builtin| &builtin.kind)
        == Some(kind)
}

pub(super) fn list_push_writeback(program: &Program, writebacks: u32) -> Option<Reg> {
    let [writeback] = program.writebacks.get(writebacks as usize)?.as_slice() else {
        return None;
    };
    let Root::Local(root) = writeback.source.place.root else {
        return None;
    };
    (writeback.param == 0
        && writeback.source.mode == OperandMode::Move
        && path_is_empty(program, writeback.source.place.path))
    .then_some(root)
}

pub(super) fn preserved_registers(body: &Body, program: &Program) -> Vec<Vec<bool>> {
    fn transfer(body: &Body, program: &Program, op: Op, input: &[bool]) -> Vec<bool> {
        let result = op.assigned_reg().map(|dst| {
            let owned = match op {
                Op::Int(..)
                | Op::Float(..)
                | Op::Bool(..)
                | Op::Unit(..)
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
                | Op::NegFloat(..)
                | Op::Numeric(..)
                | Op::NumericUnary(..)
                | Op::Not(..)
                | Op::Eq(..)
                | Op::Ne(..)
                | Op::Lt(..)
                | Op::Le(..)
                | Op::Gt(..)
                | Op::Ge(..)
                | Op::IncrementInt(..)
                | Op::IterLen(..) => false,
                Op::Assign(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                )
                | Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                )
                | Op::Store(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) => input[src as usize],
                Op::Load(
                    _,
                    Operand {
                        place: Place { path: 0, .. },
                        mode: OperandMode::Borrow,
                    },
                ) => false,
                _ => !body.scalar[dst as usize],
            };
            (dst, owned)
        });
        let mut state = input.to_vec();
        match op {
            Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            )
            | Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            )
            | Op::Store(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => state[src as usize] = false,
            Op::Release(reg) => state[reg as usize] = false,
            Op::List(_, start, count) | Op::Tuple(_, start, count) => {
                for reg in start..start + count {
                    state[reg as usize] = false;
                }
            }
            Op::MapLit(_, start, count, _) => {
                for reg in start..start + count * 2 {
                    state[reg as usize] = false;
                }
            }
            Op::Closure(_, _, captures) => {
                for source in &program.captures[captures as usize] {
                    if let CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) = *source
                    {
                        state[reg as usize] = false;
                    }
                }
            }
            Op::Spawn(_, src) => state[src as usize] = false,
            Op::Some(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                state[src as usize] = false;
            }
            Op::WritePath(
                Place { root: _, path: _ },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => state[src as usize] = false,
            Op::Call(_, Callee::Builtin(id), _, 1, 0)
                if program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::TaskJoin) => {}
            Op::Call(_, _, start, count, writebacks) => {
                for reg in start..start + count {
                    state[reg as usize] = false;
                }
                for writeback in &program.writebacks[writebacks as usize] {
                    if let Root::Local(root) = writeback.source.place.root {
                        state[root as usize] = !body.scalar[root as usize];
                    }
                }
            }
            _ => {}
        }
        if let Some((dst, owned)) = result {
            state[dst as usize] = owned;
        }
        state
    }

    let registers = body.registers as usize;
    let mut entry = vec![false; registers];
    for (slot, scalar) in entry
        .iter_mut()
        .zip(&body.scalar)
        .take(body.param_count() as usize)
    {
        *slot = !*scalar;
    }
    for &reg in &body.cells {
        entry[reg as usize] = true;
    }
    let step =
        |pc: usize, _: usize, input: &Vec<bool>| transfer(body, program, body.code[pc], input);
    let fixpoint = forward(body, entry, step, |_, _, current, incoming| {
        let mut changed = false;
        for (slot, incoming) in current.iter_mut().zip(incoming) {
            changed |= *incoming && !*slot;
            *slot |= *incoming;
        }
        changed
    });
    let mut states: Vec<Vec<bool>> = fixpoint
        .states(step)
        .into_iter()
        .map(|state| state.unwrap_or_else(|| vec![false; registers]))
        .collect();
    for state in &mut states {
        for &reg in &body.cells {
            state[reg as usize] = true;
        }
    }
    states
}

/// The registers every path from entry to each instruction leaves holding a
/// value: parameters and assignments, less what an instruction consumes.
pub(super) fn initialized_registers(body: &Body, program: &Program) -> Vec<Option<Vec<bool>>> {
    let mut entry = vec![false; body.registers as usize];
    entry[..body.param_count() as usize].fill(true);
    let transfer = |pc: usize, _: usize, input: &Vec<bool>| {
        let op = body.code[pc];
        let mut output = input.clone();
        for reg in kills(op, program) {
            output[reg as usize] = false;
        }
        if let Some(dst) = op.assigned_reg() {
            output[dst as usize] = true;
        }
        output
    };
    let join = |_: usize, _: bool, current: &mut Vec<bool>, incoming: &Vec<bool>| {
        let mut changed = false;
        for (current, incoming) in current.iter_mut().zip(incoming) {
            changed |= *current && !*incoming;
            *current &= *incoming;
        }
        changed
    };
    forward(body, entry, transfer, join).states(transfer)
}

pub(super) fn abnormal_cleanup_publication(
    body: &Body,
    program: &Program,
    owners: &[Vec<bool>],
    initialized: &[Option<Vec<bool>>],
) -> Result<Vec<Vec<bool>>, String> {
    let mut publication = owners.to_vec();
    for (pc, state) in initialized.iter().enumerate() {
        let Some(state) = state else { continue };
        let plan = body
            .unwind
            .get(pc)
            .and_then(|&plan| program.cleanups.get(plan as usize))
            .ok_or_else(|| format!("instruction {pc} has no declared unwind plan"))?;
        for vacancy in &plan.vacancies {
            let path = program
                .paths
                .get(vacancy.path as usize)
                .ok_or_else(|| format!("instruction {pc} has no declared vacancy path"))?;
            for projection in path {
                let reg = match *projection {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => reg as usize,
                    Proj::Field(_) => continue,
                };
                if state.get(reg) != Some(&true) {
                    return Err(format!(
                        "instruction {pc} vacancy operand {reg} is not initialized"
                    ));
                }
                publication[pc][reg] = true;
            }
        }
    }
    Ok(publication)
}

fn path_regs(program: &Program, path: u32) -> Option<Vec<Reg>> {
    let path = program.paths.get(path as usize)?;
    path.iter()
        .map(|projection| match projection {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => Some(*reg),
            Proj::Field(_) => None,
        })
        .collect()
}
