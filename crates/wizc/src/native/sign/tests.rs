use crate::check::types::FnId;
use crate::native::dataflow::tests::round_robin;
use crate::native::tests::program;
use crate::native::{NativeOutcome, NativeProgram, NativeTrap, NativeTrapKind, NativeValue};
use crate::span::Span;
use crate::vm::code::{
    BodyId, Callee, CleanupDrop, CleanupPlan, Mode as OperandMode, Operand, Place, PlanKind, Proj,
    ScalarType, Writeback,
};

use super::*;

fn scalar_results(code: &[Op]) -> Vec<Option<ScalarType>> {
    code.iter()
        .map(|op| match op {
            Op::Int(..)
            | Op::Assign(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Move,
                    ..
                },
            )
            | Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    ..
                },
            )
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
            | Op::IncrementInt(..)
            | Op::Call(..) => Some(ScalarType::Int),
            Op::Bool(..)
            | Op::Not(..)
            | Op::Eq(..)
            | Op::Ne(..)
            | Op::Lt(..)
            | Op::Le(..)
            | Op::Gt(..)
            | Op::Ge(..) => Some(ScalarType::Bool),
            _ => None,
        })
        .collect()
}

/// A body over the integer subset: `params` leading registers are incoming,
/// `bools` hold `Bool`, every other register holds `Int`.
fn integer_program(code: Vec<Op>, registers: u32, params: u32, bools: &[Reg]) -> Program {
    let mut program = program(code, registers);
    let body = &mut program.bodies[0];
    body.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::None
        };
        params as usize
    ];
    for &reg in bools {
        body.scalar_types[reg as usize] = Some(ScalarType::Bool);
    }
    body.scalar_results = scalar_results(&body.code);
    program.writebacks = vec![Vec::new()];
    program.paths = vec![Vec::new()];
    program
}

fn writeback(root: Reg, path: u32) -> Vec<Writeback> {
    vec![Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::None,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(root),
                path,
            },
            mode: crate::vm::code::Mode::Move,
        },
        span: Span::new(0, 0),
        return_plan: 0,
    }]
}

fn facts(program: &Program) -> SignFacts {
    SignFacts::analyze(&program.bodies[0], program)
}

/// The example from the loop review: `r0` an incoming `Bool`, `r1` x, `r2` y.
fn loop_review() -> Program {
    integer_program(
        vec![
            Op::Int(1, 0),
            Op::Int(2, 1),
            Op::Int(4, 0),
            Op::Int(5, 2),
            Op::JumpIfIntGe(4, 5, 13),
            Op::JumpIfFalse(0, 8),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Jump(9),
            Op::AddIntImm(2, 1, 1),
            Op::RemIntImm(3, 1, 8),
            Op::Not(0, 0),
            Op::AddIntImm(4, 4, 1),
            Op::Jump(4),
            Op::Return(3),
        ],
        6,
        1,
        &[0],
    )
}

#[test]
fn the_loop_review_example_proves_the_remainder_source() {
    let program = loop_review();
    let facts = facts(&program);
    assert!(facts.nonnegative_at(9, 1));
    assert!(facts.nonnegative_at(9, 2));
    assert_eq!(facts.upper_bound_at(10, 3), Some(7));
    assert!(!facts.nonnegative_at(9, 0));
    assert!(facts.sweeps <= 8, "{} sweeps", facts.sweeps);
}

#[test]
fn a_negative_literal_on_the_other_branch_is_refused() {
    let mut program = loop_review();
    program.bodies[0].code[8] = Op::Int(2, -1);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(9, 1));
    assert!(!facts.nonnegative_at(9, 2));
    assert!(facts.nonnegative_at(9, 4));
}

#[test]
fn an_uninitialized_incoming_parameter_is_refused() {
    let mut program = loop_review();
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        3
    ];
    program.bodies[0].code[1] = Op::Int(3, 0);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(9, 1));
    assert!(!facts.nonnegative_at(6, 2));
}

#[test]
fn growing_loops_widen_to_the_sign_alone() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 100),
            Op::JumpIfIntGe(0, 1, 5),
            Op::AddIntImm(0, 0, 1),
            Op::Jump(2),
            Op::Return(0),
        ],
        2,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(facts.nonnegative_at(3, 0));
    assert_eq!(facts.upper_bound_at(3, 0), None);
    assert!(facts.nonnegative_at(5, 0));
    assert!(facts.sweeps <= 6, "{} sweeps", facts.sweeps);
}

#[test]
fn remainder_loops_keep_a_finite_bound() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(2, 0),
            Op::Int(3, 3),
            Op::JumpIfIntGe(2, 3, 7),
            Op::RemIntImm(0, 0, 8),
            Op::AddIntImm(0, 0, 1),
            Op::IncrementInt(2, 3),
            Op::Return(0),
        ],
        4,
        0,
        &[],
    );
    let facts = facts(&program);
    assert_eq!(facts.upper_bound_at(5, 0), Some(7));
    assert_eq!(facts.upper_bound_at(4, 0), Some(8));
    assert_eq!(facts.upper_bound_at(7, 0), Some(8));
    assert!(facts.nonnegative_at(4, 2));
    assert_eq!(facts.upper_bound_at(4, 2), None);
}

