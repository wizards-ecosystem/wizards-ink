use super::*;
use crate::native::tests::program;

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
                root: Root::Local(6),
                path: 1,
                span: Span::new(0, 0),
                return_plan: 0,
            },
            Writeback {
                param: 1,
                root: Root::Capture(0),
                path: 0,
                span: Span::new(0, 0),
                return_plan: 0,
            },
        ],
    ];
    program.cleanups = vec![
        CleanupPlan::EMPTY_SCOPE,
        CleanupPlan {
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
        CaptureSrc::LocalMove(4),
        CaptureSrc::LocalCopy(5),
        CaptureSrc::LocalShared(6),
        CaptureSrc::CaptureMove(0),
    ]];
    let cases: Vec<(Op, Vec<Reg>)> = vec![
        (Op::Int(1, 0), vec![1]),
        (Op::Float(1, 0.0), vec![1]),
        (Op::Bool(1, true), vec![1]),
        (Op::Str(1, 0), vec![1]),
        (Op::Unit(1), vec![1]),
        (Op::Dup(1, 2), vec![1]),
        (Op::Move(1, 2), vec![1, 2]),
        (Op::Release(2), vec![2]),
        (Op::FnRef(1, FnId(0)), vec![1]),
        (Op::BuiltinRef(1, BuiltinId(0)), vec![1]),
        (Op::StructCtorRef(1, StructId(0)), vec![1]),
        (Op::VariantRef(1, EnumId(0), 0), vec![1]),
        (Op::ConstRef(1, ConstId(0)), vec![1]),
        (Op::Load(1, Root::Local(2)), vec![1]),
        (Op::Load(1, Root::Capture(0)), vec![1]),
        (Op::Borrow(1, Root::Local(2)), vec![1]),
        (Op::TakeLoad(1, Root::Local(2)), vec![1, 2]),
        (Op::TakeLoad(1, Root::Capture(0)), vec![1]),
        (Op::Store(Root::Local(2), 1), vec![2]),
        (Op::Store(Root::Capture(0), 1), vec![]),
        (Op::TakeStore(Root::Local(2), 1), vec![1, 2]),
        (Op::TakeStore(Root::Capture(0), 1), vec![1]),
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
        (Op::ReadPath(1, 2, 0), vec![1]),
        (Op::TakeReadPath(1, 2, 0), vec![1, 2]),
        (Op::ReadPlace(1, 2, 0), vec![1]),
        (Op::WritePath(Root::Local(2), 0, 1), vec![2]),
        (Op::WritePath(Root::Capture(0), 0, 1), vec![]),
        (Op::TakeWritePath(Root::Local(2), 0, 1), vec![1, 2]),
        (Op::TupleWrite(Root::Local(2), 0, 1, 0), vec![1, 2]),
        (Op::CheckPlace(Root::Local(2), 0), vec![]),
        (Op::TakePlace(1, Root::Local(2), 0), vec![1, 2]),
        (Op::Project(1, 2, 0), vec![1]),
        (Op::TakeProject(1, 2, 0), vec![1, 2]),
        (Op::Call(1, Callee::Fn(FnId(0)), 2, 2, 0), vec![1, 2, 3]),
        (Op::Call(1, Callee::Value(7), 2, 2, 1), vec![1, 2, 3, 6]),
        (Op::CallDefault(1, BodyId(0)), vec![1]),
        (Op::Concat(1, 2, 2), vec![1, 2, 3]),
        (Op::Format(1, 2, 0), vec![1]),
        (Op::IsVariant(1, 2, EnumId(0), 0), vec![1]),
        (Op::Some(1, 2), vec![1]),
        (Op::TakeSome(1, 2), vec![1, 2]),
        (Op::None(1), vec![1]),
        (Op::IterLen(1, 2), vec![1]),
        (Op::IterAdvance(1, 2), vec![1]),
        (Op::IterElem(1, 2, 3), vec![1]),
        (Op::IterTake(1, 2, 3), vec![1, 2]),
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
            root: Root::Local(0),
            path: 0,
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
        Op::TakePlace(1, Root::Local(0), 0),
        Op::TupleWrite(Root::Local(0), 0, 1, 0),
        Op::Release(0),
        Op::Move(1, 0),
        Op::Cleanup(1, 1),
    ] {
        let mut fixture = program(vec![Op::Int(0, 5), write, Op::Return(0)], 2);
        fixture.paths = vec![Vec::new()];
        fixture.cleanups = vec![
            CleanupPlan::EMPTY_SCOPE,
            CleanupPlan {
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
fn kind_proofs_read_past_a_consumed_register_and_producer_tracing_does_not() {
    let program = program(
        vec![
            Op::Int(0, 5),
            Op::Move(1, 0),
            Op::Int(2, 1),
            Op::TakeProject(0, 2, 0),
            Op::Return(0),
        ],
        3,
    );
    let body = &program.bodies[0];
    assert_eq!(reaching_assignments(body, 3, 0), vec![(0, Op::Int(0, 5))]);
    assert!(!entry_reaches_without_assignment(body, 3, 0));
    assert_eq!(
        reaching_writes(body, &program, 3, 0),
        vec![(1, Op::Move(1, 0))]
    );
    assert_eq!(unique_reaching_assignment(body, &program, 3, 0), None);
}
