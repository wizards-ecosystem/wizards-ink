use crate::vm::code::Body;

use super::{op_successors, reverse_postorder};

/// Visits every instruction in pc order each round, with `forward`'s test for a retreating edge.
pub(in crate::native) fn round_robin<D: Clone>(
    body: &Body,
    entry: D,
    mut transfer: impl FnMut(usize, usize, &D) -> D,
    mut join: impl FnMut(usize, bool, &mut D, &D) -> bool,
) -> Vec<Option<D>> {
    let len = body.code.len();
    let mut position = vec![usize::MAX; len];
    for (index, pc) in reverse_postorder(body).into_iter().enumerate() {
        position[pc] = index;
    }
    let mut before = vec![None; len];
    before[0] = Some(entry);
    loop {
        let mut changed = false;
        for pc in 0..len {
            let Some(input) = before[pc].clone() else {
                continue;
            };
            for successor in op_successors(body, pc) {
                if successor >= len {
                    continue;
                }
                let state = transfer(pc, successor, &input);
                let retreating = position[successor] <= position[pc];
                changed |= match &mut before[successor] {
                    Some(current) => join(successor, retreating, current, &state),
                    slot @ None => {
                        *slot = Some(state);
                        true
                    }
                };
            }
        }
        if !changed {
            return before;
        }
    }
}