#[test]
fn every_copy_form_carries_the_bound_and_a_parameter_carries_none() {
    const DEPTH: u32 = 2_048;
    let mut code = vec![Op::Int(0, 5)];
    for reg in 1..=DEPTH {
        code.push(match reg % 7 {
            0 => Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            1 => Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            2 => Op::Load(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            3 => Op::Load(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            4 => Op::Load(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            5 => Op::Store(
                Place {
                    root: Root::Local(reg),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            _ => Op::Store(
                Place {
                    root: Root::Local(reg),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
        });
    }
    let before = code.len();
    code.push(Op::Return(DEPTH));
    let program = integer_program(code, DEPTH + 1, 0, &[]);
    let chain = facts(&program);
    assert!(chain.nonnegative_at(before, DEPTH));
    assert_eq!(chain.upper_bound_at(before, DEPTH), Some(5));
    assert_eq!(chain.sweeps, 1);

    let mut code = vec![Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    )];
    for reg in 2..=DEPTH {
        code.push(if reg % 2 == 0 {
            Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            )
        } else {
            Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            )
        });
    }
    let before = code.len();
    code.push(Op::Return(DEPTH));
    let program = integer_program(code, DEPTH + 1, 1, &[]);
    let borrowed = facts(&program);
    assert!(!borrowed.nonnegative_at(before, DEPTH));
    assert_eq!(borrowed.upper_bound_at(before, DEPTH), None);
}

#[test]
fn a_join_takes_the_larger_bound_and_loses_it_to_any_unknown_predecessor() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 2),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Bool(3, true),
            Op::JumpIfTrue(3, 6),
            Op::AddIntImm(2, 1, 1),
            Op::Jump(7),
            Op::MulIntImm(2, 1, 2),
            Op::Return(2),
        ],
        4,
        0,
        &[3],
    );
    let before = facts(&program);
    assert!(before.nonnegative_at(7, 2));
    assert_eq!(before.upper_bound_at(7, 2), Some(4));
    program.bodies[0].code[6] = Op::Float(2, 4.0);
    let after = facts(&program);
    assert!(!after.nonnegative_at(7, 2));
    assert_eq!(after.upper_bound_at(7, 2), None);
}

/// Four arms set `r3` and meet at pc 10, arriving in reverse postorder with
/// 1, 2, 3 and 4.
fn four_arm_merge() -> Program {
    integer_program(
        vec![
            Op::JumpIfTrue(0, 3),
            Op::Int(3, 4),
            Op::Jump(10),
            Op::JumpIfTrue(1, 6),
            Op::Int(3, 3),
            Op::Jump(10),
            Op::JumpIfTrue(2, 9),
            Op::Int(3, 2),
            Op::Jump(10),
            Op::Int(3, 1),
            Op::Return(3),
        ],
        4,
        3,
        &[0, 1, 2],
    )
}

#[test]
fn a_loop_free_merge_keeps_its_largest_bound() {
    let facts = facts(&four_arm_merge());
    assert_eq!(facts.upper_bound_at(10, 3), Some(4));
    assert_eq!(facts.sweeps, 1);
}

#[test]
fn call_writebacks_kill_the_written_local() {
    let call = |writebacks| {
        let mut program = integer_program(
            vec![
                Op::Int(0, 5),
                Op::Int(1, 5),
                Op::Call(2, Callee::Fn(FnId(0)), 3, 0, writebacks),
                Op::RemIntImm(3, 0, 8),
                Op::Return(3),
            ],
            4,
            0,
            &[],
        );
        program.paths.push(vec![Proj::Field(0)]);
        program.writebacks.push(writeback(0, 0));
        program.writebacks.push(writeback(0, 1));
        facts(&program)
    };
    let untouched = call(0);
    assert_eq!(untouched.upper_bound_at(3, 0), Some(5));
    assert!(!untouched.nonnegative_at(3, 2));
    let whole = call(1);
    assert!(!whole.nonnegative_at(3, 0));
    assert_eq!(whole.upper_bound_at(3, 1), Some(5));
    let through_a_path = call(2);
    assert!(!through_a_path.nonnegative_at(3, 0));
}

#[test]
fn call_arguments_are_consumed() {
    let program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Int(1, 5),
            Op::Call(2, Callee::Fn(FnId(0)), 0, 1, 0),
            Op::Return(1),
        ],
        3,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(3, 0));
    assert_eq!(facts.upper_bound_at(3, 1), Some(5));
}

#[test]
fn tuple_writes_kill_places_and_whole_moves_preserve_scalar_facts() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Int(1, 5),
            Op::TupleWrite(
                Root::Local(0),
                0,
                1,
                0,
                crate::vm::code::OwnershipClass::Counted,
            ),
            Op::Int(2, 5),
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Int(4, 5),
            Op::WritePath(
                Place {
                    root: Root::Local(4),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
        5,
        0,
        &[],
    );
    program.paths.push(vec![Proj::Field(0)]);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(3, 0));
    assert!(!facts.nonnegative_at(3, 1));
    assert!(!facts.nonnegative_at(5, 2));
    assert_eq!(facts.upper_bound_at(5, 3), Some(5));
    assert!(!facts.nonnegative_at(7, 4));
}

#[test]
fn cleanup_and_release_kill_their_slots() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Int(1, 5),
            Op::Int(2, 5),
            Op::Cleanup(1, 1),
            Op::Release(2),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    program.cleanups = vec![
        CleanupPlan::EMPTY_SCOPE,
        CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: vec![CleanupDrop {
                slot: 0,
                moved: Vec::new(),
            }],
            kind: PlanKind::Scope,
        },
    ];
    let facts = facts(&program);
    assert_eq!(facts.upper_bound_at(3, 0), Some(5));
    assert!(!facts.nonnegative_at(4, 0));
    assert!(!facts.nonnegative_at(4, 1));
    assert_eq!(facts.upper_bound_at(4, 2), Some(5));
    assert!(!facts.nonnegative_at(5, 2));
}

