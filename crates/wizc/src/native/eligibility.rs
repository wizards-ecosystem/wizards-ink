use crate::check::types::EnumId;
use crate::check::world::Builtin;
use crate::vm::Program;
use crate::vm::code::{
    Body, BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root,
};

use super::aggregates::{PackedKind, TreeSchema};
use super::dataflow::{
    entry_reaches_without_write, forward, kills, op_successors, reaching_writes,
    unique_reaching_assignment,
};
use super::emit::{native_number, native_numeric};
use super::fusion::{DirectPredicate, aggregate_construction};
use super::preparation::{register_kinds, scalar_kind_at};
use super::registers::{list_push_writeback, native_regs};
use super::tasks::ScalarClosurePlan;
use super::{NativeValue, ScalarKind};

#[derive(Clone, Copy)]
pub(super) enum DirectAbstract {
    Unknown,
    Param(u32),
    Scalar(NativeValue),
    EmptyTree(u32),
    Predicate(DirectPredicate),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectParameterKind {
    Scalar(ScalarKind),
    Tree,
    Tagged,
}

pub(super) fn result_kind(body: &Body, kinds: &[Option<ScalarKind>]) -> Option<ScalarKind> {
    let mut result = None;
    for op in &body.code {
        let Op::Return(reg) = *op else {
            continue;
        };
        let kind = kinds[reg as usize]?;
        match result {
            Some(existing) if existing != kind => return None,
            _ => result = Some(kind),
        }
    }
    result
}

pub(super) fn regional_kinds(body: &Body, program: &Program) -> Vec<Option<ScalarKind>> {
    let mut kinds = register_kinds(body, program);
    for op in &body.code {
        let dst = match *op {
            Op::VariantRef(dst, _, _)
            | Op::Call(
                dst,
                Callee::Fn(_) | Callee::Dictionary(_) | Callee::Struct(_) | Callee::Variant(_, _),
                _,
                _,
                _,
            ) => dst,
            _ => continue,
        };
        kinds[dst as usize] = None;
    }
    kinds
}

pub(super) fn native_capture_kinds(body: &Body) -> Option<Vec<ScalarKind>> {
    let count = body
        .code
        .iter()
        .filter_map(|op| match *op {
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => Some(index as usize + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let mut captures = vec![None; count];
    for op in &body.code {
        let Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Capture(index),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = *op
        else {
            continue;
        };
        let kind = body.scalar_types[dst as usize]?.into();
        match captures[index as usize] {
            Some(existing) if existing != kind => return None,
            _ => captures[index as usize] = Some(kind),
        }
    }
    captures.into_iter().collect()
}

pub(super) fn native_capture_preloads(body: &Body) -> Option<Vec<(Reg, usize)>> {
    let mut loads = Vec::new();
    let mut prefix = true;
    for op in &body.code {
        match *op {
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) if prefix => loads.push((dst, index as usize)),
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(_),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => return None,
            _ => prefix = false,
        }
    }
    Some(loads)
}

pub(super) fn scalar_closure_plan(
    outer: &Body,
    kinds: &[Option<ScalarKind>],
    pc: usize,
    body: BodyId,
    captures: u32,
    program: &Program,
) -> Option<ScalarClosurePlan> {
    let sources = program.captures.get(captures as usize)?;
    let captures = sources
        .iter()
        .map(|source| match *source {
            CaptureSrc::Snapshot(Operand {
                place:
                    Place {
                        root: Root::Local(reg),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            }) => Some((reg, false)),
            CaptureSrc::Snapshot(Operand {
                place:
                    Place {
                        root: Root::Local(reg),
                        path: 0,
                    },
                mode: OperandMode::Move,
            }) => Some((reg, true)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let captures = captures
        .into_iter()
        .map(|(reg, moved)| {
            (!outer.cells.contains(&reg))
                .then(|| scalar_kind_at(outer, program, kinds, pc, reg))
                .flatten()
                .map(|kind| (reg, moved, kind))
        })
        .collect::<Option<Vec<_>>>()?;
    let (module, site) = program.body(body).site?;
    Some(ScalarClosurePlan {
        body,
        module,
        site,
        copy: program.copy_of.contains_key(&body),
        captures,
        result_scalar: program.body(body).result_scalar,
    })
}

/// Bodies with direct calls and operations, except terminal panic tails that
/// hand their complete frames back to the VM; oversized frames are excluded.
pub(super) fn direct_body_candidates(program: &Program, excluded: &[bool]) -> Vec<bool> {
    fn terminal_tail(body: &Body, pc: usize) -> bool {
        let mut message = match body.code[pc] {
            Op::Panic(_) | Op::Unreachable => return true,
            Op::Str(dst, _) => dst,
            _ => return false,
        };
        for next in pc + 1..body.code.len() {
            if !fallthrough_only(body, next) {
                return false;
            }
            match body.code[next] {
                Op::Panic(src) => return src == message,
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
                ) if src == message => message = dst,
                _ => return false,
            }
        }
        false
    }
    fn shape(op: Op, body: &Body, program: &Program) -> bool {
        let local = |reg: Reg| !body.cells.contains(&reg);
        match op {
            Op::Number(_, index) => native_number(program, index).is_some(),
            Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => native_numeric(numeric),
            Op::Int(..)
            | Op::Float(..)
            | Op::Bool(..)
            | Op::Unit(..)
            | Op::Assign(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Move,
                    ..
                },
            )
            | Op::Release(..)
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
            | Op::NegFloat(..)
            | Op::Not(..)
            | Op::Jump(..)
            | Op::JumpIfFalse(..)
            | Op::JumpIfTrue(..)
            | Op::JumpIfIntGe(..)
            | Op::IncrementInt(..)
            | Op::Eq(..)
            | Op::Ne(..)
            | Op::Lt(..)
            | Op::Le(..)
            | Op::Gt(..)
            | Op::Ge(..) => true,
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
            ) => local(src) && body.scalar[src as usize] && body.scalar[dst as usize],
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => local(src),
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                },
            ) => local(dst) && local(src) && selected_field(program, path).is_some() && dst != src,
            Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => local(dst),
            Op::VariantRef(dst, id, variant) => {
                local(dst) && program.enum_variant_arity(id, variant) == Some(0)
            }
            Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), start, count, 0) => {
                local(dst)
                    && start
                        .checked_add(count)
                        .is_some_and(|end| (start..end).all(local))
            }
            Op::Call(dst, Callee::Fn(_) | Callee::Dictionary(_), start, count, 0) => {
                local(dst)
                    && start
                        .checked_add(count)
                        .is_some_and(|end| (start..end).all(local))
            }
            Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
            Op::Return(reg) => local(reg),
            _ => false,
        }
    }

