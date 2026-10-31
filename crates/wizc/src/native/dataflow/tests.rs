use super::*;

use crate::native::tests::program;
use crate::vm::code::{BodyId, Callee, Mode as OperandMode, Operand, Place, Proj};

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
}

fn body(code: Vec<Op>, registers: u32) -> Body {
    program(code, registers).bodies.pop().expect("body")
}

fn initialized_transfer(body: &Body) -> impl FnMut(usize, usize, &Vec<bool>) -> Vec<bool> {
    move |pc, _, input| {
        let mut state = input.clone();
        if let Some(dst) = body.code[pc].assigned_reg() {
            state[dst as usize] = true;
        }
        state
    }
}

fn all_paths_join(_: usize, current: &mut [bool], incoming: &[bool]) -> bool {
    let mut changed = false;
    for (current, incoming) in current.iter_mut().zip(incoming) {
        if *current && !*incoming {
            *current = false;
            changed = true;
        }
    }
    changed
}

fn any_path_join(_: usize, current: &mut [bool], incoming: &[bool]) -> bool {
    let mut changed = false;
    for (current, incoming) in current.iter_mut().zip(incoming) {
        if !*current && *incoming {
            *current = true;
            changed = true;
        }
    }
    changed
}

fn initialized(body: &Body) -> Fixpoint<Vec<bool>> {
    forward(
        body,
        vec![false; body.registers as usize],
        initialized_transfer(body),
        |pc, _, current, incoming| all_paths_join(pc, current, incoming),
    )
}

fn written(body: &Body) -> Fixpoint<Vec<bool>> {
    forward(
        body,
        vec![false; body.registers as usize],
        initialized_transfer(body),
        |pc, _, current, incoming| any_path_join(pc, current, incoming),
    )
}

/// Visits every instruction in pc order each round, reporting an edge as
/// retreating by the same reverse-postorder test as `forward`.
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

fn branch_in_a_loop() -> Body {
    body(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 3),
            Op::Bool(3, true),
            Op::JumpIfIntGe(0, 1, 9),
            Op::JumpIfTrue(3, 7),
            Op::Int(2, 1),
            Op::Jump(8),
            Op::Bool(3, false),
            Op::IncrementInt(0, 3),
            Op::Return(0),
            Op::Int(2, 5),
        ],
        4,
    )
}

fn nested_loops() -> Body {
    body(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 2),
            Op::JumpIfIntGe(0, 1, 9),
            Op::Int(2, 0),
            Op::Int(3, 2),
            Op::JumpIfIntGe(2, 3, 8),
            Op::Int(4, 1),
            Op::IncrementInt(2, 5),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        5,
    )
}

/// A body whose jumps go anywhere, so it has retreating edges, cycles entered
/// in the middle, unreachable code and jumps past its end.
fn random_body(rng: &mut Rng) -> Body {
    let len = 2 + rng.below(23);
    let target = |rng: &mut Rng| rng.below(len + 1) as u32;
    let code = (0..len)
        .map(|_| {
            let reg = rng.below(4) as Reg;
            match rng.below(9) {
                0..=2 => Op::Int(reg, 0),
                3 => Op::Jump(target(rng)),
                4 => Op::JumpIfTrue(reg, target(rng)),
                5 => Op::JumpIfIntGe(reg, rng.below(4) as Reg, target(rng)),
                6 => Op::IncrementInt(reg, target(rng)),
                7 => Op::JumpIfFalse(reg, target(rng)),
                _ => Op::Return(reg),
            }
        })
        .collect();
    body(code, 4)
}