#[test]
fn facts_belong_to_the_instruction_not_the_register() {
    let program = integer_program(
        vec![
            Op::Int(0, -1),
            Op::RemIntImm(1, 0, 8),
            Op::Int(0, 3),
            Op::RemIntImm(2, 0, 8),
            Op::Bool(4, true),
            Op::JumpIfTrue(4, 7),
            Op::Int(0, -1),
            Op::RemIntImm(3, 0, 8),
            Op::Return(3),
        ],
        5,
        0,
        &[4],
    );
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(1, 0));
    assert_eq!(facts.upper_bound_at(3, 0), Some(3));
    assert!(!facts.nonnegative_at(7, 0));
}

#[test]
fn a_negation_on_one_branch_poisons_the_alternation() {
    let mut program = loop_review();
    program.bodies[0].code[8] = Op::NegInt(2, 1);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(9, 1));
    assert!(!facts.nonnegative_at(9, 2));
}

#[test]
fn cells_are_never_proven() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::RemIntImm(2, 0, 8),
            Op::Return(2),
        ],
        3,
        0,
        &[],
    );
    program.bodies[0].cells = vec![0];
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(2, 0));
    assert!(!facts.nonnegative_at(2, 1));
}

#[test]
fn taken_sources_lose_their_facts() {
    let program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Store(
                Place {
                    root: Root::Local(3),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(3),
        ],
        4,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(2, 0));
    assert_eq!(facts.upper_bound_at(2, 1), Some(5));
    assert!(!facts.nonnegative_at(3, 1));
    assert_eq!(facts.upper_bound_at(3, 2), Some(5));
    assert!(!facts.nonnegative_at(4, 2));
    assert_eq!(facts.upper_bound_at(4, 3), Some(5));
}

#[test]
fn nested_loops_converge_with_bounded_sweeps() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 0),
            Op::Int(2, 4),
            Op::JumpIfIntGe(1, 2, 12),
            Op::Int(3, 0),
            Op::Int(4, 4),
            Op::JumpIfIntGe(3, 4, 11),
            Op::AddInt(0, 0, 3),
            Op::RemIntImm(5, 0, 8),
            Op::MulIntImm(0, 5, 3),
            Op::IncrementInt(3, 6),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        6,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(facts.nonnegative_at(7, 0));
    assert_eq!(facts.upper_bound_at(8, 0), None);
    assert_eq!(facts.upper_bound_at(9, 5), Some(7));
    assert!(facts.nonnegative_at(7, 3) && facts.nonnegative_at(7, 1));
    assert_eq!(facts.upper_bound_at(7, 3), None);
    assert_eq!(facts.upper_bound_at(7, 1), None);
    assert!(facts.sweeps <= 10, "{} sweeps", facts.sweeps);
}

#[test]
fn unreachable_instructions_have_no_facts() {
    let program = integer_program(
        vec![Op::Int(0, 5), Op::Return(0), Op::RemIntImm(1, 0, 8)],
        2,
        0,
        &[],
    );
    let facts = facts(&program);
    assert_eq!(facts.bound(1, 0), Some(5));
    assert_eq!(facts.bound(2, 0), None);
    assert!(!facts.nonnegative_at(2, 0));
    assert!(!facts.nonnegative_at(99, 0));
}

#[test]
fn a_straight_body_keeps_one_entry_state_and_each_instructions_changes() {
    const LITERALS: u32 = 2_000;
    let mut code: Vec<_> = (0..LITERALS)
        .map(|reg| Op::Int(reg, i64::from(reg)))
        .collect();
    code.push(Op::Return(LITERALS - 1));
    let program = integer_program(code, LITERALS, 0, &[]);
    let facts = facts(&program);
    assert_eq!(facts.entries.iter().flatten().count(), 1);
    assert_eq!(
        facts.changes.iter().map(Vec::len).sum::<usize>(),
        LITERALS as usize
    );
    assert_eq!(facts.upper_bound_at(1_000, 999), Some(999));
    assert!(!facts.nonnegative_at(1_000, 1_000));
    assert_eq!(
        facts.upper_bound_at(LITERALS as usize, LITERALS - 1),
        Some(u64::from(LITERALS - 1))
    );
}

#[test]
fn the_sign_fixpoint_matches_a_round_robin_solver() {
    for program in [
        loop_review(),
        {
            let mut program = loop_review();
            program.bodies[0].code[8] = Op::Int(2, -1);
            program
        },
        four_arm_merge(),
    ] {
        let body = &program.bodies[0];
        let entry = vec![UNKNOWN; body.registers as usize];
        let mut rises = HashMap::new();
        let naive = round_robin(
            body,
            entry,
            |pc, _, input| transfer(body, &program, pc, input),
            |pc, retreating, current, incoming| join(&mut rises, pc, retreating, current, incoming),
        );
        let facts = facts(&program);
        let states: Vec<Option<Vec<u64>>> = (0..body.code.len())
            .map(|pc| {
                (0..body.registers)
                    .map(|reg| facts.bound(pc, reg))
                    .collect()
            })
            .collect();
        assert_eq!(states, naive);
    }
}

// ---- the concrete oracle ----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

const VALUES: [i64; 7] = [i64::MIN, -1, 0, 1, 7, i64::MAX - 1, i64::MAX];
const IMMEDIATES: [i64; 9] = [-8, -2, -1, 0, 1, 2, 3, 8, i64::MAX];
const LONGEST: usize = 24;

struct Generated {
    program: Program,
    int_params: Vec<Reg>,
    bool_param: Option<Reg>,
}

struct Generator<'a> {
    rng: &'a mut Rng,
    code: Vec<Op>,
    ints: Vec<Reg>,
    bool_reg: Reg,
    registers: u32,
    target: usize,
}

