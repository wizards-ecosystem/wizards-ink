pub(super) mod calls;
pub(super) mod captures;
pub(super) mod cleanup;
pub(super) mod loops;
pub(super) mod suspension;

use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum ReturnKind {
    Tail,
    EarlyOk,
    EarlyErr,
}

impl ReturnKind {
    pub(super) fn mode(self) -> i64 {
        match self {
            Self::Tail => 0,
            Self::EarlyOk => 1,
            Self::EarlyErr => 2,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Case {
    pub seed: u64,
    pub booleans: [bool; 3],
    pub return_kind: ReturnKind,
    pub indices: [usize; 2],
    pub arguments: [i64; 2],
    pub initial: [[i64; 2]; 2],
}

#[derive(PartialEq, Eq, Debug)]
pub(super) struct Observation {
    pub events: Vec<u8>,
    pub packed: i64,
    pub guard: bool,
    pub returned: Result<i64, i64>,
    pub store: [[i64; 2]; 2],
    pub copy: [[i64; 2]; 2],
}

impl Observation {
    pub(super) fn output(&self) -> String {
        let mut output = String::new();
        for event in &self.events {
            writeln!(output, "e:{event}").unwrap();
        }
        write!(output, "packed:{}\nguard:{}\n", self.packed, self.guard).unwrap();
        let (kind, value) = match self.returned {
            Ok(value) => ("ok", value),
            Err(value) => ("err", value),
        };
        writeln!(output, "{kind}:{value}").unwrap();
        for (name, values) in [("store", self.store), ("copy", self.copy)] {
            writeln!(
                output,
                "{name}:{}:{}:{}:{}",
                values[0][0], values[0][1], values[1][0], values[1][1]
            )
            .unwrap();
        }
        output
    }
}

enum BoolTerm {
    Value(bool),
    Emit(u8, bool),
    If(Box<Self>, Box<Self>, Box<Self>),
}

struct Boolean {
    control: BoolTerm,
    frames: Vec<(BoolTerm, BoolTerm)>,
}

impl Boolean {
    fn new([a, b, c]: [bool; 3]) -> Self {
        use BoolTerm::{Emit, If, Value};
        Self {
            control: If(
                Box::new(If(
                    Box::new(Emit(4, a)),
                    Box::new(Emit(5, b)),
                    Box::new(Value(false)),
                )),
                Box::new(Value(true)),
                Box::new(Emit(6, c)),
            ),
            frames: Vec::new(),
        }
    }

    fn step(&mut self, events: &mut Vec<u8>) -> Option<bool> {
        match std::mem::replace(&mut self.control, BoolTerm::Value(false)) {
            BoolTerm::If(condition, yes, no) => {
                self.frames.push((*yes, *no));
                self.control = *condition;
            }
            BoolTerm::Emit(event, value) => {
                events.push(event);
                self.control = BoolTerm::Value(value);
            }
            BoolTerm::Value(value) => {
                if let Some((yes, no)) = self.frames.pop() {
                    self.control = if value { yes } else { no };
                } else {
                    return Some(value);
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Callee,
    Argument(usize),
    Guard,
    Mode,
    Delta,
    Projection(usize),
    Enter,
    Left,
    Right,
    Writeback(Result<i64, i64>),
    Continue(Result<i64, i64>),
}

pub(super) fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for mask in 0..8 {
        for return_kind in [ReturnKind::Tail, ReturnKind::EarlyOk, ReturnKind::EarlyErr] {
            for indices in [[0, 1], [1, 0]] {
                let seed = 0xC023_5EED_u64 + cases.len() as u64;
                let offset = (seed % 7) as i64;
                cases.push(Case {
                    seed,
                    booleans: [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0],
                    return_kind,
                    indices,
                    arguments: [2 + offset, 11 + offset],
                    initial: [[10 + offset, 20 + offset], [30 + offset, 40 + offset]],
                });
            }
        }
    }
    cases
}

pub(super) fn evaluate(case: &Case) -> Observation {
    assert!(case.indices.iter().all(|index| *index < 2));
    let mut phase = Phase::Callee;
    let mut events = Vec::new();
    let mut arguments = [0; 2];
    let mut packed = 0;
    let mut boolean = Boolean::new(case.booleans);
    let mut guard = false;
    let mut delta = 0;
    let mut places = [0; 2];
    let mut locals = [0; 2];
    let mut store = case.initial.map(|field| field.map(Some));
    loop {
        phase = match phase {
            Phase::Callee => {
                events.push(1);
                Phase::Argument(0)
            }
            Phase::Argument(index) => {
                events.push(2 + index as u8);
                arguments[index] = case.arguments[index];
                if index == 0 {
                    Phase::Argument(1)
                } else {
                    packed = arguments[0] * 10 + arguments[1];
                    Phase::Guard
                }
            }
            Phase::Guard => {
                if let Some(value) = boolean.step(&mut events) {
                    guard = value;
                    Phase::Mode
                } else {
                    Phase::Guard
                }
            }
            Phase::Mode => {
                events.push(7);
                Phase::Delta
            }
            Phase::Delta => {
                events.push(8);
                delta = if guard { packed } else { -packed };
                Phase::Projection(0)
            }
            Phase::Projection(field) => {
                events.push(9 + field as u8);
                places[field] = case.indices[field];
                if field == 0 {
                    Phase::Projection(1)
                } else {
                    Phase::Enter
                }
            }
            Phase::Enter => {
                for field in 0..2 {
                    locals[field] = store[field][places[field]].take().expect("a live place");
                }
                events.push(11);
                Phase::Left
            }
            Phase::Left => {
                locals[0] += delta;
                events.push(12);
                if case.return_kind == ReturnKind::EarlyOk {
                    events.push(13);
                    Phase::Writeback(Ok(locals[0]))
                } else {
                    Phase::Right
                }
            }
            Phase::Right => {
                locals[1] = locals[1] * 2 - delta;
                events.push(14);
                if case.return_kind == ReturnKind::EarlyErr {
                    events.push(15);
                    Phase::Writeback(Err(locals[1]))
                } else {
                    events.push(16);
                    Phase::Writeback(Ok(locals[0] + locals[1]))
                }
            }
            Phase::Writeback(returned) => {
                for field in 0..2 {
                    assert!(store[field][places[field]].is_none());
                    store[field][places[field]] = Some(locals[field]);
                }
                Phase::Continue(returned)
            }
            Phase::Continue(returned) => {
                events.push(17);
                return Observation {
                    events,
                    packed,
                    guard,
                    returned,
                    store: store
                        .map(|field| field.map(|value| value.expect("writeback completed"))),
                    copy: case.initial,
                };
            }
        };
    }
}

#[test]
fn the_reference_matches_a_hand_calculated_early_return() {
    let observed = evaluate(&Case {
        seed: 0,
        booleans: [false, true, false],
        return_kind: ReturnKind::EarlyOk,
        indices: [0, 1],
        arguments: [2, 3],
        initial: [[10, 20], [30, 40]],
    });
    assert_eq!(
        observed,
        Observation {
            events: vec![1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 17],
            packed: 23,
            guard: false,
            returned: Ok(-13),
            store: [[-13, 20], [30, 40]],
            copy: [[10, 20], [30, 40]],
        }
    );
}
