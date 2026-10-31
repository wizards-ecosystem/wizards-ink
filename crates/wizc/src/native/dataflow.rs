use std::mem;

use crate::vm::Program;
use crate::vm::code::{Body, CaptureSrc, Mode as OperandMode, Op, Operand, Place, Reg, Root};

#[cfg(test)]
pub(super) mod tests;

/// No wildcard arm, so a new opcode must say where control goes.
pub(super) fn op_successors(body: &Body, pc: usize) -> Vec<usize> {
    match body.code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => Vec::new(),
        Op::Int(..)
        | Op::Float(..)
        | Op::Number(..)
        | Op::Bool(..)
        | Op::Str(..)
        | Op::Unit(..)
        | Op::Assign(..)
        | Op::Release(..)
        | Op::FnRef(..)
        | Op::BuiltinRef(..)
        | Op::StructCtorRef(..)
        | Op::VariantRef(..)
        | Op::ConstRef(..)
        | Op::Load(..)
        | Op::Store(..)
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
        | Op::Numeric(..)
        | Op::NegFloat(..)
        | Op::NumericUnary(..)
        | Op::Not(..)
        | Op::Eq(..)
        | Op::Ne(..)
        | Op::Lt(..)
        | Op::Le(..)
        | Op::Gt(..)
        | Op::Ge(..)
        | Op::Cleanup(..)
        | Op::List(..)
        | Op::Tuple(..)
        | Op::Set(..)
        | Op::Deque(..)
        | Op::MapLit(..)
        | Op::Closure(..)
        | Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..)
        | Op::CheckPlace(..)
        | Op::Decompose(..)
        | Op::Call(..)
        | Op::CallDefault(..)
        | Op::Concat(..)
        | Op::Format(..)
        | Op::IsVariant(..)
        | Op::Some(..)
        | Op::None(..)
        | Op::IterLen(..)
        | Op::IterAdvance(..)
        | Op::IterElem(..)
        | Op::Spawn(..)
        | Op::ScopeEnter
        | Op::ScopeExit => vec![pc + 1],
    }
}

fn local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