impl Generator<'_> {
    fn int(&mut self) -> Reg {
        self.rng.pick(&self.ints)
    }

    fn remaining(&self) -> usize {
        self.target.saturating_sub(self.code.len() + 1)
    }

    fn compare(&mut self) {
        let (a, b) = (self.int(), self.int());
        let dst = self.bool_reg;
        self.code.push(match self.rng.below(6) {
            0 => Op::Eq(dst, a, b),
            1 => Op::Ne(dst, a, b),
            2 => Op::Lt(dst, a, b),
            3 => Op::Le(dst, a, b),
            4 => Op::Gt(dst, a, b),
            _ => Op::Ge(dst, a, b),
        });
    }

    fn call(&mut self, dst: Reg) {
        let start = self.int();
        let count = u32::from(
            self.rng.below(2) == 0 && start + 1 < self.registers && start + 1 != self.bool_reg,
        );
        let writebacks = self.rng.below(2) as u32;
        self.code
            .push(Op::Call(dst, Callee::Fn(FnId(0)), start, count, writebacks));
    }

    fn straight(&mut self, dst: Reg) {
        let (a, b) = (self.int(), self.int());
        let value = self.rng.pick(&VALUES);
        let immediate = self.rng.pick(&IMMEDIATES);
        let op = match self.rng.below(19) {
            0 => Op::Int(dst, value),
            1 => Op::Assign(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            2 => Op::Assign(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            3 => Op::AddInt(dst, a, b),
            4 => Op::SubInt(dst, a, b),
            5 => Op::MulInt(dst, a, b),
            6 => Op::AddIntImm(dst, a, immediate),
            7 => Op::SubIntImm(dst, a, immediate),
            8 => Op::MulIntImm(dst, a, immediate),
            9 => Op::DivIntImm(dst, a, immediate),
            10 => Op::RemIntImm(dst, a, immediate),
            11 => Op::NegInt(dst, a),
            12 => Op::Release(dst),
            13 => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            14 => Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            15 => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            16 => Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            17 => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            _ => return self.call(dst),
        };
        self.code.push(op);
    }

    fn condition(&mut self) {
        match self.rng.below(3) {
            0 => {
                let value = self.rng.below(2) == 0;
                self.code.push(Op::Bool(self.bool_reg, value));
            }
            1 => self.compare(),
            _ => {}
        }
    }

    fn branch(&mut self, depth: usize) {
        self.condition();
        let jump = self.code.len();
        let taken = self.rng.below(2) == 0;
        self.code.push(Op::Jump(0));
        let count = 1 + self.rng.below(3);
        self.items(depth + 1, count);
        if self.rng.below(2) == 0 && self.remaining() >= 2 {
            let skip = self.code.len();
            self.code.push(Op::Jump(0));
            let otherwise = self.code.len() as u32;
            self.code[jump] = if taken {
                Op::JumpIfTrue(self.bool_reg, otherwise)
            } else {
                Op::JumpIfFalse(self.bool_reg, otherwise)
            };
            self.items(depth + 1, count);
            self.code[skip] = Op::Jump(self.code.len() as u32);
        } else {
            let end = self.code.len() as u32;
            self.code[jump] = if taken {
                Op::JumpIfTrue(self.bool_reg, end)
            } else {
                Op::JumpIfFalse(self.bool_reg, end)
            };
        }
    }

    fn range_loop(&mut self, depth: usize) {
        let index = self.int();
        let limit = self.int();
        if index == limit {
            return self.straight(index);
        }
        let start = self.rng.below(2) as i64;
        self.code.push(Op::Int(index, start));
        if self.rng.below(4) == 0 {
            let from = self.int();
            self.code.push(Op::Assign(
                limit,
                Operand {
                    place: Place {
                        root: Root::Local(from),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ));
        } else {
            let end = self.rng.below(5) as i64;
            self.code.push(Op::Int(limit, end));
        }
        let top = self.code.len() as u32;
        let exit = self.code.len();
        self.code.push(Op::JumpIfIntGe(index, limit, 0));
        let count = self.rng.below(3);
        self.items(depth + 1, count);
        match self.rng.below(5) {
            0 => self.straight(index),
            1 => self.straight(limit),
            _ => {}
        }
        self.code.push(Op::IncrementInt(index, top));
        self.code[exit] = Op::JumpIfIntGe(index, limit, self.code.len() as u32);
    }

    fn items(&mut self, depth: usize, count: usize) {
        for _ in 0..count {
            let remaining = self.remaining();
            if remaining == 0 {
                return;
            }
            let choice = self.rng.below(10);
            if choice < 2 && depth < 2 && remaining >= 6 {
                self.range_loop(depth);
            } else if choice < 5 && depth < 2 && remaining >= 3 {
                self.branch(depth);
            } else if choice == 5 {
                self.compare();
            } else {
                let dst = self.int();
                self.straight(dst);
            }
        }
    }
}

fn generate(rng: &mut Rng) -> Generated {
    let registers = 3 + rng.below(4) as u32;
    let bool_first = rng.below(2) == 0;
    let bool_reg = if bool_first { 0 } else { registers - 1 };
    let ints: Vec<Reg> = (0..registers).filter(|reg| *reg != bool_reg).collect();
    let int_param_count = rng.below(3).min(ints.len());
    let (int_params, bool_param): (Vec<Reg>, Option<Reg>) = if bool_first {
        ((1..=int_param_count as u32).collect(), Some(0))
    } else {
        ((0..int_param_count as u32).collect(), None)
    };
    let params = int_params.len() as u32 + u32::from(bool_param.is_some());
    let target = 4 + rng.below(16);
    let mut generator = Generator {
        rng,
        code: Vec::new(),
        ints: ints.clone(),
        bool_reg,
        registers,
        target,
    };
    for reg in 0..registers {
        if reg < params || generator.rng.below(4) == 0 {
            continue;
        }
        if reg == bool_reg {
            let value = generator.rng.below(2) == 0;
            generator.code.push(Op::Bool(reg, value));
        } else {
            let value = generator.rng.pick(&VALUES);
            generator.code.push(Op::Int(reg, value));
        }
    }
    while generator.remaining() > 0 {
        generator.items(0, 1);
    }
    let result = generator.int();
    generator.code.push(Op::Return(result));
    let code = generator.code;
    let writeback_root = generator.rng.pick(&ints);
    let mut program = integer_program(code, registers, params, &[bool_reg]);
    program.writebacks.push(writeback(writeback_root, 0));
    Generated {
        program,
        int_params,
        bool_param,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Uninit,
    Int(i64),
    Bool(bool),
}

#[derive(Clone)]
struct Machine {
    pc: usize,
    regs: Vec<Slot>,
    steps: usize,
}

enum Exit {
    Completed,
    Forked,
    Malformed,
    Runaway,
}

const STEP_BUDGET: usize = 200;
const EXECUTION_BUDGET: usize = 256;

struct Checks<'a> {
    program: &'a Program,
    facts: &'a SignFacts,
    guards: &'a RangeGuards,
    label: &'a str,
}

impl Checks<'_> {
    fn body(&self) -> &Body {
        &self.program.bodies[0]
    }

    fn check(&self, machine: &Machine) {
        let pc = machine.pc;
        let body = self.body();
        assert!(
            self.facts.bound(pc, 0).is_some(),
            "{}: instruction {pc} executed but was analyzed as unreachable\n{}",
            self.label,
            self.listing()
        );
        for (reg, slot) in machine.regs.iter().enumerate() {
            let reg = reg as Reg;
            if self.facts.nonnegative_at(pc, reg) {
                assert!(
                    matches!(slot, Slot::Int(value) if *value >= 0),
                    "{}: r{reg} claimed nonnegative before {pc} {:?} but holds {slot:?}\n{}",
                    self.label,
                    body.code[pc],
                    self.listing()
                );
            }
            if let Some(bound) = self.facts.upper_bound_at(pc, reg) {
                assert!(
                    matches!(slot, Slot::Int(value) if u64::try_from(*value).is_ok_and(|value| value <= bound)),
                    "{}: r{reg} claimed at most {bound} before {pc} {:?} but holds {slot:?}\n{}",
                    self.label,
                    body.code[pc],
                    self.listing()
                );
            }
        }
        if let Op::IncrementInt(reg, _) = body.code[pc]
            && self.guards.step_fits(pc, reg)
        {
            let slot = machine.regs[reg as usize];
            assert!(
                matches!(slot, Slot::Int(value) if value < i64::MAX),
                "{}: the step of r{reg} at {pc} was licensed but it holds {slot:?}\n{}",
                self.label,
                self.listing()
            );
        }
    }

    fn listing(&self) -> String {
        self.body()
            .code
            .iter()
            .enumerate()
            .map(|(pc, op)| format!("{pc:3} {op:?}\n"))
            .collect()
    }
}

fn read_int(regs: &[Slot], reg: Reg) -> Result<i64, Exit> {
    match regs[reg as usize] {
        Slot::Int(value) => Ok(value),
        _ => Err(Exit::Malformed),
    }
}

fn read_bool(regs: &[Slot], reg: Reg) -> Result<bool, Exit> {
    match regs[reg as usize] {
        Slot::Bool(value) => Ok(value),
        _ => Err(Exit::Malformed),
    }
}

fn read(regs: &[Slot], reg: Reg) -> Result<Slot, Exit> {
    match regs[reg as usize] {
        Slot::Uninit => Err(Exit::Malformed),
        slot => Ok(slot),
    }
}

fn divide(lhs: i64, rhs: i64, remainder: bool) -> Result<i64, Exit> {
    if rhs == 0 {
        return Err(Exit::Completed);
    }
    if lhs == i64::MIN && rhs == -1 {
        return if remainder {
            Ok(0)
        } else {
            Err(Exit::Completed)
        };
    }
    Ok(if remainder { lhs % rhs } else { lhs / rhs })
}

/// One instruction of the integer subset with the VM's trapping semantics: a
/// trap completes the execution, and a `Call` is handed back so the caller can
/// fork over what it may write.
fn step(op: Op, machine: &mut Machine) -> Result<Option<(Reg, Reg, u32, u32)>, Exit> {
    let regs = &mut machine.regs;
    let mut next = machine.pc + 1;
    let checked = |value: Option<i64>| value.ok_or(Exit::Completed);
    match op {
        Op::Int(dst, value) => regs[dst as usize] = Slot::Int(value),
        Op::Bool(dst, value) => regs[dst as usize] = Slot::Bool(value),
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
        ) => regs[dst as usize] = read(regs, src)?,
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
            let value = read(regs, src)?;
            regs[src as usize] = Slot::Uninit;
            regs[dst as usize] = value;
        }
        Op::Release(reg) => regs[reg as usize] = Slot::Uninit,
        Op::AddInt(dst, a, b) => {
            regs[dst as usize] =
                Slot::Int(checked(read_int(regs, a)?.checked_add(read_int(regs, b)?))?);
        }
        Op::SubInt(dst, a, b) => {
            regs[dst as usize] =
                Slot::Int(checked(read_int(regs, a)?.checked_sub(read_int(regs, b)?))?);
        }
        Op::MulInt(dst, a, b) => {
            regs[dst as usize] =
                Slot::Int(checked(read_int(regs, a)?.checked_mul(read_int(regs, b)?))?);
        }
        Op::DivInt(dst, a, b) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, a)?, read_int(regs, b)?, false)?);
        }
        Op::RemInt(dst, a, b) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, a)?, read_int(regs, b)?, true)?);
        }
        Op::AddIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_add(immediate))?);
        }
        Op::SubIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_sub(immediate))?);
        }
        Op::MulIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_mul(immediate))?);
        }
        Op::DivIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, src)?, immediate, false)?);
        }
        Op::RemIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, src)?, immediate, true)?);
        }
        Op::NegInt(dst, src) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_neg())?);
        }
        Op::Not(dst, src) => regs[dst as usize] = Slot::Bool(!read_bool(regs, src)?),
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let equal = match (read(regs, a)?, read(regs, b)?) {
                (Slot::Int(a), Slot::Int(b)) => a == b,
                (Slot::Bool(a), Slot::Bool(b)) => a == b,
                _ => return Err(Exit::Malformed),
            };
            regs[dst as usize] = Slot::Bool(equal == matches!(op, Op::Eq(..)));
        }
        Op::Lt(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? < read_int(regs, b)?);
        }
        Op::Le(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? <= read_int(regs, b)?);
        }
        Op::Gt(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? > read_int(regs, b)?);
        }
        Op::Ge(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? >= read_int(regs, b)?);
        }
        Op::Jump(target) => next = target as usize,
        Op::JumpIfFalse(cond, target) => {
            if !read_bool(regs, cond)? {
                next = target as usize;
            }
        }
        Op::JumpIfTrue(cond, target) => {
            if read_bool(regs, cond)? {
                next = target as usize;
            }
        }
        Op::JumpIfIntGe(value, limit, target) => {
            if read_int(regs, value)? >= read_int(regs, limit)? {
                next = target as usize;
            }
        }
        Op::IncrementInt(reg, target) => {
            regs[reg as usize] = Slot::Int(checked(read_int(regs, reg)?.checked_add(1))?);
            next = target as usize;
        }
        Op::Return(reg) => {
            read(regs, reg)?;
            return Err(Exit::Completed);
        }
        Op::Panic(_) => return Err(Exit::Completed),
        Op::Call(dst, _, start, count, writebacks) => {
            for reg in start..start + count {
                read(regs, reg)?;
                regs[reg as usize] = Slot::Uninit;
            }
            machine.pc = next;
            return Ok(Some((dst, start, count, writebacks)));
        }
        other => unreachable!("{other:?} is outside the oracle's integer subset"),
    }
    machine.pc = next;
    Ok(None)
}

