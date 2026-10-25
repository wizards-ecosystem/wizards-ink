#[path = "reference.rs"]
mod reference;

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use std::collections::{BTreeMap, BTreeSet};

use reference::{Aggregate, Datum, Instruction, Observation, Run, Selector};
use serde_json::{Value as Json, json};

use crate::check::types::ModuleId;
use crate::span::Span;
use crate::vm::code::{Body, CleanupDrop, CleanupPlan, Op, PlanKind, Program, Proj, Root};

struct Case {
    name: String,
    family: &'static str,
    inputs: Vec<Datum>,
    expected: Observation,
    program: Program,
}

fn program(registers: u32, params: u32, code: Vec<Op>, paths: Vec<Vec<Proj>>) -> Program {
    let length = code.len();
    let mut program = Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "memory_oracle".into(),
            module: ModuleId(0),
            span: Span::new(0, length as u32),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                params as usize
            ],
            captures: Vec::new(),
            registers,
            scalar: vec![false; registers as usize],
            scalar_types: vec![None; registers as usize],
            scalar_results: code
                .iter()
                .map(|op| match op {
                    Op::Int(..) => Some(crate::vm::code::ScalarType::Int),
                    Op::Bool(..) => Some(crate::vm::code::ScalarType::Bool),
                    Op::Unit(..) | Op::Cleanup(..) => Some(crate::vm::code::ScalarType::Unit),
                    _ => None,
                })
                .collect(),
            result_ownership: code
                .iter()
                .map(|op| {
                    if op.assigned_reg().is_some()
                        && !matches!(
                            op,
                            Op::Store(..)
                                | Op::Int(..)
                                | Op::Bool(..)
                                | Op::Unit(..)
                                | Op::Cleanup(..)
                        )
                    {
                        crate::vm::code::OwnershipClass::Counted
                    } else {
                        crate::vm::code::OwnershipClass::None
                    }
                })
                .collect(),
            result_scalar: None,

            unwind: vec![0; length],
            reuse_capacity: length as u32,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: (0..length)
                .map(|pc| Span::new(pc as u32, pc as u32 + 1))
                .collect(),
            code,
        }],
        paths,
        ..Program::default()
    };
    program.finish_places();
    program
}

fn list(values: &[i64]) -> Datum {
    Datum::List(values.iter().copied().map(Datum::Int).collect())
}

fn rows(data: usize) -> Vec<Vec<i64>> {
    if data == 0 {
        vec![vec![10, 20], vec![30, 40]]
    } else {
        vec![vec![-4, 7], vec![9, -2]]
    }
}

fn matrix(rows: &[Vec<i64>]) -> Datum {
    Datum::List(rows.iter().map(|row| list(row)).collect())
}