    let mut direct: Vec<_> = program
        .bodies
        .iter()
        .zip(excluded)
        .map(|(body, excluded)| {
            !excluded
                && body.cells.is_empty()
                && !body.has_linear()
                && body
                    .code
                    .iter()
                    .copied()
                    .enumerate()
                    .all(|(pc, op)| shape(op, body, program) || terminal_tail(body, pc))
        })
        .collect();
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            if !direct[index] {
                continue;
            }
            let calls_supported = body.code.iter().enumerate().all(|(pc, op)| match *op {
                Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => program
                    .call_body(body, pc, callee)
                    .is_some_and(|target| direct[target.0 as usize]),
                _ => true,
            });
            if !calls_supported {
                direct[index] = false;
                changed = true;
            }
        }
        if !changed {
            return direct;
        }
    }
}

pub(super) fn direct_tree_read_only(program: &Program, direct_bodies: &[bool]) -> Vec<bool> {
    let mut read_only = direct_bodies.to_vec();
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            if !read_only[index] {
                continue;
            }
            let writes = body.code.iter().copied().enumerate().any(|(pc, op)| {
                if aggregate_construction(op, program).is_some() {
                    return true;
                }
                match op {
                    Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                        program
                            .call_body(body, pc, callee)
                            .is_none_or(|target| !read_only[target.0 as usize])
                    }
                    Op::Call(..) => true,
                    Op::CallDefault(_, body) => !read_only[body.0 as usize],
                    Op::Spawn(..) => true,
                    _ => false,
                }
            });
            if writes {
                read_only[index] = false;
                changed = true;
            }
        }
        if !changed {
            return read_only;
        }
    }
}

pub(super) struct DirectParameterAnalysis {
    pub(super) kinds: Vec<Vec<DirectParameterKind>>,
    /// Whether every return of a direct body delivers a tree.
    pub(super) tree_results: Vec<bool>,
}

/// The instruction before `pc` is its only predecessor.
pub(super) fn fallthrough_only(body: &Body, pc: usize) -> bool {
    body.code
        .iter()
        .enumerate()
        .filter(|(at, _)| op_successors(body, *at).contains(&pc))
        .map(|(at, _)| at)
        .eq(std::iter::once(pc - 1))
}

