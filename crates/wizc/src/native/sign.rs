use super::dataflow::{forward, kills};
use super::*;

#[cfg(test)]
mod tests;

pub(super) const UNKNOWN: u64 = u64::MAX;
const LARGEST: u64 = i64::MAX as u64;
const RISES_BEFORE_WIDENING: u32 = 3;

/// Per instruction and register: `UNKNOWN`, or `h <= i64::MAX` meaning the
/// register holds an `Int` in `0..=h` whenever the instruction is reached
/// without an earlier trap.
pub(super) struct SignFacts {
    before: Vec<Option<Vec<u64>>>,
    #[cfg(test)]
    pub(super) sweeps: usize,
}

impl SignFacts {
    pub(super) fn analyze(body: &Body, program: &Program) -> Self {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("native.proof.sign");
        let mut rises = HashMap::new();
        let fixpoint = forward(
            body,
            vec![UNKNOWN; body.registers as usize],
            |pc, _, input| transfer(body, program, pc, input),
            |pc, current, incoming| join(&mut rises, pc, current, incoming),
        );
        Self {
            before: fixpoint.before,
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

    fn bound(&self, pc: usize, reg: Reg) -> Option<u64> {
        Some(self.before.get(pc)?.as_ref()?[reg as usize])
    }
}

fn saturated(bound: Option<u64>) -> u64 {
    bound.map_or(LARGEST, |bound| bound.min(LARGEST))
}

fn transfer(body: &Body, program: &Program, pc: usize, input: &[u64]) -> Vec<u64> {
    let mut state = input.to_vec();
    let bounded = |reg: Reg| Some(input[reg as usize]).filter(|bound| *bound != UNKNOWN);
    let op = body.code[pc];
    match op {
        Op::Int(dst, value) => state[dst as usize] = u64::try_from(value).unwrap_or(UNKNOWN),
        Op::Dup(dst, src)
        | Op::Load(dst, Root::Local(src))
        | Op::Borrow(dst, Root::Local(src))
        | Op::Store(Root::Local(dst), src) => state[dst as usize] = input[src as usize],
        Op::Move(dst, src)
        | Op::TakeLoad(dst, Root::Local(src))
        | Op::TakeStore(Root::Local(dst), src) => {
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

fn join(
    rises: &mut HashMap<(usize, Reg), u32>,
    pc: usize,
    current: &mut [u64],
    incoming: &[u64],
) -> bool {
    let mut changed = false;
    for (reg, (current, incoming)) in current.iter_mut().zip(incoming).enumerate() {
        if *incoming <= *current {
            continue;
        }
        *current = if *incoming == UNKNOWN {
            UNKNOWN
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