struct Tally {
    completed: usize,
    malformed: usize,
    runaway: usize,
    states: usize,
}

fn explore(checks: &Checks<'_>, initial: Machine, tally: &mut Tally) {
    let body = checks.body();
    let mut pending = vec![initial];
    let mut executions = 0;
    while let Some(mut machine) = pending.pop() {
        executions += 1;
        if executions > EXECUTION_BUDGET {
            return;
        }
        let exit = loop {
            if machine.steps == STEP_BUDGET {
                break Exit::Runaway;
            }
            machine.steps += 1;
            tally.states += 1;
            checks.check(&machine);
            match step(body.code[machine.pc], &mut machine) {
                Ok(None) => {}
                Ok(Some((dst, _, _, writebacks))) => {
                    let mut written = vec![dst];
                    for writeback in &checks.program.writebacks[writebacks as usize] {
                        if let Root::Local(root) = writeback.source.place.root {
                            written.push(root);
                        }
                    }
                    for choice in 0..VALUES.len().pow(written.len() as u32) {
                        let mut forked = machine.clone();
                        let mut remaining = choice;
                        for &reg in &written {
                            forked.regs[reg as usize] = Slot::Int(VALUES[remaining % VALUES.len()]);
                            remaining /= VALUES.len();
                        }
                        pending.push(forked);
                    }
                    break Exit::Forked;
                }
                Err(exit) => break exit,
            }
        };
        match exit {
            Exit::Forked => {}
            Exit::Completed => tally.completed += 1,
            Exit::Malformed => tally.malformed += 1,
            Exit::Runaway => tally.runaway += 1,
        }
    }
}