/// The variant a match arm has proved `src` to be at `pc`: the arm's
/// `IsVariant` and `JumpIfFalse` lead straight into `pc`.
fn tested_variant(body: &Body, pc: usize, src: Reg) -> Option<PackedKind> {
    let test_pc = pc.checked_sub(2)?;
    let Op::IsVariant(test, tested, id, variant) = body.code[test_pc] else {
        return None;
    };
    let Op::JumpIfFalse(condition, target) = body.code[test_pc + 1] else {
        return None;
    };
    (tested == src
        && test != src
        && condition == test
        && target as usize != pc
        && fallthrough_only(body, test_pc + 1)
        && fallthrough_only(body, pc))
    .then_some(PackedKind::Enum(id, variant))
}

/// Whether projecting `field` out of `src` at `pc` yields a tree: the compiler
/// proved no scalar result, and no schema the source can have holds a scalar
/// in that field. A match arm's variant test narrows the schemas to its
/// variant's; otherwise every unnested schema with the field counts.
fn projection_is_tree(
    body: &Body,
    schemas: &[TreeSchema],
    pc: usize,
    src: Reg,
    field: u32,
) -> bool {
    let tested = tested_variant(body, pc, src);
    body.scalar_results[pc].is_none()
        && schemas.iter().all(|schema| {
            schema.nested != u32::MAX
                || field >= schema.fields
                || tested.is_some_and(|kind| schema.kind() != kind)
                || !schema.scalar_field(field)
        })
}

pub(super) fn field_path(program: &Program, path: u32) -> Option<&[Proj]> {
    let fields = program.paths.get(path as usize)?;
    (!fields.is_empty() && fields.iter().all(|field| matches!(field, Proj::Field(_))))
        .then_some(fields)
}

pub(super) fn selected_field(program: &Program, path: u32) -> Option<u32> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Field(field)] => Some(*field),
        _ => None,
    }
}

