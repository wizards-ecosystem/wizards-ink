use std::collections::HashMap;

use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, Operand, Place, Reg, Root};

use super::dataflow::{forward, kills};

const UNKNOWN: u64 = u64::MAX;
const LARGEST: u64 = i64::MAX as u64;
const RISES_BEFORE_WIDENING: u32 = 3;

/// Per instruction and register: `UNKNOWN`, or `h <= i64::MAX` meaning the
/// register holds an `Int` in `0..=h` whenever the instruction is reached
/// without an earlier trap. Kept as the state at each block entry plus the
/// bounds each instruction inside a block changes.
pub(super) struct SignFacts {
    leader: Vec<bool>,
    entries: Vec<Option<Vec<u64>>>,
    changes: Vec<Vec<(Reg, u64)>>,
    #[cfg(test)]
    pub(super) sweeps: usize,
}

impl SignFacts {
    pub(super) fn analyze(body: &Body, program: &Program) -> Self {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("native.proof.sign");
        let step = |pc: usize, _: usize, input: &Vec<u64>| transfer(body, program, pc, input);
        let mut rises = HashMap::new();
        let fixpoint = forward(
            body,
            vec![UNKNOWN; body.registers as usize],
            step,
            |pc, retreating, current, incoming| join(&mut rises, pc, retreating, current, incoming),
        );
        let mut changes = vec![Vec::new(); body.code.len()];
        fixpoint.replay(
            |pc, successor, input| {
                let output = step(pc, successor, input);
                changes[pc] = input
                    .iter()
                    .zip(&output)
                    .enumerate()
                    .filter(|(_, (before, after))| before != after)
                    .map(|(reg, (_, after))| (reg as Reg, *after))
                    .collect();
                output
            },
            |_, _| {},
        );
        Self {
            leader: fixpoint.leader,
            entries: fixpoint.entries,
            changes,
            #[cfg(test)]
            sweeps: fixpoint.sweeps,
        }
    }

    pub(super) fn nonnegative_at(&self, pc: usize, reg: Reg) -> bool {
        self.bound(pc, reg).is_some_and(|bound| bound != UNKNOWN)
    }

    /// `None` at `i64::MAX`, where a consumer's dynamic check costs no more
    /// than the bound would.
    pub(super) fn upper_bound_at(&self, pc: usize, reg: Reg) -> Option<u64> {
        self.bound(pc, reg).filter(|bound| *bound < LARGEST)
    }

    /// `None` where pc 0 cannot reach: such a block has no entry state and no
    /// recorded changes.
    fn bound(&self, pc: usize, reg: Reg) -> Option<u64> {
        let mut at = pc;
        while !*self.leader.get(at)? {
            at -= 1;
            if let Some(&(_, bound)) = self.changes[at].iter().find(|(changed, _)| *changed == reg)
            {
                return Some(bound);
            }
        }
        Some(self.entries[at].as_ref()?[reg as usize])
    }
}

/// Per `JumpIfIntGe(index, limit, _)` site: whether its fall-through edge was
/// taken with neither register written since, so `index < limit <= i64::MAX`.
pub(super) struct RangeGuards {
    sites: Vec<(usize, Reg, Reg)>,
    before: Vec<Option<Vec<bool>>>,
    #[cfg(test)]
    pub(super) sweeps: usize,
}

impl RangeGuards {
    pub(super) fn analyze(body: &Body, program: &Program) -> Self {
        let sites: Vec<_> = body
            .code
            .iter()
            .enumerate()
            .filter_map(|(pc, op)| match *op {
                Op::JumpIfIntGe(index, limit, _) => Some((pc, index, limit)),
                _ => None,
            })
            .collect();
        let step = |pc: usize, successor: usize, input: &Vec<bool>| {
            let mut state = input.clone();
            let op = body.code[pc];
            let killed = kills(op, program);
            for (site, (_, index, limit)) in sites.iter().enumerate() {
                if killed.contains(index) || killed.contains(limit) {
                    state[site] = false;
                }
            }
            if let Op::JumpIfIntGe(index, limit, target) = op {
                let site = sites
                    .iter()
                    .position(|(at, _, _)| *at == pc)
                    .expect("every range guard is a site");
                state[site] = successor == pc + 1
                    && target as usize != pc + 1
                    && !body.cells.contains(&index)
                    && !body.cells.contains(&limit);
            }
            state
        };
        let fixpoint = forward(
            body,
            vec![false; sites.len()],
            step,
            |_, _, current, incoming| {
                let mut changed = false;
                for (current, incoming) in current.iter_mut().zip(incoming) {
                    if *current && !*incoming {
                        *current = false;
                        changed = true;
                    }
                }
                changed
            },
        );
        let before = fixpoint.states(step);
        Self {
            sites,
            before,
            #[cfg(test)]
            sweeps: fixpoint.sweeps,
        }
    }