#[test]
#[allow(
    clippy::print_stdout,
    reason = "the oracle's tallies are this test's report under --nocapture"
)]
fn random_programs_never_contradict_a_claimed_fact() {
    let mut tally = Tally {
        completed: 0,
        malformed: 0,
        runaway: 0,
        states: 0,
    };
    let mut programs = 0;
    for seed in [0x5EED_0001_u64, 0x5EED_0002, 0x5EED_0003, 0x5EED_0004] {
        let mut rng = Rng(seed);
        for index in 0..256 {
            let generated = generate(&mut rng);
            let program = &generated.program;
            let body = &program.bodies[0];
            assert!((4..=LONGEST).contains(&body.code.len()));
            let facts = SignFacts::analyze(body, program);
            let guards = RangeGuards::analyze(body, program);
            let label = format!("seed {seed:#x} program {index}");
            let checks = Checks {
                program,
                facts: &facts,
                guards: &guards,
                label: &label,
            };
            let int_choices = VALUES.len().pow(generated.int_params.len() as u32);
            let bool_choices = if generated.bool_param.is_some() { 2 } else { 1 };
            for choice in 0..int_choices * bool_choices {
                let mut regs = vec![Slot::Uninit; body.registers as usize];
                let mut remaining = choice;
                for &param in &generated.int_params {
                    regs[param as usize] = Slot::Int(VALUES[remaining % VALUES.len()]);
                    remaining /= VALUES.len();
                }
                if let Some(param) = generated.bool_param {
                    regs[param as usize] = Slot::Bool(remaining % 2 == 1);
                }
                explore(
                    &checks,
                    Machine {
                        pc: 0,
                        regs,
                        steps: 0,
                    },
                    &mut tally,
                );
            }
            programs += 1;
        }
    }
    assert_eq!(programs, 1024);
    let attempted = tally.completed + tally.runaway;
    println!(
        "{programs} programs, {} states, {} of {attempted} executions completed, {} malformed",
        tally.states, tally.completed, tally.malformed
    );
    assert!(tally.completed * 2 >= attempted);
}