/// Whether the body has a retreating edge by the test `forward` uses, and
/// whether one of them enters a cycle at an instruction that does not
/// dominate the edge's source.
fn cycle_shape(body: &Body) -> (bool, bool) {
    let len = body.code.len();
    let order = reverse_postorder(body);
    let mut position = vec![usize::MAX; len];
    for (index, &pc) in order.iter().enumerate() {
        position[pc] = index;
    }
    let reachable: Vec<bool> = (0..len).map(|pc| position[pc] != usize::MAX).collect();
    let mut dominators: Vec<Vec<bool>> = (0..len)
        .map(|pc| {
            if pc == 0 {
                (0..len).map(|at| at == 0).collect()
            } else {
                reachable.clone()
            }
        })
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for &pc in order.iter().skip(1) {
            let mut next = reachable.clone();
            for &predecessor in &order {
                if op_successors(body, predecessor).contains(&pc) {
                    for (next, dominates) in next.iter_mut().zip(&dominators[predecessor]) {
                        *next &= *dominates;
                    }
                }
            }
            next[pc] = true;
            if next != dominators[pc] {
                dominators[pc] = next;
                changed = true;
            }
        }
    }
    let mut retreating = false;
    let mut irreducible = false;
    for &pc in &order {
        for successor in op_successors(body, pc) {
            if successor < len && position[successor] <= position[pc] {
                retreating = true;
                irreducible |= !dominators[pc][successor];
            }
        }
    }
    (retreating, irreducible)
}

/// Checks `forward` on one body and one lattice: it terminates within the
/// lattice height, equals the round-robin solver, and is a fixed point.
fn check_lattice<D: Clone + PartialEq + std::fmt::Debug>(
    body: &Body,
    entry: D,
    height: usize,
    transfer: impl Fn(usize, usize, &D) -> D,
    join: impl Fn(&mut D, &D) -> bool,
) {
    let len = body.code.len();
    let mut transfers = 0usize;
    let limit = 4 * len * len * (height + 2);
    let fixpoint = forward(
        body,
        entry.clone(),
        |pc, successor, input| {
            transfers += 1;
            assert!(transfers <= limit, "forward did not terminate");
            transfer(pc, successor, input)
        },
        |_, _, current, incoming| join(current, incoming),
    );
    assert!(
        fixpoint.sweeps <= len * height + 2,
        "{} sweeps",
        fixpoint.sweeps
    );
    let states = fixpoint.states(&transfer);
    let naive = round_robin(body, entry, &transfer, |_, _, current, incoming| {
        join(current, incoming)
    });
    assert_eq!(states, naive, "{:?}", body.code);
    for (pc, state) in states.iter().enumerate() {
        let Some(state) = state else {
            continue;
        };
        for successor in op_successors(body, pc) {
            if successor >= len {
                continue;
            }
            let mut current = states[successor].clone().expect("a successor is reached");
            let out = transfer(pc, successor, state);
            assert!(!join(&mut current, &out), "{:?} at {pc}", body.code);
        }
    }
}

#[test]
fn reverse_postorder_visits_every_reachable_instruction_once_with_headers_first() {
    let body = branch_in_a_loop();
    let order = reverse_postorder(&body);
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..10).collect::<Vec<_>>());
    let position = |pc: usize| order.iter().position(|at| *at == pc).expect("reachable");
    assert_eq!(order[0], 0);
    assert!(position(3) < position(4));
    assert!(position(4) < position(8));
    assert!(position(5) < position(8) && position(7) < position(8));
    assert!(reverse_postorder(&self::body(Vec::new(), 0)).is_empty());
}

#[test]
fn leaders_start_every_block() {
    assert_eq!(
        leaders(&branch_in_a_loop()),
        [
            true, false, false, true, true, true, false, true, true, true, true
        ]
    );
    assert!(leaders(&body(Vec::new(), 0)).is_empty());
}

#[test]
fn states_are_kept_at_block_entries_and_replayed_inside_a_block() {
    let mut code: Vec<_> = (0..1_000).map(|reg| Op::Int(reg, 0)).collect();
    code.push(Op::Return(0));
    let body = body(code, 1_000);
    let fixpoint = initialized(&body);
    assert_eq!(fixpoint.entries.iter().flatten().count(), 1);
    let states = fixpoint.states(initialized_transfer(&body));
    assert!(states.iter().all(Option::is_some));
    let at = |pc: usize| states[pc].clone().expect("reachable");
    assert_eq!(at(500).iter().filter(|written| **written).count(), 500);
    assert!(at(1_000).iter().all(|written| *written));
}