pub(super) fn direct_parameter_analysis(
    program: &Program,
    direct_bodies: &[bool],
    schemas: &[TreeSchema],
) -> DirectParameterAnalysis {
    fn states(
        body_id: BodyId,
        program: &Program,
        schemas: &[TreeSchema],
        parameters: &[Vec<DirectParameterKind>],
        results: &[bool],
    ) -> Vec<Option<Vec<bool>>> {
        let body = program.body(body_id);
        let mut entry = vec![false; body.registers as usize];
        for (reg, kind) in parameters[body_id.0 as usize].iter().copied().enumerate() {
            entry[reg] = kind == DirectParameterKind::Tree;
        }
        let transfer = |pc: usize, _: usize, input: &Vec<bool>| {
            let mut outgoing = input.clone();
            match body.code[pc] {
                Op::Assign(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                )
                | Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                }
                Op::Assign(
                    dst,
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
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                    outgoing[src as usize] = false;
                }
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
                        mode: OperandMode::Copy,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                }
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
                        mode: OperandMode::Move,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                    outgoing[src as usize] = false;
                }
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    },
                ) if path != 0 => {
                    outgoing[dst as usize] = outgoing[src as usize]
                        && selected_field(program, path)
                            .is_some_and(|field| projection_is_tree(body, schemas, pc, src, field));
                }
                Op::VariantRef(dst, id, variant) => {
                    outgoing[dst as usize] = program.enum_variant_arity(id, variant) == Some(0);
                }
                Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                    outgoing[dst as usize] = true;
                }
                Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => {
                    outgoing[dst as usize] = program
                        .call_body(body, pc, callee)
                        .is_some_and(|target| results[target.0 as usize]);
                }
                Op::Release(reg) => outgoing[reg as usize] = false,
                op => {
                    for reg in kills(op, program) {
                        outgoing[reg as usize] = false;
                    }
                }
            }
            outgoing
        };
        let join = |_: usize, _: bool, current: &mut Vec<bool>, next: &Vec<bool>| {
            let mut changed = false;
            for (current, next) in current.iter_mut().zip(next) {
                if *current && !*next {
                    *current = false;
                    changed = true;
                }
            }
            changed
        };
        forward(body, entry, transfer, join).states(transfer)
    }

    fn tree_argument(
        body_id: BodyId,
        mut before: usize,
        mut reg: Reg,
        program: &Program,
        schemas: &[TreeSchema],
        parameters: &[Vec<DirectParameterKind>],
        results: &[bool],
    ) -> bool {
        let mut visiting = Vec::new();
        let body = program.body(body_id);
        for _ in 0..body.code.len().max(1) {
            if visiting.contains(&(body_id, before, reg)) {
                return false;
            }
            visiting.push((body_id, before, reg));
            let Some((pc, op)) = unique_reaching_assignment(body, program, before, reg) else {
                return reaching_writes(body, program, before, reg).is_empty()
                    && entry_reaches_without_write(body, program, before, reg)
                    && (reg < body.param_count())
                    && parameters[body_id.0 as usize][reg as usize] == DirectParameterKind::Tree;
            };
            match op {
                Op::VariantRef(_, id, variant) => {
                    return program.enum_variant_arity(id, variant) == Some(0);
                }
                Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                    return true;
                }
                Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => {
                    return program
                        .call_body(body, pc, callee)
                        .is_some_and(|target| results[target.0 as usize]);
                }
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    },
                ) if path != 0 => {
                    let Some(field) = selected_field(program, path) else {
                        return false;
                    };
                    if !projection_is_tree(body, schemas, pc, src, field) {
                        return false;
                    }
                    before = pc;
                    reg = src;
                }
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
                | Op::Store(
                    Place {
                        root: Root::Local(_),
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
                ) => {
                    before = pc;
                    reg = src;
                }
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(local),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    },
                ) => {
                    before = pc;
                    reg = local;
                }
                _ => return false,
            }
        }
        false
    }

    let mut parameters = program
        .bodies
        .iter()
        .enumerate()
        .map(|(body_id, body)| {
            (0..body.param_count())
                .map(|reg| match body.scalar_types[reg as usize] {
                    Some(kind) => DirectParameterKind::Scalar(kind.into()),
                    None if direct_bodies[body_id] => DirectParameterKind::Tree,
                    None => DirectParameterKind::Tagged,
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut results = direct_bodies.to_vec();
    loop {
        let analyses = program
            .bodies
            .iter()
            .enumerate()
            .map(|(body, _)| states(BodyId(body as u32), program, schemas, &parameters, &results))
            .collect::<Vec<_>>();
        let mut changed = false;
        for (body_id, body) in program.bodies.iter().enumerate() {
            if results[body_id] {
                let mut saw_return = false;
                let tree_result = body.code.iter().enumerate().all(|(pc, op)| {
                    let Op::Return(reg) = *op else {
                        return true;
                    };
                    let Some(state) = analyses[body_id][pc].as_ref() else {
                        return true;
                    };
                    saw_return = true;
                    state[reg as usize]
                });
                if !saw_return || !tree_result {
                    results[body_id] = false;
                    changed = true;
                }
            }
        }
        for (target, body) in program.bodies.iter().enumerate() {
            for param in 0..body.param_count() as usize {
                if parameters[target][param] != DirectParameterKind::Tree {
                    continue;
                }
                let mut saw_call = false;
                let mut all_tree = true;
                for (caller, caller_body) in program.bodies.iter().enumerate() {
                    for (pc, op) in caller_body.code.iter().copied().enumerate() {
                        let Op::Call(
                            _,
                            callee @ (Callee::Fn(_) | Callee::Dictionary(_)),
                            start,
                            count,
                            0,
                        ) = op
                        else {
                            continue;
                        };
                        if program.call_body(caller_body, pc, callee) != Some(BodyId(target as u32))
                            || param >= count as usize
                        {
                            continue;
                        }
                        if analyses[caller][pc].is_none() {
                            continue;
                        }
                        saw_call = true;
                        let argument_tree = tree_argument(
                            BodyId(caller as u32),
                            pc,
                            start + param as u32,
                            program,
                            schemas,
                            &parameters,
                            &results,
                        );
                        all_tree &= argument_tree;
                    }
                }
                if !saw_call || !all_tree {
                    parameters[target][param] = DirectParameterKind::Tagged;
                    changed = true;
                }
            }
        }
        if !changed {
            return DirectParameterAnalysis {
                kinds: parameters,
                tree_results: results,
            };
        }
    }
}

pub(super) fn op_is_native(
    pc: usize,
    body: &Body,
    kinds: &[Option<ScalarKind>],
    program: &Program,
    direct_bodies: &[bool],
    direct_body: bool,
    classes: &[crate::vm::code::OwnershipClass],
) -> bool {
    let op = body.code[pc];
    if body.result_ownership[pc] == crate::vm::code::OwnershipClass::Linear {
        return false;
    }
    if native_regs(op, program)
        .into_iter()
        .any(|reg| classes[reg as usize] == crate::vm::code::OwnershipClass::Linear)
    {
        return false;
    }
    let local = |reg: Reg| !body.cells.contains(&reg);
    match op {
        Op::Number(_, index) => native_number(program, index).is_some(),
        Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => native_numeric(numeric),
        Op::Cleanup(dst, plan) => {
            local(dst)
                && program.cleanups[plan as usize].vacancies.is_empty()
                && program.cleanups[plan as usize]
                    .entries
                    .iter()
                    .all(|drop| local(drop.slot))
        }
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Assign(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
        | Op::Release(..)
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
        | Op::NegFloat(..)
        | Op::Not(..)
        | Op::Jump(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::JumpIfIntGe(..)
        | Op::IncrementInt(..) => true,
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => local(src),
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) if list_index(program, path).is_some() => {
            local(dst)
                && local(src)
                && kinds[dst as usize] == Some(ScalarKind::Int)
                && list_index(program, path).is_some_and(local)
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => local(dst) && local(src) && field_path(program, path).is_some() && dst != src,
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => local(dst),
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
        ) => kinds[dst as usize].is_some() && native_capture_preloads(body).is_some(),
        Op::CheckPlace(Root::Local(root), path) => {
            local(root)
                && (path_is_empty(program, path) || list_index(program, path).is_some_and(local))
        }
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
        ) => {
            local(dst)
                && local(src)
                && (list_index(program, path).is_some_and(local)
                    || (map_key(program, path).is_some_and(local)
                        && map_read_option(body, pc, dst).is_some()))
        }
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
        ) => {
            local(root)
                && local(value)
                && (list_index(program, path).is_some_and(local)
                    || map_key(program, path).is_some_and(local))
        }
        Op::List(dst, _, 0) => local(dst),
        Op::Closure(dst, closure, captures) => {
            local(dst) && scalar_closure_plan(body, kinds, pc, closure, captures, program).is_some()
        }
        Op::Spawn(dst, src) => local(dst) && local(src),
        Op::IterLen(dst, src) => local(dst) && local(src),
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
        ) => local(dst) && local(src) && local(at),
        Op::VariantRef(dst, id, variant) => {
            local(dst) && program.enum_variant_arity(id, variant) == Some(0)
        }
        Op::Call(dst, Callee::Struct(_), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
        }
        Op::Call(dst, Callee::Variant(_, _), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
        }
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
                && program
                    .call_body(body, pc, callee)
                    .is_some_and(|target| direct_bodies[target.0 as usize])
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks) => {
            local(dst)
                && start.checked_add(1).is_some_and(local)
                && program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::ListPush)
                && list_push_writeback(program, writebacks).is_some_and(local)
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0) => {
            local(dst)
                && program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::MapNew)
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::CountOnes) =>
        {
            local(dst)
                && local(start)
                && kinds.get(dst as usize) == Some(&Some(ScalarKind::Int))
                && matches!(
                    kinds.get(start as usize),
                    Some(Some(ScalarKind::Int | ScalarKind::Fixed(_)))
                )
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0) => {
            local(dst)
                && local(start)
                && program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::TaskJoin)
        }
        Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
        Op::Eq(..) | Op::Ne(..) | Op::Lt(..) | Op::Le(..) | Op::Gt(..) | Op::Ge(..) => true,
        Op::Return(reg) => direct_body || kinds.get(reg as usize).is_some_and(Option::is_some),
        _ => false,
    }
}