fn each_kill(op: Op, program: &Program, mut kill: impl FnMut(Reg)) {
    match op {
        Op::Decompose(
            dst,
            Operand {
                place: Place { root, .. },
                ..
            },
            _,
        ) => {
            if let Some(reg) = local(root) {
                kill(reg);
            }
            kill(dst);
        }
        Op::Load(
            dst,
            Operand {
                place: Place { root, path },
                mode,
            },
        ) if path != 0 => {
            if mode == OperandMode::Move
                && let Some(reg) = local(root)
            {
                kill(reg);
            }
            kill(dst);
        }
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Number(dst, _)
        | Op::Bool(dst, _)
        | Op::Str(dst, _)
        | Op::Unit(dst)
        | Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::FnRef(dst, _)
        | Op::BuiltinRef(dst, _)
        | Op::StructCtorRef(dst, _)
        | Op::VariantRef(dst, _, _)
        | Op::ConstRef(dst, _)
        | Op::Load(
            dst,
            Operand {
                place: Place { root: _, path: 0 },
                mode: OperandMode::Copy | OperandMode::Borrow,
            },
        )
        | Op::AddInt(dst, _, _)
        | Op::SubInt(dst, _, _)
        | Op::MulInt(dst, _, _)
        | Op::DivInt(dst, _, _)
        | Op::RemInt(dst, _, _)
        | Op::AddIntImm(dst, _, _)
        | Op::SubIntImm(dst, _, _)
        | Op::MulIntImm(dst, _, _)
        | Op::DivIntImm(dst, _, _)
        | Op::RemIntImm(dst, _, _)
        | Op::NegInt(dst, _)
        | Op::AddFloat(dst, _, _)
        | Op::SubFloat(dst, _, _)
        | Op::MulFloat(dst, _, _)
        | Op::DivFloat(dst, _, _)
        | Op::RemFloat(dst, _, _)
        | Op::Numeric(dst, _, _, _)
        | Op::NegFloat(dst, _)
        | Op::NumericUnary(dst, _, _)
        | Op::Not(dst, _)
        | Op::Eq(dst, _, _)
        | Op::Ne(dst, _, _)
        | Op::Lt(dst, _, _)
        | Op::Le(dst, _, _)
        | Op::Gt(dst, _, _)
        | Op::Ge(dst, _, _)
        | Op::IncrementInt(dst, _)
        | Op::Set(dst)
        | Op::Deque(dst)
        | Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: _,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::CallDefault(dst, _)
        | Op::Format(dst, _, _)
        | Op::IsVariant(dst, _, _, _)
        | Op::Some(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::None(dst)
        | Op::IterLen(dst, _)
        | Op::IterAdvance(dst, _)
        | Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
            _,
        ) => kill(dst),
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
        | Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: _,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::Some(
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
        | Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
            _,
        )
        | Op::Spawn(dst, src) => {
            kill(dst);
            kill(src);
        }
        Op::Release(reg) | Op::Return(reg) | Op::Panic(reg) => kill(reg),
        Op::Load(
            dst,
            Operand {
                place: Place { root, path: 0 },
                mode: OperandMode::Move,
            },
        ) => {
            kill(dst);
            if let Some(reg) = local(root) {
                kill(reg);
            }
        }
        Op::Store(
            Place { root, path: 0 },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::WritePath(
            Place { root, path: _ },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            if let Some(reg) = local(root) {
                kill(reg);
            }
        }
        Op::Store(
            Place { root, path: 0 },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::WritePath(
            Place { root, path: _ },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::TupleWrite(root, _, src, _, _) => {
            kill(src);
            if let Some(reg) = local(root) {
                kill(reg);
            }
        }
        Op::Cleanup(reg, plan) => {
            kill(reg);
            for drop in &program.cleanups[plan as usize].entries {
                kill(drop.slot);
            }
        }
        Op::List(dst, start, count)
        | Op::Tuple(dst, start, count)
        | Op::Concat(dst, start, count) => {
            kill(dst);
            for reg in start..start + count {
                kill(reg);
            }
        }
        Op::MapLit(dst, start, pairs, _) => {
            kill(dst);
            for reg in start..start + pairs * 2 {
                kill(reg);
            }
        }
        Op::Closure(dst, _, captures) => {
            kill(dst);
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
                    kill(reg);
                }
            }
        }
        Op::Call(dst, _, start, count, writebacks) => {
            kill(dst);
            for reg in start..start + count {
                kill(reg);
            }
            for writeback in &program.writebacks[writebacks as usize] {
                if let Some(reg) = local(writeback.source.place.root) {
                    kill(reg);
                }
            }
        }
        Op::Jump(_)
        | Op::JumpIfFalse(_, _)
        | Op::JumpIfTrue(_, _)
        | Op::JumpIfIntGe(_, _, _)
        | Op::CheckPlace(_, _)
        | Op::ScopeEnter
        | Op::ScopeExit
        | Op::Unreachable => {}
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::WritePath(..)
        | Op::ReadPath(..)
        | Op::Some(..)
        | Op::IterElem(..) => unreachable!("verified operand domain"),
    }
}

/// Every register whose value the instruction may change: destinations,
/// writeback roots, place roots, consumed sources and cleanup slots. The VM
/// only reads `Spawn`'s thunk and `Concat`'s window; they are killed anyway.
pub(super) fn kills(op: Op, program: &Program) -> Vec<Reg> {
    let mut killed = Vec::new();
    each_kill(op, program, |reg| killed.push(reg));
    killed
}

fn writes(op: Op, program: &Program, reg: Reg) -> bool {
    let mut hit = false;
    each_kill(op, program, |killed| hit |= killed == reg);
    hit
}

fn reaches_without(body: &Body, from: usize, target: usize, blocks: &dyn Fn(Op) -> bool) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc == target {
            return true;
        }
        if pc >= body.code.len() || mem::replace(&mut seen[pc], true) {
            continue;
        }
        if blocks(body.code[pc]) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn reaching(body: &Body, before: usize, blocks: &dyn Fn(Op) -> bool) -> Vec<(usize, Op)> {
    body.code
        .iter()
        .copied()
        .enumerate()
        .filter(|(at, op)| {
            blocks(*op)
                && op_successors(body, *at)
                    .into_iter()
                    .any(|successor| reaches_without(body, successor, before, blocks))
        })
        .collect()
}

pub(super) fn entry_reaches_without_write(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> bool {
    reaches_without(body, 0, before, &|op| writes(op, program, reg))
}

/// Every write of `reg`, producer or not, with a path to `before` that
/// writes it no further.
pub(super) fn reaching_writes(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> Vec<(usize, Op)> {
    reaching(body, before, &|op| writes(op, program, reg))
}

/// The one write reaching `before`, and only when it produces `reg`: the
/// producer of the live value, which a consumed register no longer has.
pub(super) fn unique_reaching_assignment(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> Option<(usize, Op)> {
    if entry_reaches_without_write(body, program, before, reg) {
        return None;
    }
    let writes = reaching_writes(body, program, before, reg);
    let [(at, op)] = writes.as_slice() else {
        return None;
    };
    (op.assigned_reg() == Some(reg)).then_some((*at, *op))
}

fn reverse_postorder(body: &Body) -> Vec<usize> {
    let len = body.code.len();
    let mut order = Vec::with_capacity(len);
    if len == 0 {
        return order;
    }
    let mut seen = vec![false; len];
    seen[0] = true;
    let mut stack = vec![(0, op_successors(body, 0).into_iter())];
    while let Some((pc, successors)) = stack.last_mut() {
        let Some(next) = successors.next() else {
            order.push(*pc);
            stack.pop();
            continue;
        };
        if next < len && !seen[next] {
            seen[next] = true;
            stack.push((next, op_successors(body, next).into_iter()));
        }
    }
    order.reverse();
    order
}

/// Whether each instruction starts a block: pc 0, every jump target, and
/// every instruction after one that does more than fall through.
fn leaders(body: &Body) -> Vec<bool> {
    let len = body.code.len();
    let mut leader = vec![false; len];
    if let Some(first) = leader.first_mut() {
        *first = true;
    }
    for pc in 0..len {
        let successors = op_successors(body, pc);
        if successors != [pc + 1] {
            for successor in successors.into_iter().chain([pc + 1]) {
                if let Some(slot) = leader.get_mut(successor) {
                    *slot = true;
                }
            }
        }
    }
    leader
}

/// States are kept at block entries only; inside a block each state is the
/// transfer of the one before it, which `replay` recomputes.
pub(super) struct Fixpoint<D> {
    pub(super) leader: Vec<bool>,
    /// The state before each block's first instruction, `None` inside a block
    /// and where pc 0 cannot reach.
    pub(super) entries: Vec<Option<D>>,
    #[cfg(test)]
    pub(super) sweeps: usize,
}

impl<D: Clone> Fixpoint<D> {
    /// Visits every instruction pc 0 reaches, in order, with the state before it.
    pub(super) fn replay(
        &self,
        mut transfer: impl FnMut(usize, usize, &D) -> D,
        mut visit: impl FnMut(usize, &D),
    ) {
        for (start, entry) in self.entries.iter().enumerate() {
            let Some(entry) = entry else {
                continue;
            };
            let mut state = entry.clone();
            let mut pc = start;
            loop {
                visit(pc, &state);
                if self.leader.get(pc + 1) != Some(&false) {
                    break;
                }
                state = transfer(pc, pc + 1, &state);
                pc += 1;
            }
        }
    }

    /// The state before every instruction; `None` where pc 0 cannot reach.
    pub(super) fn states(&self, transfer: impl FnMut(usize, usize, &D) -> D) -> Vec<Option<D>> {
        let mut states = vec![None; self.entries.len()];
        self.replay(transfer, |pc, state| states[pc] = Some(state.clone()));
        states
    }
}

/// Every outgoing state of a block is computed before any is joined, so a
/// block that is its own successor reads its own old state. `join` learns
/// whether its edge is retreating: its target does not come after its source
/// in reverse postorder. Every cycle has such an edge.
pub(super) fn forward<D: Clone + PartialEq>(
    body: &Body,
    entry: D,
    mut transfer: impl FnMut(usize, usize, &D) -> D,
    mut join: impl FnMut(usize, bool, &mut D, &D) -> bool,
) -> Fixpoint<D> {
    let len = body.code.len();
    let mut fixpoint = Fixpoint {
        leader: leaders(body),
        entries: vec![None; len],
        #[cfg(test)]
        sweeps: 0,
    };
    if len == 0 {
        return fixpoint;
    }
    let order = reverse_postorder(body);
    let mut position = vec![usize::MAX; len];
    for (index, &pc) in order.iter().enumerate() {
        position[pc] = index;
    }
    fixpoint.entries[0] = Some(entry);
    let mut pending = vec![false; len];
    pending[0] = true;
    let mut again = true;
    while again {
        again = false;
        #[cfg(test)]
        {
            fixpoint.sweeps += 1;
        }
        for &start in &order {
            if !mem::replace(&mut pending[start], false) {
                continue;
            }
            let mut state = fixpoint.entries[start]
                .clone()
                .expect("a pending block has an entry state");
            let mut last = start;
            while fixpoint.leader.get(last + 1) == Some(&false) {
                state = transfer(last, last + 1, &state);
                last += 1;
            }
            let outgoing: Vec<_> = op_successors(body, last)
                .into_iter()
                .filter(|successor| *successor < len)
                .map(|successor| (successor, transfer(last, successor, &state)))
                .collect();
            for (successor, out) in outgoing {
                let retreating = position[successor] <= position[last];
                let changed = match &mut fixpoint.entries[successor] {
                    Some(current) => {
                        #[cfg(debug_assertions)]
                        let before = current.clone();
                        let changed = join(successor, retreating, current, &out);
                        #[cfg(debug_assertions)]
                        assert!(
                            changed == (*current != before),
                            "native join reports its actual change"
                        );
                        changed
                    }
                    slot @ None => {
                        *slot = Some(out);
                        true
                    }
                };
                if changed {
                    pending[successor] = true;
                    again |= retreating;
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    assert!(
        super::invariants::dataflow(body, &fixpoint.leader, &fixpoint.entries),
        "native dataflow block coverage"
    );
    fixpoint
}