fn snapshot(flag: bool, index: usize, data: usize) -> Case {
    let original = rows(data);
    let replacement = if flag { 101 } else { 201 } + data as i64 * 5;
    let mut updated = original.clone();
    updated[index] = vec![replacement, replacement + 1];
    let expected = Observation {
        value: Datum::Tuple(vec![matrix(&original), matrix(&updated)]),
        closed: Vec::new(),
    };
    let mut code = vec![
        Op::Int(2, index as i64),
        Op::Load(
            3,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Assign(
            4,
            Operand {
                place: Place {
                    root: Root::Local(3),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::JumpIfFalse(1, 9),
        Op::Int(5, 101 + data as i64 * 5),
        Op::Int(6, 102 + data as i64 * 5),
        Op::List(7, 5, 2),
        Op::WritePath(
            Place {
                root: Root::Local(3),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(7),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Jump(13),
        Op::Int(5, 201 + data as i64 * 5),
        Op::Int(6, 202 + data as i64 * 5),
        Op::List(7, 5, 2),
        Op::WritePath(
            Place {
                root: Root::Local(3),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(7),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
    ];
    code.extend([
        Op::Load(
            5,
            Operand {
                place: Place {
                    root: Root::Local(4),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Load(
            6,
            Operand {
                place: Place {
                    root: Root::Local(3),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Tuple(8, 5, 2),
        Op::Return(8),
    ]);
    Case {
        name: format!("snapshot-{flag}-{index}-{data}"),
        family: "snapshot",
        inputs: vec![matrix(&original), Datum::Bool(flag)],
        expected,
        program: program(9, 2, code, vec![vec![Proj::Index(2)]]),
    }
}

fn transfers(index: usize, data: usize) -> Case {
    let original = rows(data);
    let mut selected = original[index].clone();
    selected[0] = 50 + data as i64;
    Case {
        name: format!("transfers-{index}-{data}"),
        family: "transfers",
        inputs: vec![matrix(&original)],
        expected: Observation {
            value: Datum::Some(Box::new(list(&selected))),
            closed: Vec::new(),
        },
        program: program(
            14,
            1,
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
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
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Load(
                    4,
                    Operand {
                        place: Place {
                            root: Root::Local(3),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Int(5, index as i64),
                Op::ReadPath(
                    6,
                    Operand {
                        place: Place {
                            root: Root::Local(4),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Int(7, 50 + data as i64),
                Op::Int(8, 0),
                Op::WritePath(
                    Place {
                        root: Root::Local(6),
                        path: 1,
                    },
                    Operand {
                        place: Place {
                            root: Root::Local(7),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Assign(
                    9,
                    Operand {
                        place: Place {
                            root: Root::Local(6),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Int(10, 999),
                Op::Tuple(11, 9, 2),
                Op::Load(
                    12,
                    Operand {
                        place: Place {
                            root: Root::Local(11),
                            path: 2,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Some(
                    13,
                    Operand {
                        place: Place {
                            root: Root::Local(12),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(13),
            ],
            vec![
                vec![Proj::Index(5)],
                vec![Proj::Index(8)],
                vec![Proj::Field(0)],
            ],
        ),
    }
}

fn projection_owner(replaced: bool, index: usize) -> Case {
    let original = rows(0);
    let mut code = vec![
        Op::Load(
            2,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Int(3, index as i64),
    ];
    if replaced {
        code.push(Op::Store(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ));
    }
    code.extend([
        Op::ReadPath(
            4,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Return(4),
    ]);
    Case {
        name: format!("projection-{replaced}-{index}"),
        family: if replaced { "replaced" } else { "stable" },
        inputs: vec![matrix(&original), matrix(&rows(1))],
        expected: Observation {
            value: list(&original[index]),
            closed: Vec::new(),
        },
        program: program(5, 2, code, vec![vec![Proj::Index(3)]]),
    }
}

#[test]
fn a_snapshot_used_after_owner_replacement_is_never_a_projection_borrow() {
    let original = rows(0);
    let inputs = vec![matrix(&original), matrix(&rows(1))];
    let expected = Observation {
        value: list(&original[0]),
        closed: Vec::new(),
    };
    let mut program = program(
        6,
        2,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Int(3, 0),
            Op::ReadPath(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Store(
                Place {
                    root: Root::Local(0),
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
            Op::ReadPath(
                5,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(5),
        ],
        vec![vec![Proj::Index(3)]],
    );
    crate::vm::verify::verify(&program).expect("valid snapshot input");
    let before = reference::run(&decode(&program).unwrap(), 6, &inputs).unwrap();
    assert_eq!(before.observation, expected);
    super::optimize(&mut program);
    crate::vm::verify::verify(&program).expect("valid optimized snapshot");
    let after = reference::run(&decode(&program).unwrap(), 6, &inputs).unwrap();
    assert_eq!(after.observation, expected);
    assert!(after.borrowed.is_empty());
}

fn diamond(flag: bool, inverted: bool) -> Case {
    let left = list(&[101, 102]);
    let right = list(&[201, 202]);
    let (branch, fallthrough, target) = if inverted {
        (Op::JumpIfTrue(2, 5), 4, 3)
    } else {
        (Op::JumpIfFalse(2, 5), 3, 4)
    };
    Case {
        name: format!("diamond-{flag}-{inverted}"),
        family: "diamond",
        expected: Observation {
            value: if flag { left.clone() } else { right.clone() },
            closed: Vec::new(),
        },
        inputs: vec![left, right, Datum::Bool(flag)],
        program: program(
            6,
            3,
            vec![
                Op::Load(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Load(
                    4,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                branch,
                Op::Assign(
                    5,
                    Operand {
                        place: Place {
                            root: Root::Local(fallthrough),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(5),
                Op::Assign(
                    5,
                    Operand {
                        place: Place {
                            root: Root::Local(target),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(5),
            ],
            Vec::new(),
        ),
    }
}

fn cleanup(flag: bool, reverse: bool) -> Case {
    let acquisition = if reverse { [1, 0] } else { [0, 1] };
    let mut program = program(
        10,
        4,
        vec![
            Op::Assign(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(acquisition[0]),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                5,
                Operand {
                    place: Place {
                        root: Root::Local(acquisition[1]),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Load(
                6,
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Unit(9),
            Op::JumpIfFalse(2, 9),
            Op::Int(7, 11),
            Op::Tuple(8, 6, 2),
            Op::Cleanup(9, 1),
            Op::Return(8),
            Op::Int(7, 22),
            Op::Tuple(8, 6, 2),
            Op::Cleanup(9, 1),
            Op::Return(8),
        ],
        Vec::new(),
    );
    program.bodies[0].params[0].ownership = crate::vm::code::OwnershipClass::Linear;
    program.bodies[0].params[1].ownership = crate::vm::code::OwnershipClass::Linear;
    program.bodies[0].params[2].ownership = crate::vm::code::OwnershipClass::None;
    program.bodies[0].result_ownership[0] = crate::vm::code::OwnershipClass::Linear;
    program.bodies[0].result_ownership[1] = crate::vm::code::OwnershipClass::Linear;
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: [5, 4]
            .into_iter()
            .map(|slot| CleanupDrop {
                slot,
                moved: Vec::new(),
            })
            .collect(),
        kind: PlanKind::Scope,
    });
    for slots in [vec![1, 0], vec![4, acquisition[1]]] {
        program.cleanups.push(CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: slots
                .into_iter()
                .map(|slot| CleanupDrop {
                    slot,
                    moved: Vec::new(),
                })
                .collect(),
            kind: PlanKind::Scope,
        });
    }
    let mut pending = program.cleanups[1].clone();
    pending.kind = PlanKind::PendingCall { resume: 0 };
    program.cleanups.push(pending);
    program.bodies[0].unwind = vec![2, 3, 1, 1, 1, 1, 1, 4, 0, 1, 1, 4, 0];
    Case {
        name: format!("cleanup-{flag}-{reverse}"),
        family: "cleanup",
        inputs: vec![
            Datum::Resource(101),
            Datum::Resource(202),
            Datum::Bool(flag),
            list(&[7, 8]),
        ],
        expected: Observation {
            value: Datum::Tuple(vec![list(&[7, 8]), Datum::Int(if flag { 11 } else { 22 })]),
            closed: if reverse {
                vec![101, 202]
            } else {
                vec![202, 101]
            },
        },
        program,
    }
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for flag in [false, true] {
        for index in 0..2 {
            for data in 0..2 {
                cases.push(snapshot(flag, index, data));
            }
        }
    }
    for index in 0..2 {
        for data in 0..2 {
            cases.push(transfers(index, data));
        }
        for replaced in [false, true] {
            cases.push(projection_owner(replaced, index));
        }
    }
    for flag in [false, true] {
        for alternate in [false, true] {
            cases.push(diamond(flag, alternate));
            cases.push(cleanup(flag, alternate));
        }
    }
    cases
}

fn decode(program: &Program) -> Result<Vec<Instruction>, String> {
    let selector = |path: u32| match program.paths[path as usize].as_slice() {
        [Proj::Field(field)] => Ok(Selector::Field(*field as usize)),
        [Proj::Index(register)] => Ok(Selector::Index(*register as usize)),
        _ => Err("path outside selected oracle subset".to_string()),
    };
    program.bodies[0]
        .code
        .iter()
        .map(|op| {
            Ok(match *op {
                Op::Int(dst, value) => Instruction::Literal(dst as usize, Datum::Int(value)),
                Op::Bool(dst, value) => Instruction::Literal(dst as usize, Datum::Bool(value)),
                Op::Unit(dst) => Instruction::Literal(dst as usize, Datum::Unit),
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
                        mode: OperandMode::Copy,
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
                ) => Instruction::Copy(dst as usize, src as usize),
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
                ) => Instruction::Move(dst as usize, src as usize),
                Op::Release(register) => Instruction::Release(register as usize),
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(owner),
                                path: 0,
                            },
                        mode: OperandMode::Borrow,
                    },
                ) => Instruction::Borrow(dst as usize, owner as usize),
                Op::List(dst, start, count) => Instruction::Pack(
                    dst as usize,
                    start as usize,
                    count as usize,
                    Aggregate::List,
                ),
                Op::Tuple(dst, start, count) => Instruction::Pack(
                    dst as usize,
                    start as usize,
                    count as usize,
                    Aggregate::Tuple,
                ),
                Op::Some(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) => Instruction::Some(
                    dst as usize,
                    src as usize,
                    matches!(
                        op,
                        Op::Some(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            }
                        )
                    ),
                ),
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) if path != 0 => Instruction::Project(
                    dst as usize,
                    src as usize,
                    selector(path)?,
                    matches!(
                        op,
                        Op::Load(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            }
                        )
                    ),
                ),
                Op::ReadPath(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) => Instruction::Project(
                    dst as usize,
                    src as usize,
                    selector(path)?,
                    matches!(
                        op,
                        Op::ReadPath(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            }
                        )
                    ),
                ),
                Op::WritePath(
                    Place {
                        root: Root::Local(root),
                        path,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) => Instruction::Write(
                    root as usize,
                    selector(path)?,
                    src as usize,
                    matches!(
                        op,
                        Op::WritePath(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            }
                        )
                    ),
                ),
                Op::Jump(target) => Instruction::Jump(target as usize),
                Op::JumpIfFalse(register, target) | Op::JumpIfTrue(register, target) => {
                    Instruction::Branch(
                        register as usize,
                        matches!(op, Op::JumpIfTrue(..)),
                        target as usize,
                    )
                }
                Op::Cleanup(scratch, plan) => {
                    let owners = &program.cleanups[plan as usize].entries;
                    if owners.iter().any(|owner| !owner.moved.is_empty()) {
                        return Err("partial cleanup outside selected oracle subset".into());
                    }
                    Instruction::Cleanup(
                        scratch as usize,
                        owners.iter().map(|owner| owner.slot as usize).collect(),
                    )
                }
                Op::Return(register) => Instruction::Return(register as usize),
                _ => return Err(format!("opcode outside selected oracle subset: {op:?}")),
            })
        })
        .collect()
}

fn datum_json(value: &Datum) -> Json {
    match value {
        Datum::Unit => json!({"unit": true}),
        Datum::Bool(value) => json!({"bool": value}),
        Datum::Int(value) => json!({"int": value}),
        Datum::List(items) => json!({"list": items.iter().map(datum_json).collect::<Vec<_>>()}),
        Datum::Tuple(items) => json!({"tuple": items.iter().map(datum_json).collect::<Vec<_>>()}),
        Datum::Some(value) => json!({"some": datum_json(value)}),
        Datum::Resource(id) => json!({"resource": id}),
    }
}

fn observation_json(observation: &Observation) -> Json {
    json!({"value": datum_json(&observation.value), "closed": observation.closed})
}

fn run_json(run: &Run) -> Json {
    json!({
        "observation": observation_json(&run.observation),
        "visited": run.visited, "releases": run.releases, "borrowed": run.borrowed,
        "claimsCreated": run.claims_created, "claimsRetired": run.claims_retired,
    })
}

fn retain(name: &str, value: &Json) {
    if let Some(directory) = std::env::var_os("WIZZY_MEMORY_ORACLE_RECORD") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).expect("create oracle record directory");
        let mut bytes = serde_json::to_vec_pretty(value).expect("serialize oracle record");
        bytes.push(b'\n');
        std::fs::write(directory.join(name), bytes).expect("write oracle record");
    }
}

#[test]
fn ownership_pass_preserves_independent_values_and_cleanup() {
    let cases = cases();
    let expected = cases.iter().map(|case| json!({
        "case": case.name, "family": case.family,
        "inputs": case.inputs.iter().map(datum_json).collect::<Vec<_>>(),
        "expected": observation_json(&case.expected),
        "beforeCode": format!("{:?}", case.program.bodies[0].code),
        "beforeReference": format!("{:?}", decode(&case.program).expect("selected opcodes")),
    })).collect::<Vec<_>>();
    retain("expected-before.json", &json!(expected));
    let mut records = Vec::new();
    let mut families = BTreeMap::new();
    let mut transfers = BTreeSet::new();
    let mut edge_directions = BTreeSet::new();
    for mut case in cases {
        *families.entry(case.family).or_insert(0) += 1;
        crate::vm::verify::verify(&case.program).expect("baseline structure");
        let registers = case.program.bodies[0].registers as usize;
        let before_code = case.program.bodies[0].code.clone();
        let before = reference::run(&decode(&case.program).unwrap(), registers, &case.inputs)
            .unwrap_or_else(|error| panic!("{} baseline: {error}", case.name));
        assert_eq!(before.observation, case.expected, "{} baseline", case.name);
        super::optimize(&mut case.program);
        crate::vm::verify::verify(&case.program).expect("optimized structure");
        let after_code = &case.program.bodies[0].code;
        assert_ne!(&before_code, after_code, "{} exercises the pass", case.name);
        let after_reference = decode(&case.program).expect("selected optimized opcodes");
        let after = reference::run(&after_reference, registers, &case.inputs)
            .unwrap_or_else(|error| panic!("{} optimized: {error}", case.name));
        records.push(json!({
            "case": case.name, "before": run_json(&before), "after": run_json(&after),
            "afterCode": format!("{after_code:?}"),
            "afterReference": format!("{after_reference:?}"),
        }));
        retain("observations.json", &json!(records));
        assert_eq!(after.observation, case.expected, "{} optimized", case.name);
        for &pc in &after.visited {
            let family = match after_code[pc] {
                Op::Assign(
                    _,
                    Operand {
                        mode: OperandMode::Move,
                        ..
                    },
                ) => Some("Move"),
                Op::Load(
                    _,
                    Operand {
                        place: Place { path, .. },
                        mode: OperandMode::Move,
                    },
                ) if path != 0 => Some("MoveField"),
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Move,
                        ..
                    },
                ) => Some("TakeLoad"),
                Op::Store(
                    _,
                    Operand {
                        mode: OperandMode::Move,
                        ..
                    },
                ) => Some("TakeStore"),
                Op::ReadPath(
                    _,
                    Operand {
                        mode: OperandMode::Copy,
                        ..
                    },
                ) => Some("ReadPath"),
                Op::WritePath(
                    _,
                    Operand {
                        mode: OperandMode::Move,
                        ..
                    },
                ) => Some("TakeWritePath"),
                Op::Some(
                    _,
                    Operand {
                        mode: OperandMode::Move,
                        ..
                    },
                ) => Some("TakeSome"),
                _ => None,
            };
            if case.family == "transfers" {
                transfers.extend(family);
            }
        }
        if case.family == "stable" {
            assert_eq!(after.borrowed.len(), 1);
        } else if case.family == "replaced" {
            assert!(after.borrowed.is_empty());
        } else if case.family == "diamond" {
            for (pc, op) in after_code.iter().enumerate() {
                if let Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) = *op {
                    for (direction, successor) in
                        [("fallthrough", pc + 1), ("target", target as usize)]
                    {
                        assert!(matches!(after_code[successor], Op::Release(_)));
                        if after.visited.contains(&successor) {
                            edge_directions.insert(direction);
                        }
                    }
                }
            }
        }
    }
    assert_eq!(records.len(), 24);
    assert_eq!(
        families,
        BTreeMap::from([
            ("snapshot", 8),
            ("transfers", 4),
            ("stable", 2),
            ("replaced", 2),
            ("diamond", 4),
            ("cleanup", 4)
        ])
    );
    assert_eq!(
        transfers,
        BTreeSet::from([
            "Move",
            "TakeLoad",
            "TakeStore",
            "ReadPath",
            "TakeWritePath",
            "MoveField",
            "TakeSome"
        ])
    );
    assert_eq!(edge_directions, BTreeSet::from(["fallthrough", "target"]));
    retain(
        "coverage.json",
        &json!({"pairs": 24, "families": families, "executedTransferFamilies": transfers, "executedReleaseEdges": edge_directions, "constructorWindows": "disjoint", "runtimeExecutionOfConstructedBytecode": false}),
    );
}

#[test]
fn reference_snapshot_and_whole_owner_cleanup_have_direct_anchors() {
    let snapshot = reference::run(
        &[
            Instruction::Copy(1, 0),
            Instruction::Literal(2, Datum::Int(0)),
            Instruction::Literal(3, Datum::Int(9)),
            Instruction::Write(0, Selector::Index(2), 3, false),
            Instruction::Copy(2, 0),
            Instruction::Pack(4, 1, 2, Aggregate::Tuple),
            Instruction::Return(4),
        ],
        5,
        &[list(&[1, 2])],
    )
    .expect("valid snapshot anchor");
    assert_eq!(
        snapshot.observation,
        Observation {
            value: Datum::Tuple(vec![list(&[1, 2]), list(&[9, 2])]),
            closed: vec![]
        }
    );
    let cleanup = reference::run(
        &[
            Instruction::Move(2, 0),
            Instruction::Move(3, 1),
            Instruction::Literal(4, Datum::Unit),
            Instruction::Cleanup(4, vec![3, 2]),
            Instruction::Return(4),
        ],
        5,
        &[Datum::Resource(7), Datum::Resource(8)],
    )
    .expect("valid whole-owner cleanup anchor");
    assert_eq!(
        cleanup.observation,
        Observation {
            value: Datum::Unit,
            closed: vec![8, 7]
        }
    );
}

#[test]
fn cleanup_initializes_its_callback_scratch_only_when_a_close_runs() {
    let closed = reference::run(
        &[
            Instruction::Move(1, 0),
            Instruction::Cleanup(2, vec![1]),
            Instruction::Return(2),
        ],
        3,
        &[Datum::Resource(7)],
    )
    .expect("a close publishes its scratch result");
    assert_eq!(
        closed.observation,
        Observation {
            value: Datum::Unit,
            closed: vec![7]
        }
    );
    assert!(
        reference::run(
            &[Instruction::Cleanup(0, vec![]), Instruction::Return(0)],
            1,
            &[]
        )
        .is_err()
    );
}