// ---- range guards ----

fn guards(program: &Program) -> RangeGuards {
    RangeGuards::analyze(&program.bodies[0], program)
}

/// `for r0 in 0..5 { body }` with `r2` free for the body; writeback table 1
/// writes the index back and table 2 the limit.
fn counting_loop(body: Vec<Op>) -> Program {
    let mut code = vec![Op::Int(0, 0), Op::Int(1, 5), Op::JumpIfIntGe(0, 1, 0)];
    code.extend(body);
    code.push(Op::IncrementInt(0, 2));
    code[2] = Op::JumpIfIntGe(0, 1, code.len() as u32);
    code.push(Op::Return(0));
    let mut program = integer_program(code, 4, 0, &[3]);
    program.writebacks.push(writeback(0, 0));
    program.writebacks.push(writeback(1, 0));
    program
}

fn step_of(program: &Program) -> usize {
    program.bodies[0].code.len() - 2
}

#[test]
fn a_range_guard_licenses_the_step_of_an_untouched_loop() {
    let program = counting_loop(vec![Op::AddIntImm(2, 0, 1), Op::Int(1, 5)]);
    assert!(!guards(&program).step_fits(step_of(&program), 0));
    let program = counting_loop(vec![
        Op::AddIntImm(2, 0, 1),
        Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
    ]);
    let guards = guards(&program);
    assert!(guards.step_fits(step_of(&program), 0));
    assert!(!guards.step_fits(step_of(&program), 1));
    assert!(!guards.step_fits(2, 0));
    assert!(!guards.step_fits(0, 0));
    assert!(guards.sweeps <= 3, "{} sweeps", guards.sweeps);
}

#[test]
fn range_guards_die_when_the_index_or_limit_is_written_in_the_body() {
    for body in [
        vec![Op::AddIntImm(0, 0, 1)],
        vec![Op::Int(1, 7)],
        vec![Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        )],
        vec![Op::Load(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        )],
        vec![Op::Release(1)],
        vec![Op::Call(2, Callee::Fn(FnId(0)), 3, 0, 1)],
        vec![Op::Call(2, Callee::Fn(FnId(0)), 3, 0, 2)],
        vec![Op::Call(2, Callee::Fn(FnId(0)), 0, 1, 0)],
        vec![Op::Bool(3, true), Op::JumpIfTrue(3, 5), Op::Int(0, 0)],
    ] {
        let program = counting_loop(body);
        assert!(
            !guards(&program).step_fits(step_of(&program), 0),
            "{:?}",
            program.bodies[0].code
        );
    }
    let program = counting_loop(vec![Op::Call(2, Callee::Fn(FnId(0)), 3, 0, 0)]);
    assert!(guards(&program).step_fits(step_of(&program), 0));
}

#[test]
fn range_guards_do_not_survive_the_exit_edge() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 5),
            Op::JumpIfIntGe(0, 1, 5),
            Op::Int(2, 1),
            Op::IncrementInt(0, 2),
            Op::IncrementInt(0, 6),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    let guards = guards(&program);
    assert!(guards.step_fits(4, 0));
    assert!(!guards.step_fits(5, 0));
}

#[test]
fn range_guards_survive_continue_and_a_tombstoned_header() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 5),
            Op::JumpIfIntGe(0, 1, 7),
            Op::Bool(3, true),
            Op::JumpIfTrue(3, 6),
            Op::Int(2, 1),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        4,
        0,
        &[3],
    );
    assert!(guards(&program).step_fits(6, 0));

    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 3),
            Op::IterAdvance(0, 2),
            Op::JumpIfIntGe(0, 1, 6),
            Op::Int(3, 1),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        4,
        0,
        &[],
    );
    assert!(guards(&program).step_fits(5, 0));
}

#[test]
fn a_guard_on_a_cell_or_on_its_own_fallthrough_never_holds() {
    for cell in [0, 1] {
        let mut program = counting_loop(vec![Op::Int(2, 1)]);
        program.bodies[0].cells = vec![cell];
        assert!(!guards(&program).step_fits(step_of(&program), 0));
    }
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 5),
            Op::JumpIfIntGe(0, 1, 3),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        2,
        0,
        &[],
    );
    assert!(!guards(&program).step_fits(3, 0));
}

// ---- compiled loop forms ----

fn compile(source: &str) -> (crate::check::Checked, Program) {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string())
            .expect("the fixture analyzes"),
    ])
    .expect("the prelude loads");
    let checked = crate::project::check_modules(&modules, 0).expect("the fixture checks");
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "the fixture checks cleanly"
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("the fixture compiles");
    (checked, program)
}

const LOOP_FORMS: &str = "\
fn exclusive(n: Int) -> Int {
    var total = 0
    for i in 0..n {
        total = total + i
    }
    total
}

fn over_list(xs: List<Int>) -> Int {
    var total = 0
    for x in xs {
        total = total + x
    }
    total
}