#[test]
fn unreachable_code_has_no_state() {
    let body = branch_in_a_loop();
    let states = initialized(&body).states(initialized_transfer(&body));
    assert!(states[10].is_none());
    assert!(states[..10].iter().all(Option::is_some));
    let at = |pc: usize| states[pc].clone().expect("reachable");
    assert_eq!(at(9), vec![true, true, false, true]);
    assert_eq!(at(8), vec![true, true, false, true]);
    assert_eq!(at(6), vec![true, true, true, true]);
}

#[test]
fn the_fixpoint_does_not_depend_on_the_sweep_order() {
    for body in [
        branch_in_a_loop(),
        nested_loops(),
        body(
            vec![Op::Int(0, 0), Op::IncrementInt(0, 1), Op::Return(0)],
            1,
        ),
    ] {
        let entry = vec![false; body.registers as usize];
        for join in [all_paths_join, any_path_join] {
            let join = |pc: usize, _: bool, current: &mut Vec<bool>, incoming: &Vec<bool>| {
                join(pc, current, incoming)
            };
            let sweeps = forward(&body, entry.clone(), initialized_transfer(&body), join)
                .states(initialized_transfer(&body));
            let naive = round_robin(&body, entry.clone(), initialized_transfer(&body), join);
            assert_eq!(sweeps, naive);
        }
    }
}

#[test]
fn sweeps_count_passes_over_the_body() {
    assert_eq!(
        written(&body(vec![Op::Int(0, 1), Op::Return(0)], 1)).sweeps,
        1
    );
    assert_eq!(initialized(&branch_in_a_loop()).sweeps, 1);
    assert_eq!(written(&branch_in_a_loop()).sweeps, 2);
    assert_eq!(written(&nested_loops()).sweeps, 3);
    assert!(written(&body(Vec::new(), 0)).entries.is_empty());
    let header = written(&branch_in_a_loop()).entries[3]
        .clone()
        .expect("reachable");
    assert_eq!(header, vec![true, true, true, true]);
}

#[test]
fn an_instruction_that_loops_to_itself_reads_its_old_state() {
    let body = body(
        vec![Op::Int(0, 0), Op::IncrementInt(0, 1), Op::Return(0)],
        1,
    );
    let mut visits = 0;
    let fixpoint = forward(
        &body,
        0_u32,
        |_, _, input| {
            visits += 1;
            input + 1
        },
        |_, _, current, incoming| {
            let next = (*incoming).min(3);
            let changed = next > *current;
            *current = (*current).max(next);
            changed
        },
    );
    assert_eq!(fixpoint.entries, vec![Some(0), Some(3), None]);
    assert!(visits <= 6, "{visits} transfers");
}

