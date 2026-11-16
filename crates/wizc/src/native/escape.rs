use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, ParamMode, Reg, Root, operand};

use super::aggregates::{PackedKind, construction_tags};
use super::dataflow::{kills, op_successors, owning_registers};
use super::eligibility::{fallthrough_only, selected_field};
use super::fusion::aggregate_construction;
use super::regions::loop_regions;
use super::registers::native_regs;
use super::{SLOT_TREE_OBJECT, ScalarType};

/// Bytes of one body's frame candidate B may take; past it constructions keep the arena.
const STACK_SLOT_BUDGET: u32 = 4096;

/// Where E-7's lexical arena regions end in one body, decided without annotations.
pub(super) struct RegionPlan {
    /// Every return truncates the arena to the activation's mark.
    pub(super) at_return: bool,
    /// Per instruction: a loop header whose back edges truncate the arena to the iteration's mark.
    pub(super) loops: Vec<bool>,
}

/// A frame's trees reach its caller only through its result or an `inout` writeback: native code
/// admits no non-scalar capture, send or cell, so this is the whole escape summary of a body.
pub(super) fn region_plan(body: &Body, program: &Program) -> RegionPlan {
    let at_return = body.result_scalar.is_some()
        && body.cells.is_empty()
        && body
            .params
            .iter()
            .enumerate()
            .all(|(reg, param)| param.mode != ParamMode::Inout || body.scalar[reg]);
    RegionPlan {
        at_return,
        loops: loop_plan(body, program),
    }
}

/// A header qualifies when every edge into it from at or after it lies on its cycle, one of them
/// truncates, and no register the cycle writes may hold a non-scalar value at the header.
fn loop_plan(body: &Body, program: &Program) -> Vec<bool> {
    let len = body.code.len();
    let mut loops = vec![false; len];
    if len == 0 || !body.cells.is_empty() {
        return loops;
    }
    let regions = loop_regions(body);
    let owning = owning_registers(body, program);
    let registers = body.registers as usize;
    let mut written = vec![Vec::new(); len];
    let mut borrows = vec![false; registers];
    for (pc, op) in body.code.iter().copied().enumerate() {
        let region = regions[pc];
        if written[region].is_empty() {
            written[region] = vec![false; registers];
        }
        for reg in kills(op, program) {
            written[region][reg as usize] = true;
        }
        if let Op::Load(dst, operand!(_, _, OperandMode::Borrow)) = op {
            borrows[dst as usize] = true;
        }
    }
    let mut truncating = vec![false; len];
    let mut leaves_cycle = vec![false; len];
    for (pc, op) in body.code.iter().copied().enumerate() {
        for header in op_successors(body, pc) {
            if header > pc || header >= len {
                continue;
            }
            if regions[header] != regions[pc] {
                leaves_cycle[header] = true;
            } else if matches!(op, Op::Jump(_) | Op::IncrementInt(..)) {
                truncating[header] = true;
            }
        }
    }
    for header in 0..len {
        if !truncating[header] || leaves_cycle[header] {
            continue;
        }
        let written = &written[regions[header]];
        loops[header] = (0..registers)
            .all(|reg| body.scalar[reg] || !written[reg] || !(owning[header][reg] || borrows[reg]));
    }
    loops
}

/// What the analyses found in one body, for the E-7 report.
pub(super) fn region_sites(
    body: &Body,
    program: &Program,
    native: &[bool],
    stack: &[StackUse],
) -> super::RegionSites {
    let plan = region_plan(body, program);
    let regions = loop_regions(body);
    let constructions: Vec<_> = (0..body.code.len())
        .filter(|&pc| native[pc] && aggregate_construction(body.code[pc], program).is_some())
        .collect();
    let looped = |pc: usize| {
        plan.loops
            .iter()
            .enumerate()
            .any(|(header, region)| *region && regions[header] == regions[pc])
    };
    super::RegionSites {
        constructions: constructions.len(),
        return_regions: usize::from(plan.at_return && !constructions.is_empty()),
        loop_regions: plan.loops.iter().filter(|region| **region).count(),
        constructions_in_loop_regions: constructions.iter().filter(|pc| looped(**pc)).count(),
        stack_constructions: stack
            .iter()
            .filter(|lowered| matches!(lowered, StackUse::Construct { .. }))
            .count(),
    }
}

