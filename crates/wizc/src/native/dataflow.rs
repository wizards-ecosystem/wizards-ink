use super::*;

#[cfg(test)]
mod tests;

pub(super) fn op_successors(body: &Body, pc: usize) -> Vec<usize> {
    match body.code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) => Vec::new(),
        _ => vec![pc + 1],
    }
}

pub(super) fn reverse_postorder(body: &Body) -> Vec<usize> {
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

pub(super) struct Fixpoint<D> {
    /// `None` where pc 0 cannot reach.
    pub(super) before: Vec<Option<D>>,
    #[cfg(test)]
    pub(super) sweeps: usize,
}

/// Every outgoing state of an instruction is computed before any is joined,
/// so an instruction that is its own successor reads its own old state.
pub(super) fn forward<D: Clone>(
    body: &Body,
    entry: D,
    mut transfer: impl FnMut(usize, usize, &D) -> D,
    mut join: impl FnMut(usize, &mut D, &D) -> bool,
) -> Fixpoint<D> {
    let len = body.code.len();
    let mut fixpoint = Fixpoint {
        before: vec![None; len],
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
    fixpoint.before[0] = Some(entry);
    let mut pending = vec![false; len];
    pending[0] = true;
    let mut again = true;
    while again {
        again = false;
        #[cfg(test)]
        {
            fixpoint.sweeps += 1;
        }
        for (index, &pc) in order.iter().enumerate() {
            if !mem::replace(&mut pending[pc], false) {
                continue;
            }
            let input = fixpoint.before[pc]
                .as_ref()
                .expect("a pending instruction has an incoming state");
            let outgoing: Vec<_> = op_successors(body, pc)
                .into_iter()
                .filter(|successor| *successor < len)
                .map(|successor| (successor, transfer(pc, successor, input)))
                .collect();
            for (successor, state) in outgoing {
                let changed = match &mut fixpoint.before[successor] {
                    Some(current) => join(successor, current, &state),
                    slot @ None => {
                        *slot = Some(state);
                        true
                    }
                };
                if changed {
                    pending[successor] = true;
                    again |= position[successor] <= index;
                }
            }
        }
    }
    fixpoint
}