#[test]
fn kills_cover_every_written_register_of_every_instruction() {
    use crate::check::types::{BuiltinId, ConstId, EnumId, FnId, StructId};
    use crate::span::Span;
    use crate::vm::code::{CleanupDrop, CleanupPlan, PlanKind, Writeback};
    let mut program = program(Vec::new(), 8);
    program.paths = vec![Vec::new(), vec![Proj::Field(0)]];
    program.writebacks = vec![
        Vec::new(),
        vec![
            Writeback {
                param: 0,
                ownership: crate::vm::code::OwnershipClass::Counted,
                source: crate::vm::code::Operand {
                    place: crate::vm::code::Place {
                        root: Root::Local(6),
                        path: 1,
                    },
                    mode: crate::vm::code::Mode::Move,
                },
                span: Span::new(0, 0),
                return_plan: 0,
            },
            Writeback {
                param: 1,
                ownership: crate::vm::code::OwnershipClass::Counted,
                source: crate::vm::code::Operand {
                    place: crate::vm::code::Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: crate::vm::code::Mode::Move,
                },
                span: Span::new(0, 0),
                return_plan: 0,
            },
        ],
    ];
    program.cleanups = vec![
        CleanupPlan::EMPTY_SCOPE,
        CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: vec![
                CleanupDrop {
                    slot: 5,
                    moved: Vec::new(),
                },
                CleanupDrop {
                    slot: 6,
                    moved: Vec::new(),
                },
            ],
            kind: PlanKind::Scope,
        },
    ];
    program.captures = vec![vec![
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Local(4),
                path: 0,
            },
            mode: OperandMode::Move,
        }),
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Local(5),
                path: 0,
            },
            mode: OperandMode::Copy,
        }),
        CaptureSrc::Shared(Root::Local(6)),
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Capture(0),
                path: 0,
            },
            mode: OperandMode::Move,
        }),
    ]];
    let cases: Vec<(Op, Vec<Reg>)> = vec![
        (Op::Int(1, 0), vec![1]),
        (Op::Float(1, 0.0), vec![1]),
        (Op::Bool(1, true), vec![1]),
        (Op::Str(1, 0), vec![1]),
        (Op::Unit(1), vec![1]),
        (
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
            vec![1],
        ),
        (
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (Op::Release(2), vec![2]),
        (Op::FnRef(1, FnId(0)), vec![1]),
        (Op::BuiltinRef(1, BuiltinId(0)), vec![1]),
        (Op::StructCtorRef(1, StructId(0)), vec![1]),
        (Op::VariantRef(1, EnumId(0), 0), vec![1]),
        (Op::ConstRef(1, ConstId(0)), vec![1]),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![1],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![1],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            vec![1],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1],
        ),
        (
            Op::Store(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![2],
        ),
        (
            Op::Store(
                Place {
                    root: Root::Capture(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![],
        ),
        (
            Op::Store(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (
            Op::Store(
                Place {
                    root: Root::Capture(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1],
        ),
        (Op::AddInt(1, 2, 3), vec![1]),
        (Op::SubInt(1, 2, 3), vec![1]),
        (Op::MulInt(1, 2, 3), vec![1]),
        (Op::DivInt(1, 2, 3), vec![1]),
        (Op::RemInt(1, 2, 3), vec![1]),
        (Op::AddIntImm(1, 2, 0), vec![1]),
        (Op::SubIntImm(1, 2, 0), vec![1]),
        (Op::MulIntImm(1, 2, 0), vec![1]),
        (Op::DivIntImm(1, 2, 1), vec![1]),
        (Op::RemIntImm(1, 2, 1), vec![1]),
        (Op::NegInt(1, 2), vec![1]),
        (Op::AddFloat(1, 2, 3), vec![1]),
        (Op::SubFloat(1, 2, 3), vec![1]),
        (Op::MulFloat(1, 2, 3), vec![1]),
        (Op::DivFloat(1, 2, 3), vec![1]),
        (Op::RemFloat(1, 2, 3), vec![1]),
        (Op::NegFloat(1, 2), vec![1]),
        (Op::Not(1, 2), vec![1]),
        (Op::Eq(1, 2, 3), vec![1]),
        (Op::Ne(1, 2, 3), vec![1]),
        (Op::Lt(1, 2, 3), vec![1]),
        (Op::Le(1, 2, 3), vec![1]),
        (Op::Gt(1, 2, 3), vec![1]),
        (Op::Ge(1, 2, 3), vec![1]),
        (Op::Jump(0), vec![]),
        (Op::JumpIfFalse(1, 0), vec![]),
        (Op::JumpIfTrue(1, 0), vec![]),
        (Op::JumpIfIntGe(1, 2, 0), vec![]),
        (Op::IncrementInt(1, 0), vec![1]),
        (Op::Return(1), vec![1]),
        (Op::Cleanup(1, 1), vec![1, 5, 6]),
        (Op::List(1, 2, 2), vec![1, 2, 3]),
        (Op::Tuple(1, 2, 2), vec![1, 2, 3]),
        (Op::Set(1), vec![1]),
        (Op::Deque(1), vec![1]),
        (Op::MapLit(1, 2, 2, false), vec![1, 2, 3, 4, 5]),
        (Op::Closure(1, BodyId(0), 0), vec![1, 4]),
        (
            Op::ReadPath(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![1],
        ),
        (
            Op::ReadPath(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![1],
        ),
        (
            Op::WritePath(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![2],
        ),
        (
            Op::WritePath(
                Place {
                    root: Root::Capture(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![],
        ),
        (
            Op::WritePath(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (
            Op::TupleWrite(
                Root::Local(2),
                0,
                1,
                0,
                crate::vm::code::OwnershipClass::Counted,
            ),
            vec![1, 2],
        ),
        (Op::CheckPlace(Root::Local(2), 0), vec![]),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 1,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![1],
        ),
        (
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (Op::Call(1, Callee::Fn(FnId(0)), 2, 2, 0), vec![1, 2, 3]),
        (Op::Call(1, Callee::Value(7), 2, 2, 1), vec![1, 2, 3, 6]),
        (Op::CallDefault(1, BodyId(0)), vec![1]),
        (Op::Concat(1, 2, 2), vec![1, 2, 3]),
        (Op::Format(1, 2, 0), vec![1]),
        (Op::IsVariant(1, 2, EnumId(0), 0), vec![1]),
        (
            Op::Some(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            vec![1],
        ),
        (
            Op::Some(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            vec![1, 2],
        ),
        (Op::None(1), vec![1]),
        (Op::IterLen(1, 2), vec![1]),
        (Op::IterAdvance(1, 2), vec![1]),
        (
            Op::IterElem(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
                3,
            ),
            vec![1],
        ),
        (
            Op::IterElem(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
                3,
            ),
            vec![1, 2],
        ),
        (Op::Panic(1), vec![1]),
        (Op::Spawn(1, 2), vec![1, 2]),
        (Op::ScopeEnter, vec![]),
        (Op::ScopeExit, vec![]),
    ];
    for (op, mut expected) in cases {
        let mut killed = kills(op, &program);
        killed.sort_unstable();
        killed.dedup();
        expected.sort_unstable();
        assert_eq!(killed, expected, "{op:?}");
        if let Some(dst) = op.assigned_reg() {
            assert!(killed.contains(&dst), "{op:?} hides its destination");
        }
    }
}

#[test]
fn reaching_writes_include_every_kill_and_only_a_producer_is_unique() {
    use crate::check::types::FnId;
    use crate::span::Span;
    use crate::vm::code::{CleanupDrop, CleanupPlan, PlanKind, Writeback};
    let at = |writes: Vec<(usize, Op)>| writes.into_iter().map(|(pc, _)| pc).collect::<Vec<_>>();
    let mut with_writeback = program(
        vec![
            Op::Int(0, 5),
            Op::Call(1, Callee::Fn(FnId(0)), 2, 0, 1),
            Op::Return(0),
        ],
        3,
    );
    with_writeback.paths = vec![Vec::new()];
    with_writeback.writebacks = vec![
        Vec::new(),
        vec![Writeback {
            param: 0,
            ownership: crate::vm::code::OwnershipClass::Counted,
            source: crate::vm::code::Operand {
                place: crate::vm::code::Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: crate::vm::code::Mode::Move,
            },
            span: Span::new(0, 0),
            return_plan: 0,
        }],
    ];
    let body = &with_writeback.bodies[0];
    assert_eq!(at(reaching_writes(body, &with_writeback, 1, 0)), [0]);
    assert_eq!(at(reaching_writes(body, &with_writeback, 2, 0)), [1]);
    assert_eq!(
        unique_reaching_assignment(body, &with_writeback, 1, 0),
        Some((0, Op::Int(0, 5)))
    );
    assert_eq!(
        unique_reaching_assignment(body, &with_writeback, 2, 0),
        None
    );
    assert!(!entry_reaches_without_write(body, &with_writeback, 2, 0));
    assert!(entry_reaches_without_write(body, &with_writeback, 0, 0));

    for write in [
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::TupleWrite(
            Root::Local(0),
            0,
            1,
            0,
            crate::vm::code::OwnershipClass::Counted,
        ),
        Op::Release(0),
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
        Op::Cleanup(1, 1),
    ] {
        let mut fixture = program(vec![Op::Int(0, 5), write, Op::Return(0)], 2);
        fixture.paths = vec![Vec::new()];
        fixture.cleanups = vec![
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
        let body = &fixture.bodies[0];
        assert_eq!(at(reaching_writes(body, &fixture, 2, 0)), [1], "{write:?}");
        assert_eq!(
            unique_reaching_assignment(body, &fixture, 2, 0),
            None,
            "{write:?}"
        );
    }
}

#[test]
fn producer_tracing_stops_at_a_consumed_register() {
    let mut program = program(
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
            Op::Int(2, 1),
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(0),
        ],
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let body = &program.bodies[0];
    assert_eq!(
        reaching_writes(body, &program, 3, 0),
        vec![(
            1,
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0
                    },
                    mode: OperandMode::Move
                }
            )
        )]
    );
    assert_eq!(unique_reaching_assignment(body, &program, 3, 0), None);
}

#[test]
fn the_fixed_point_agrees_with_round_robin_on_random_control_flow() {
    const COUNTERS: usize = 3;
    const CAP: u8 = 5;
    let cases = 3_000;
    let mut retreating_bodies = 0;
    let mut irreducible_bodies = 0;
    for seed in 0..cases {
        let mut rng = Rng(seed);
        let body = random_body(&mut rng);
        let len = body.code.len();
        let (retreating, irreducible) = cycle_shape(&body);
        retreating_bodies += usize::from(retreating);
        irreducible_bodies += usize::from(irreducible);

        let masks: Vec<[u16; 3]> = (0..len)
            .map(|_| [rng.next() as u16, rng.next() as u16, rng.next() as u16])
            .collect();
        let bits = |pc: usize, successor: usize, input: &u16| {
            let [kill, generate, edge] = masks[pc];
            let taken = if successor == pc + 1 { 0 } else { edge };
            (input & !kill) | generate | taken
        };
        let must = |current: &mut u16, incoming: &u16| {
            let next = *current & incoming;
            std::mem::replace(current, next) != next
        };
        let may = |current: &mut u16, incoming: &u16| {
            let next = *current | incoming;
            std::mem::replace(current, next) != next
        };
        check_lattice(&body, 0, 16, bits, must);
        check_lattice(&body, 0, 16, bits, may);

        let steps: Vec<[u8; COUNTERS]> = (0..len)
            .map(|_| std::array::from_fn(|_| rng.below(3) as u8))
            .collect();
        let count = |pc: usize, _: usize, input: &[u8; COUNTERS]| -> [u8; COUNTERS] {
            std::array::from_fn(|at| input[at].saturating_add(steps[pc][at]).min(CAP))
        };
        let highest = |current: &mut [u8; COUNTERS], incoming: &[u8; COUNTERS]| {
            let next: [u8; COUNTERS] = std::array::from_fn(|at| current[at].max(incoming[at]));
            std::mem::replace(current, next) != next
        };
        check_lattice(
            &body,
            [0; COUNTERS],
            COUNTERS * CAP as usize,
            count,
            highest,
        );

        let grow = |pc: usize, _: usize, input: &u64| input.saturating_add(u64::from(steps[pc][0]));
        let mut transfers = 0usize;
        let widened = forward(
            &body,
            0_u64,
            |pc, successor, input| {
                transfers += 1;
                assert!(transfers <= 8 * len * len, "widening did not terminate");
                grow(pc, successor, input)
            },
            |_, retreating, current, incoming| {
                if *incoming <= *current {
                    return false;
                }
                *current = if retreating { u64::MAX } else { *incoming };
                true
            },
        );
        let states = widened.states(grow);
        for (pc, state) in states.iter().enumerate() {
            let Some(state) = state else {
                continue;
            };
            for successor in op_successors(&body, pc).into_iter().filter(|at| *at < len) {
                let reached = states[successor].expect("a successor is reached");
                assert!(grow(pc, successor, state) <= reached, "{:?}", body.code);
            }
        }
    }
    assert!(
        retreating_bodies > cases as usize / 2,
        "{retreating_bodies} bodies with cycles"
    );
    assert!(
        irreducible_bodies > 100,
        "{irreducible_bodies} irreducible bodies"
    );
}