    /// Whether `reg + 1` fits before the instruction at `pc`.
    pub(super) fn step_fits(&self, pc: usize, reg: Reg) -> bool {
        let Some(Some(state)) = self.before.get(pc) else {
            return false;
        };
        self.sites
            .iter()
            .zip(state)
            .any(|((_, index, _), holds)| *holds && *index == reg)
    }
}

fn transfer(body: &Body, program: &Program, pc: usize, input: &[u64]) -> Vec<u64> {
    let mut state = input.to_vec();
    let bounded = |reg: Reg| Some(input[reg as usize]).filter(|bound| *bound != UNKNOWN);
    let op = body.code[pc];
    match op {
        Op::Int(dst, value) => state[dst as usize] = u64::try_from(value).unwrap_or(UNKNOWN),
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
        )
        | Op::Store(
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
        ) => state[dst as usize] = input[src as usize],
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
        )
        | Op::Store(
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
            state[dst as usize] = input[src as usize];
            state[src as usize] = UNKNOWN;
        }
        Op::AddInt(dst, a, b) => {
            state[dst as usize] = bounded(a)
                .zip(bounded(b))
                .map_or(UNKNOWN, |(a, b)| saturated(a.checked_add(b)));
        }
        Op::MulInt(dst, a, b) => {
            state[dst as usize] = bounded(a)
                .zip(bounded(b))
                .map_or(UNKNOWN, |(a, b)| saturated(a.checked_mul(b)));
        }
        Op::AddIntImm(dst, src, immediate) if immediate >= 0 => {
            state[dst as usize] = bounded(src).map_or(UNKNOWN, |bound| {
                saturated(bound.checked_add(immediate as u64))
            });
        }
        Op::MulIntImm(dst, src, immediate) if immediate >= 0 => {
            state[dst as usize] = bounded(src).map_or(UNKNOWN, |bound| {
                saturated(bound.checked_mul(immediate as u64))
            });
        }
        Op::SubIntImm(dst, src, immediate) if immediate <= 0 => {
            state[dst as usize] = bounded(src).map_or(UNKNOWN, |bound| {
                saturated(bound.checked_add(immediate.unsigned_abs()))
            });
        }
        Op::RemIntImm(dst, src, divisor) if divisor > 0 => {
            state[dst as usize] = bounded(src).map_or(UNKNOWN, |_| divisor as u64 - 1);
        }
        Op::IncrementInt(reg, _) => {
            state[reg as usize] =
                bounded(reg).map_or(UNKNOWN, |bound| saturated(bound.checked_add(1)));
        }
        op => {
            for reg in kills(op, program) {
                state[reg as usize] = UNKNOWN;
            }
        }
    }
    for &cell in &body.cells {
        state[cell as usize] = UNKNOWN;
    }
    state
}

/// Only rises over a retreating edge count toward widening, so a merge of
/// forward edges keeps its larger bound.
fn join(
    rises: &mut HashMap<(usize, Reg), u32>,
    pc: usize,
    retreating: bool,
    current: &mut [u64],
    incoming: &[u64],
) -> bool {
    let mut changed = false;
    for (reg, (current, incoming)) in current.iter_mut().zip(incoming).enumerate() {
        if *incoming <= *current {
            continue;
        }
        *current = if *incoming == UNKNOWN || !retreating {
            *incoming
        } else {
            let rises = rises.entry((pc, reg as Reg)).or_insert(0);
            *rises += 1;
            if *rises >= RISES_BEFORE_WIDENING {
                LARGEST
            } else {
                *incoming
            }
        };
        changed = true;
    }
    changed
}

fn saturated(bound: Option<u64>) -> u64 {
    bound.map_or(LARGEST, |bound| bound.min(LARGEST))
}

#[cfg(test)]
mod tests;