/// Candidate B's lowering of one instruction.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StackUse {
    None,
    /// The construction's scalar fields go to a stack slot; the register holds nothing.
    Construct {
        fields: u32,
    },
    Project {
        site: usize,
        field: u32,
        tag: i64,
    },
    Variant {
        matches: bool,
    },
    Release,
}

/// A construction qualifies when its fields are scalars and, within its own block, it is only
/// projected or tested until released, with nothing between that can leave compiled code.
pub(super) fn stack_plan(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarType>],
    native: &[bool],
    entries: &[bool],
    covered: &[bool],
) -> Vec<StackUse> {
    let len = body.code.len();
    let mut uses = vec![StackUse::None; len];
    let mut budget = STACK_SLOT_BUDGET;
    for site in 0..len {
        let Some(construction) = aggregate_construction(body.code[site], program) else {
            continue;
        };
        let dst = construction.dst;
        let fields = construction.start..construction.start + construction.fields;
        let bytes = construction.fields * 8;
        if !native[site]
            || covered[site]
            || uses[site] != StackUse::None
            || bytes > budget
            || fields.contains(&dst)
            || body.cells.contains(&dst)
            || (dst as usize) < body.params.len()
        {
            continue;
        }
        let tags = construction_tags(
            body,
            program,
            kinds,
            site,
            construction.start,
            construction.fields,
        );
        if tags.iter().any(|tag| i64::from(*tag) == SLOT_TREE_OBJECT) {
            continue;
        }
        let mut planned = Vec::new();
        let mut released = false;
        for pc in site + 1..len {
            if !native[pc]
                || covered[pc]
                || entries[pc]
                || uses[pc] != StackUse::None
                || !fallthrough_only(body, pc)
            {
                break;
            }
            let op = body.code[pc];
            let lowered = match op {
                Op::Release(reg) if reg == dst => {
                    released = true;
                    StackUse::Release
                }
                Op::Load(
                    target,
                    operand!(
                        Root::Local(source),
                        path,
                        OperandMode::Copy | OperandMode::Borrow
                    ),
                ) if source == dst && target != dst => {
                    let Some(field) = selected_field(program, path) else {
                        break;
                    };
                    let Some(&tag) = tags.get(field as usize) else {
                        break;
                    };
                    StackUse::Project {
                        site,
                        field,
                        tag: i64::from(tag),
                    }
                }
                Op::IsVariant(target, source, id, variant) if source == dst && target != dst => {
                    StackUse::Variant {
                        matches: construction.kind == PackedKind::Enum(id, variant),
                    }
                }
                _ if native_regs(op, program).contains(&dst) || !stays_compiled(op, kinds) => {
                    break;
                }
                _ => StackUse::None,
            };
            planned.push((pc, lowered));
            if released {
                break;
            }
        }
        if !released {
            continue;
        }
        budget -= bytes;
        uses[site] = StackUse::Construct {
            fields: construction.fields,
        };
        for (pc, lowered) in planned {
            uses[pc] = lowered;
        }
    }
    uses
}

/// Integer work that only traps, never falls back or calls out.
fn stays_compiled(op: Op, kinds: &[Option<ScalarType>]) -> bool {
    let int = |reg: Reg| kinds.get(reg as usize).copied().flatten() == Some(ScalarType::Int);
    match op {
        Op::Int(..) | Op::Bool(..) | Op::Unit(..) => true,
        Op::AddInt(dst, left, right)
        | Op::SubInt(dst, left, right)
        | Op::MulInt(dst, left, right)
        | Op::Eq(dst, left, right)
        | Op::Ne(dst, left, right)
        | Op::Lt(dst, left, right)
        | Op::Le(dst, left, right)
        | Op::Gt(dst, left, right)
        | Op::Ge(dst, left, right) => {
            int(left) && int(right) && kinds.get(dst as usize).copied().flatten().is_some()
        }
        Op::AddIntImm(dst, src, _) | Op::SubIntImm(dst, src, _) | Op::MulIntImm(dst, src, _) => {
            int(dst) && int(src)
        }
        _ => false,
    }
}