fn over_map(m: Map<Int, Int>) -> Int {
    var total = 0
    for (k, v) in m {
        total = total + k + v
    }
    total
}

fn with_continue(n: Int) -> Int {
    var total = 0
    for i in 0..n {
        if i % 2 == 0 {
            continue
        }
        total = total + i
    }
    total
}

fn with_break(n: Int) -> Int {
    var total = 0
    for i in 0..n {
        if i > 5 {
            break
        }
        total = total + i
    }
    total
}

fn double_all(xs: inout List<Int>) {
    for inout x in &xs {
        x *= 2
    }
}

fn main() uses io {
    var xs = [1, 2, 3]
    double_all(&xs)
    let m = [1: 2, 3: 4]
    print(\"{exclusive(4)} {over_list(xs)} {over_map(m)} {with_continue(5)} {with_break(9)}\")
}
";

#[test]
fn every_compiled_loop_form_licenses_its_step() {
    let (_, program) = compile(LOOP_FORMS);
    for name in [
        "exclusive",
        "over_list",
        "over_map",
        "with_continue",
        "with_break",
        "double_all",
    ] {
        let body = program
            .bodies()
            .iter()
            .find(|body| body.name == name)
            .unwrap_or_else(|| panic!("{name} has a body"));
        let guards = RangeGuards::analyze(body, &program);
        let steps: Vec<_> = body
            .code
            .iter()
            .enumerate()
            .filter_map(|(pc, op)| match *op {
                Op::IncrementInt(reg, _) => Some((pc, reg)),
                _ => None,
            })
            .collect();
        assert!(
            !steps.is_empty(),
            "{name} has no range step:\n{:?}",
            body.code
        );
        for (pc, reg) in steps {
            assert!(
                guards.step_fits(pc, reg),
                "{name}: the step at {pc} is not licensed:\n{:?}",
                body.code
            );
        }
    }
}

// ---- native execution ----

fn native(program: &Program) -> NativeProgram {
    NativeProgram::compile(program).expect("the integer subset lowers natively")
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn dominics_overflow_example_traps_at_the_addition() {
    let program = integer_program(
        vec![
            Op::Int(1, i64::MAX),
            Op::Int(2, 7),
            Op::AddInt(3, 1, 2),
            Op::RemIntImm(4, 3, 8),
            Op::Return(4),
        ],
        5,
        0,
        &[],
    );
    assert!(facts(&program).nonnegative_at(3, 3));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Trapped(NativeTrap {
            body: BodyId(0),
            pc: 2,
            kind: NativeTrapKind::AddOverflow,
        }))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_unguarded_increment_traps_where_the_vm_does() {
    let program = integer_program(
        vec![Op::Int(0, i64::MAX), Op::IncrementInt(0, 2), Op::Return(0)],
        1,
        0,
        &[],
    );
    assert!(!guards(&program).step_fits(1, 0));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Trapped(NativeTrap {
            body: BodyId(0),
            pc: 1,
            kind: NativeTrapKind::AddOverflow,
        }))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_guarded_increment_keeps_the_unchecked_step_up_to_the_largest_int() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 0),
            Op::Int(2, 10),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddInt(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    assert!(guards(&program).step_fits(5, 1));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(45)))
    );
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, i64::MAX - 2),
            Op::Int(2, i64::MAX),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddIntImm(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    assert!(guards(&program).step_fits(5, 1));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(2)))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn the_loop_review_program_returns_its_negative_variant_natively() {
    assert_eq!(
        native(&loop_review()).run_scalar(BodyId(0), &[NativeValue::Bool(false)]),
        Ok(NativeOutcome::Returned(NativeValue::Int(1)))
    );
    let mut negative = loop_review();
    negative.bodies[0].code[8] = Op::Int(2, -1);
    assert_eq!(
        native(&negative).run_scalar(BodyId(0), &[NativeValue::Bool(false)]),
        Ok(NativeOutcome::Returned(NativeValue::Int(-1)))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_inout_writeback_followed_by_a_remainder_agrees_between_the_vm_and_native() {
    let (checked, program) = compile(
        "fn negate(x: inout Int) {
    x = 0 - x - 1
}

fn main() uses io {
    var x = 5
    negate(&x)
    var total = 0
    for _ in 0..3 {
        total = total + x % 8
    }
    print(\"{total}\")
}
",
    );
    let native = NativeProgram::compile(&program).expect("the fixture lowers");
    let main = checked.main_fn().expect("main");
    let main_body = program.fn_body(main).expect("main body");
    assert_eq!(native.require_native_hot_paths(&program, main_body), Ok(()));
    let code = &program.body(main_body).code;
    let call = code
        .iter()
        .position(
            |op| matches!(op, Op::Call(_, Callee::Fn(_), _, _, writebacks) if *writebacks != 0),
        )
        .expect("the writeback call");
    let remainder = code
        .iter()
        .position(|op| matches!(op, Op::RemIntImm(_, _, 8)))
        .expect("the remainder");
    assert!(call < remainder);
    assert!(!native.supports_region(main_body, call));
    let run = |use_native: bool| {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let result = if use_native {
            crate::vm::Vm::new_native(&program, &checked, &mut driver, &native)
                .expect("native vm")
                .call_named_fn(main)
        } else {
            crate::vm::Vm::new(&program, &checked, &mut driver)
                .expect("vm")
                .call_named_fn(main)
        };
        assert!(result.is_ok());
        drop(driver);
        String::from_utf8(stdout).expect("utf-8")
    };
    let vm = run(false);
    assert_eq!(vm.trim(), "-18");
    assert_eq!(run(true), vm);
}