pub(super) fn path_is_empty(program: &Program, path: u32) -> bool {
    program.paths.get(path as usize).is_some_and(Vec::is_empty)
}

pub(super) fn list_index(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Index(reg)] => Some(*reg),
        _ => None,
    }
}

pub(super) fn map_key(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Key(reg)] => Some(*reg),
        _ => None,
    }
}

pub(super) fn map_read_option(body: &Body, pc: usize, result: Reg) -> Option<EnumId> {
    for op in body.code.iter().skip(pc + 1) {
        match *op {
            Op::Release(reg) if reg != result => {}
            Op::IsVariant(_, src, id, _) if src == result => return Some(id),
            _ => return None,
        }
    }
    None
}

pub(super) fn call_retains_linear_cleanup(
    body: &Body,
    program: &Program,
    pc: usize,
    classes: &[crate::vm::code::OwnershipClass],
) -> bool {
    use crate::vm::code::{OwnershipClass, PlanKind};
    let Some(&Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), start, count, 0)) =
        body.code.get(pc)
    else {
        return false;
    };
    let Some(end) = start.checked_add(count) else {
        return false;
    };
    let Some(plan) = body
        .unwind
        .get(pc)
        .and_then(|id| program.cleanups.get(*id as usize))
    else {
        return false;
    };
    let plan = match plan.kind {
        PlanKind::Scope => plan,
        PlanKind::PendingCall { resume } => {
            let Some(plan) = program.cleanups.get(resume as usize) else {
                return false;
            };
            plan
        }
    };
    plan.kind == PlanKind::Scope
        && plan.entries.iter().any(|drop| {
            !(start..end).contains(&drop.slot)
                && classes.get(drop.slot as usize) == Some(&OwnershipClass::Linear)
        })
}
