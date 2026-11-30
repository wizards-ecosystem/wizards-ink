use crate::check::types::StructId;
use crate::vm::Program;
use crate::vm::code::{Body, Callee, Mode as OperandMode, Op, Reg, local_operand, local_place};

use super::ScalarType;
use super::eligibility::{fallthrough_only, selected_field};
use super::preparation::scalar_kind_at;

#[derive(Clone, Copy)]
pub(super) struct FusedStruct {
    pub(super) project: Reg,
    pub(super) construct: Reg,
    pub(super) local: Reg,
    pub(super) start: Reg,
    pub(super) count: u32,
    pub(super) id: StructId,
    pub(super) field: u32,
    /// A scalar copy between the store and the load, emitted after the fused operation.
    pub(super) shuffle: Option<usize>,
    /// The instruction after the projection it absorbs.
    pub(super) next: usize,
}

#[derive(Clone, Copy)]
pub(super) struct FusionRun<'body> {
    pub(super) body: &'body Body,
    pub(super) native: &'body [bool],
    pub(super) entries: &'body [bool],
}

pub(super) fn fused_struct_projects(
    run: FusionRun<'_>,
    program: &Program,
    kinds: &[Option<ScalarType>],
    covered: &mut [bool],
) -> (Vec<Option<FusedStruct>>, Vec<bool>) {
    let FusionRun {
        body,
        native,
        entries,
    } = run;
    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len() {
        if covered[pc] {
            continue;
        }
        let Op::Call(construct, Callee::Struct(id), start, count, 0) = body.code[pc] else {
            continue;
        };
        let store_pc = pc + 1;
        let Some(Op::Store(local_place!(local), local_operand!(stored, OperandMode::Move))) =
            body.code.get(store_pc).copied()
        else {
            continue;
        };
        if stored != construct {
            continue;
        }

        for middle in 0..=1 {
            let project_pc = pc + 2 + middle;
            let Some(Op::Load(project, local_operand!(source, path, OperandMode::Move))) =
                body.code.get(project_pc).copied()
            else {
                continue;
            };
            let Some(field) = selected_field(program, path) else {
                continue;
            };
            let release_pc = project_pc + 1;
            if source != local
                || field >= count
                || body.code.get(release_pc) != Some(&Op::Release(local))
                || [construct, local].contains(&project)
                || (pc..=release_pc).any(|pc| !native[pc] || covered[pc])
                || (store_pc..=release_pc).any(|pc| entries[pc] || !fallthrough_only(body, pc))
                || (middle == 1 && !scalar_shuffle(body, program, kinds, pc + 2, [local, project]))
            {
                continue;
            }
            fused[pc] = Some(FusedStruct {
                project,
                construct,
                local,
                start,
                count,
                id,
                field,
                shuffle: (middle == 1).then_some(pc + 2),
                next: release_pc + 1,
            });
            covered[pc..=release_pc].fill(true);
            skipped[store_pc..=release_pc].fill(true);
            break;
        }
    }
    (fused, skipped)
}

fn scalar_shuffle(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarType>],
    pc: usize,
    forbidden: [Reg; 2],
) -> bool {
    let (Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
    | Op::Load(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
    | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Copy | OperandMode::Move))) =
        body.code[pc]
    else {
        return false;
    };
    !forbidden.contains(&dst)
        && !forbidden.contains(&src)
        && !body.cells.contains(&dst)
        && !body.cells.contains(&src)
        && scalar_kind_at(body, program, kinds, pc, src).is_some()
}
