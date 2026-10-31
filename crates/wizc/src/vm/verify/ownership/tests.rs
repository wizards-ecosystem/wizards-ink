use super::super::*;
use crate::check::types::ModuleId;
use crate::span::Span;
use crate::vm::code::{CleanupDrop, OwnershipClass as Class, ParamDecl};

fn fixture(
    code: Vec<Op>,
    classes: Vec<Class>,
    parameters: Vec<ParamDecl>,
    registers: u32,
) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "ownership".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: parameters,
            captures: Vec::new(),
            registers,
            scalar: vec![false; registers as usize],
            scalar_types: vec![None; registers as usize],
            scalar_results: vec![None; code.len()],
            result_scalar: None,
            result_ownership: classes,
            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

#[test]
fn independently_rejects_copy_of_a_linear_parameter() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Copy)),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear,
        }],
        2,
    );
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    });
    program.bodies[0].unwind = vec![1, 1];
    let error = ownership::verify(&program).unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(0),
            invariant: "a linear payload is never copied"
        }
    ));
}

fn owner_plan(program: &mut Program, owners: &[(u32, Vec<Vec<u32>>)]) -> u32 {
    let index = program.cleanups.len() as u32;
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: owners
            .iter()
            .map(|(slot, moved)| CleanupDrop {
                slot: *slot,
                moved: moved.clone(),
            })
            .collect(),
        kind: PlanKind::Scope,
    });
    index
}

fn linear_parameter() -> Vec<ParamDecl> {
    vec![ParamDecl {
        mode: ParamMode::ByValue,
        ownership: Class::Linear,
    }]
}

fn pending_plan(program: &mut Program, active: u32, resume: u32) -> u32 {
    let mut plan = program.cleanups[active as usize].clone();
    plan.kind = PlanKind::PendingCall { resume };
    let index = program.cleanups.len() as u32;
    program.cleanups.push(plan);
    index
}

fn refusal(program: &Program, pc: u32, invariant: &'static str) {
    assert_eq!(
        ownership::verify(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant
        })
    );
}

#[test]
fn whole_transfer_changes_the_independent_unwind_owner() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None],
        linear_parameter(),
        2,
    );
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(1, vec![])]);
    program.bodies[0].unwind = vec![before, after];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].unwind[1] = before;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].unwind[1] = 0;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn a_retiring_argument_is_claimed_only_as_retiring() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None],
        linear_parameter(),
        2,
    );
    program.bodies[0].retires_argument = true;
    let mut retiring = |reg| {
        program.cleanups.push(CleanupPlan {
            retiring: Some(reg),
            ..CleanupPlan::EMPTY_SCOPE
        });
        program.cleanups.len() as u32 - 1
    };
    let (before, after) = (retiring(0), retiring(1));
    program.bodies[0].unwind = vec![before, after];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].unwind[1] = owner_plan(&mut program, &[(1, vec![])]);
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].unwind[1] = 0;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].unwind[1] = before;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn cleanup_is_required_for_a_surviving_linear_residue() {
    let mut program = fixture(
        vec![Op::Unit(1), Op::Return(1)],
        vec![Class::None, Class::None],
        linear_parameter(),
        2,
    );
    let live = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].unwind = vec![live, live];
    refusal(
        &program,
        1,
        "linear ownership is explicitly disposed exactly once",
    );
    program.bodies[0].code.insert(1, Op::Cleanup(2, live));
    program.bodies[0].result_ownership.insert(1, Class::None);
    program.bodies[0].unwind = vec![live, live, 0];
    program.bodies[0].unwind[1] = pending_plan(&mut program, live, 0);
    program.bodies[0].registers = 3;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[1] = Op::Release(0);
    refusal(
        &program,
        1,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn constant_partial_move_keeps_an_exact_linear_root_obligation() {
    let mut program = fixture(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(2, 0),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None, Class::None],
        linear_parameter(),
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    let residue = owner_plan(&mut program, &[(0, vec![vec![0]])]);
    let selected = owner_plan(&mut program, &[(1, vec![])]);
    program.bodies[0].code[1] = Op::Cleanup(2, residue);
    program.bodies[0].unwind = vec![before, after, selected];
    program.bodies[0].unwind[1] = pending_plan(&mut program, after, selected);
    assert_eq!(ownership::verify(&program), Ok(()));
    let valid = program.bodies[0].code[0];
    if let Op::Load(_, source) = &mut program.bodies[0].code[0] {
        source.mode = OperandMode::Copy;
    }
    refusal(&program, 0, "a linear payload is never copied");
    program.bodies[0].code[0] = valid;
    let active = program.bodies[0].unwind[1] as usize;
    program.cleanups[active].entries[0].moved.clear();
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn moved_scalar_is_distinct_from_an_initialized_none_payload() {
    let mut program = fixture(
        vec![
            Op::Unit(0),
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Assign(2, Operand::local(0, OperandMode::Copy)),
            Op::Return(1),
        ],
        vec![Class::None; 4],
        vec![],
        3,
    );
    refusal(&program, 2, "ownership reads an available place");
    program.bodies[0].code[2] = Op::Unit(0);
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn branch_cannot_hide_a_linear_transfer() {
    let mut program = fixture(
        vec![
            Op::Bool(1, true),
            Op::JumpIfFalse(1, 4),
            Op::Assign(2, Operand::local(0, OperandMode::Move)),
            Op::Jump(4),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        4,
    );
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(2, vec![])]);
    program.bodies[0].unwind = vec![before, before, before, after, before, before];
    refusal(
        &program,
        4,
        "linear ownership agrees at every control-flow join",
    );
}

#[test]
fn source_lowering_is_checked_on_both_sides_of_optimization() {
    let source = "fn main() uses io {\nlet x = [1, 2]\nprint(\"{x}\")\n}\n";
    let module = crate::project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = super::super::super::compile(&checked, &units).unwrap();
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn prelude_declarations_have_preoperation_cleanup_claims() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}\n".into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    super::super::super::compile(&checked, &units).unwrap();
}

#[test]
fn selected_dynamic_transfer_requires_an_exact_stable_vacancy() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![Class::None, Class::Linear, Class::None, Class::None],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Index(1)]);
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    let residue = owner_plan(&mut program, &[(0, vec![])]);
    let selected = owner_plan(&mut program, &[(2, vec![])]);
    let vacancy = Place {
        root: Root::Local(0),
        path: 1,
    };
    program.cleanups[after as usize].vacancies.push(vacancy);
    program.cleanups[residue as usize].vacancies.push(vacancy);
    program.bodies[0].code[2] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![before, before, after, selected];
    program.bodies[0].unwind[2] = pending_plan(&mut program, after, selected);
    assert_eq!(ownership::verify(&program), Ok(()));
    let active = program.bodies[0].unwind[2] as usize;
    program.cleanups[active].vacancies.clear();
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[active].vacancies.push(vacancy);
    program.cleanups[active].vacancies[0].root = Root::Local(2);
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[active].vacancies[0] = vacancy;
    program.cleanups[active].vacancies.push(vacancy);
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[active].vacancies.pop();
    program.bodies[0].code[2] = Op::Int(1, 1);
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
}

#[test]
fn consuming_cursor_retains_its_linear_residue_until_cleanup() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::IterElem(2, Operand::local(0, OperandMode::Move), 1),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![Class::None, Class::Linear, Class::None, Class::None],
        linear_parameter(),
        4,
    );
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    let residue = owner_plan(&mut program, &[(0, vec![])]);
    let selected = owner_plan(&mut program, &[(2, vec![])]);
    program.bodies[0].code[2] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![before, before, after, selected];
    program.bodies[0].unwind[2] = pending_plan(&mut program, after, selected);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Release(0);
    refusal(
        &program,
        2,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn capture_payload_moves_do_not_confuse_refillable_storage_with_ownership() {
    use crate::vm::code::{CaptureDecl, CaptureStorage};
    for storage in [CaptureStorage::Cell, CaptureStorage::Snapshot] {
        let mut program = fixture(
            vec![
                Op::Load(0, Operand::new(Root::Capture(0), OperandMode::Move)),
                Op::Load(1, Operand::new(Root::Capture(0), OperandMode::Copy)),
                Op::Return(0),
            ],
            vec![Class::Counted, Class::Counted, Class::None],
            vec![],
            2,
        );
        program.bodies[0].captures.push(CaptureDecl {
            storage,
            ownership: Class::Counted,
        });
        refusal(&program, 1, "ownership reads an available place");
        program.bodies[0].code[1] = Op::Store(
            Place {
                root: Root::Capture(0),
                path: 0,
            },
            Operand::local(0, OperandMode::Copy),
        );
        assert_eq!(ownership::verify(&program), Ok(()));
        program.bodies[0].captures[0].ownership = Class::Linear;
        program.bodies[0].code[0] = Op::Load(0, Operand::new(Root::Capture(0), OperandMode::Copy));
        assert!(matches!(
            ownership::verify(&program),
            Err(ExecutionError::InvalidBytecode {
                pc: None,
                invariant: "a linear capture moves into a register before the body runs",
                ..
            })
        ));
    }
}

#[test]
fn failed_writeback_ordinal_keeps_the_restored_prefix_only() {
    use crate::check::types::FnId;
    use crate::vm::code::Writeback;
    let parameters = vec![
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear
        };
        2
    ];
    let mut program = fixture(
        vec![
            Op::Call(4, Callee::Fn(FnId(1)), 2, 2, 1),
            Op::Cleanup(5, 0),
            Op::Unit(4),
            Op::Return(4),
        ],
        vec![Class::None; 4],
        parameters,
        6,
    );
    let both = owner_plan(&mut program, &[(0, vec![]), (1, vec![])]);
    let prefix = owner_plan(&mut program, &[(0, vec![])]);
    program.writebacks.push(vec![
        Writeback {
            param: 0,
            ownership: Class::Linear,
            source: Operand::local(0, OperandMode::Move),
            span: Span::new(0, 0),
            return_plan: 0,
        },
        Writeback {
            param: 1,
            ownership: Class::Linear,
            source: Operand::local(1, OperandMode::Move),
            span: Span::new(0, 0),
            return_plan: prefix,
        },
    ]);
    program.bodies[0].code[1] = Op::Cleanup(5, both);
    program.bodies[0].unwind = vec![both, both, 0, 0];
    program.bodies[0].unwind[0] = pending_plan(&mut program, both, 0);
    program.bodies[0].unwind[1] = pending_plan(&mut program, both, 0);
    let mut callee = fixture(
        vec![Op::Cleanup(2, both), Op::Unit(2), Op::Return(2)],
        vec![Class::None; 3],
        vec![
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::Linear
            };
            2
        ],
        3,
    )
    .bodies
    .remove(0);
    // Successful inout return preserves final parameters; caller owns their disposal.
    callee.code = vec![Op::Unit(2), Op::Return(2)];
    callee.result_ownership = vec![Class::None; 2];
    callee.unwind = vec![both; 2];
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.writebacks[1][1].return_plan = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn copy_field_seating_preserves_the_nominal_caller_owner_on_failure() {
    use crate::check::types::FnId;
    use crate::vm::code::Writeback;
    let mut program = fixture(
        vec![
            Op::Call(2, Callee::Fn(FnId(1)), 1, 1, 1),
            Op::Cleanup(3, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![Class::None; 4],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let retained = owner_plan(&mut program, &[(0, vec![])]);
    program.writebacks.push(vec![Writeback {
        param: 0,
        ownership: Class::None,
        source: Operand {
            place: Place {
                root: Root::Local(0),
                path: 1,
            },
            mode: OperandMode::Copy,
        },
        span: Span::new(0, 0),
        return_plan: retained,
    }]);
    program.bodies[0].unwind = vec![retained, retained, 0, 0];
    program.bodies[0].code[1] = Op::Cleanup(3, retained);
    program.bodies[0].unwind[1] = pending_plan(&mut program, retained, 0);
    let callee = fixture(
        vec![Op::Unit(1), Op::Return(1)],
        vec![Class::None; 2],
        vec![ParamDecl {
            mode: ParamMode::Inout,
            ownership: Class::None,
        }],
        2,
    )
    .bodies
    .remove(0);
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[1].params[0].ownership = Class::Linear;
    program.bodies[1].unwind[1] = retained;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[1].params[0].ownership = Class::None;
    program.bodies[1].unwind[1] = 0;
    program.writebacks[1][0].return_plan = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn refilling_a_constant_hole_restores_only_that_component() {
    let mut program = fixture(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(1, OperandMode::Move),
            ),
            Op::Cleanup(2, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let complete = owner_plan(&mut program, &[(0, vec![])]);
    let hole = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    program.bodies[0].unwind = vec![complete, hole, complete, 0, 0];
    program.bodies[0].code[2] = Op::Cleanup(2, complete);
    program.bodies[0].unwind[2] = pending_plan(&mut program, complete, 0);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[1] = Op::Load(
        2,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 1,
            },
            mode: OperandMode::Borrow,
        },
    );
    program.bodies[0].result_ownership[1] = Class::Linear;
    refusal(&program, 1, "ownership reads an available place");
}

#[test]
fn cleanup_handoff_checks_resume_after_selected_owners_transfer() {
    let mut program = fixture(
        vec![Op::Unit(1), Op::Cleanup(2, 1), Op::Return(1)],
        vec![Class::None; 3],
        linear_parameter(),
        3,
    );
    let active = owner_plan(&mut program, &[(0, vec![])]);
    let handoff = pending_plan(&mut program, active, 0);
    program.bodies[0].unwind = vec![active, handoff, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[handoff as usize].kind = PlanKind::PendingCall { resume: active };
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[handoff as usize].kind = PlanKind::PendingCall { resume: 0 };
    program.cleanups[handoff as usize].entries.clear();
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn consuming_iteration_backedge_preserves_the_collection_obligation() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Int(2, 2),
            Op::JumpIfIntGe(1, 2, 7),
            Op::IterElem(3, Operand::local(0, OperandMode::Move), 1),
            Op::Cleanup(4, 0),
            Op::IncrementInt(1, 2),
            Op::Jump(2),
            Op::Cleanup(4, 0),
            Op::Unit(4),
            Op::Return(4),
        ],
        vec![
            Class::None,
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        5,
    );
    let collection = owner_plan(&mut program, &[(0, vec![])]);
    let binder = owner_plan(&mut program, &[(3, vec![])]);
    let both = owner_plan(&mut program, &[(0, vec![]), (3, vec![])]);
    let binder_handoff = pending_plan(&mut program, both, collection);
    let collection_handoff = pending_plan(&mut program, collection, 0);
    program.bodies[0].code[4] = Op::Cleanup(4, binder);
    program.bodies[0].code[7] = Op::Cleanup(4, collection);
    program.bodies[0].unwind = vec![
        collection,
        collection,
        collection,
        collection,
        binder_handoff,
        collection,
        collection,
        collection_handoff,
        0,
        0,
    ];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[7] = Op::Release(0);
    refusal(
        &program,
        7,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn generic_formal_class_is_a_conservative_boundary_not_a_whole_move_fact() {
    use crate::check::types::FnId;
    let mut program = fixture(
        vec![Op::Call(1, Callee::Fn(FnId(1)), 0, 1, 0), Op::Return(1)],
        vec![Class::None; 2],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::None,
        }],
        2,
    );
    let formal = owner_plan(&mut program, &[(0, vec![])]);
    let handoff = pending_plan(&mut program, formal, 0);
    let mut callee = fixture(
        vec![Op::Cleanup(1, formal), Op::Unit(1), Op::Return(1)],
        vec![Class::None; 3],
        linear_parameter(),
        2,
    )
    .bodies
    .remove(0);
    callee.unwind = vec![handoff, 0, 0];
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].params[0].ownership = Class::Linear;
    program.bodies[0].unwind[0] = handoff;
    program.bodies[1].params[0].ownership = Class::Counted;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn overwritten_consuming_cursor_cannot_authorize_another_take() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::IterElem(2, Operand::local(0, OperandMode::Move), 1),
            Op::Release(2),
            Op::Int(1, 0),
            Op::IterElem(2, Operand::local(0, OperandMode::Move), 1),
            Op::Return(2),
        ],
        vec![
            Class::None,
            Class::Counted,
            Class::None,
            Class::None,
            Class::Counted,
            Class::None,
        ],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        3,
    );
    refusal(&program, 4, "ownership reads an available place");
    program.bodies[0].code[3] = Op::IncrementInt(1, 4);
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn retained_block_state_slots_do_not_scale_with_straight_line_instruction_count() {
    for instructions in [10, 10_000] {
        let mut code = vec![Op::Unit(0); instructions];
        code.push(Op::Return(0));
        let program = fixture(code, vec![Class::None; instructions + 1], vec![], 2);
        assert_eq!(ownership::block_state_slot_cells(&program), Ok(4));
    }
}

#[test]
fn nominal_decomposition_consumes_a_linear_owner_and_uses_declared_product_class() {
    let mut program = fixture(
        vec![
            Op::Decompose(1, Operand::local(0, OperandMode::Move), 0),
            Op::Return(1),
        ],
        vec![Class::Counted, Class::None],
        linear_parameter(),
        2,
    );
    program.decompositions.push(crate::vm::code::Decomposition {
        nominal: crate::check::types::StructId(0),
        fields: vec![Class::None, Class::Counted],
    });
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].unwind[0] = owner;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].params[0].ownership = Class::Counted;
    program.bodies[0].unwind[0] = 0;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
    program.bodies[0].params[0].ownership = Class::Linear;
    program.bodies[0].unwind[0] = owner;
    program.bodies[0].result_ownership[0] = Class::None;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn constructor_windows_transfer_each_owner_and_cannot_erase_a_linear_child() {
    let mut program = fixture(
        vec![Op::Tuple(2, 0, 2), Op::Return(2)],
        vec![Class::Linear, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            },
        ],
        3,
    );
    let input = owner_plan(&mut program, &[(0, vec![])]);
    let output = owner_plan(&mut program, &[(2, vec![])]);
    program.bodies[0].unwind = vec![input, output];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].result_ownership[0] = Class::Counted;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
    program.bodies[0].result_ownership[0] = Class::Linear;
    program.bodies[0].code[1] = Op::Return(0);
    refusal(&program, 1, "ownership reads an available place");
}

#[test]
fn moving_every_constant_sibling_still_leaves_a_structural_cleanup_obligation() {
    let mut program = fixture(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 2,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(3, 0),
            Op::Tuple(4, 1, 2),
            Op::Return(4),
        ],
        vec![
            Class::Linear,
            Class::Linear,
            Class::None,
            Class::Linear,
            Class::None,
        ],
        linear_parameter(),
        5,
    );
    program
        .paths
        .extend([vec![Proj::Field(0)], vec![Proj::Field(1)]]);
    let initial = owner_plan(&mut program, &[(0, vec![])]);
    let first = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    let all = owner_plan(
        &mut program,
        &[(0, vec![vec![0], vec![1]]), (1, vec![]), (2, vec![])],
    );
    let residue = owner_plan(&mut program, &[(0, vec![vec![0], vec![1]])]);
    let children = owner_plan(&mut program, &[(1, vec![]), (2, vec![])]);
    let handoff = pending_plan(&mut program, all, children);
    let output = owner_plan(&mut program, &[(4, vec![])]);
    program.bodies[0].code[2] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![initial, first, handoff, children, output];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Release(0);
    refusal(
        &program,
        2,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn exact_dynamic_refill_removes_the_vacancy_and_consumes_the_selected_owner() {
    let selected = Place {
        root: Root::Local(0),
        path: 1,
    };
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Load(
                2,
                Operand {
                    place: selected,
                    mode: OperandMode::Move,
                },
            ),
            Op::WritePath(selected, Operand::local(2, OperandMode::Move)),
            Op::Cleanup(3, 0),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Index(1)]);
    let whole = owner_plan(&mut program, &[(0, vec![])]);
    let split = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    program.cleanups[split as usize].vacancies.push(selected);
    let handoff = pending_plan(&mut program, whole, 0);
    program.bodies[0].code[3] = Op::Cleanup(3, whole);
    program.bodies[0].unwind = vec![whole, whole, split, handoff, 0, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[handoff as usize].vacancies.push(selected);
    refusal(
        &program,
        3,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[handoff as usize].vacancies.clear();
    program.bodies[0].code[5] = Op::Return(2);
    refusal(&program, 5, "ownership reads an available place");
}

#[test]
fn a_linear_field_write_requires_prior_transfer_of_its_old_owner() {
    let field = Place {
        root: Root::Local(0),
        path: 1,
    };
    let mut program = fixture(
        vec![
            Op::Load(
                2,
                Operand {
                    place: field,
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(3, 0),
            Op::WritePath(field, Operand::local(1, OperandMode::Move)),
            Op::Return(0),
        ],
        vec![Class::Linear, Class::None, Class::None, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear
            };
            2
        ],
        4,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let initial = owner_plan(&mut program, &[(0, vec![]), (1, vec![])]);
    let split = owner_plan(
        &mut program,
        &[(0, vec![vec![0]]), (1, vec![]), (2, vec![])],
    );
    let old = owner_plan(&mut program, &[(2, vec![])]);
    let remaining = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    let handoff = pending_plan(&mut program, split, remaining);
    let restored = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].code[1] = Op::Cleanup(3, old);
    program.bodies[0].unwind = vec![initial, handoff, remaining, restored];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code = vec![
        Op::WritePath(field, Operand::local(1, OperandMode::Move)),
        Op::Return(0),
    ];
    program.bodies[0].result_ownership = vec![Class::None; 2];
    program.bodies[0].unwind = vec![initial, restored];
    refusal(
        &program,
        0,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn normal_cleanup_preserves_a_vacancy_on_a_retained_root() {
    let vacancy = Place {
        root: Root::Local(0),
        path: 1,
    };
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Load(
                2,
                Operand {
                    place: vacancy,
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(3, 0),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Index(1)]);
    let whole = owner_plan(&mut program, &[(0, vec![])]);
    let split = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    program.cleanups[split as usize].vacancies.push(vacancy);
    let metadata = owner_plan(&mut program, &[]);
    program.cleanups[metadata as usize].vacancies.push(vacancy);
    let keep = pending_plan(&mut program, split, split);
    let residue = owner_plan(&mut program, &[(0, vec![])]);
    let selected = owner_plan(&mut program, &[(2, vec![])]);
    let retire = pending_plan(&mut program, split, selected);
    program.bodies[0].code[2] = Op::Cleanup(3, metadata);
    program.bodies[0].code[3] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![whole, whole, keep, retire, selected];
    assert_eq!(ownership::verify(&program), Ok(()));
    let missing = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    program.cleanups[keep as usize].kind = PlanKind::PendingCall { resume: missing };
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
}

#[test]
fn raw_entry_parameter_protection_does_not_exempt_later_or_trapping_instructions() {
    let mut program = fixture(
        vec![Op::Unit(1), Op::Return(0)],
        vec![Class::None; 2],
        linear_parameter(),
        2,
    );
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].unwind = vec![0, owner];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].unwind[1] = 0;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].code = vec![Op::Panic(0)];
    program.bodies[0].result_ownership = vec![Class::None];
    program.bodies[0].unwind = vec![owner];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].unwind[0] = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn tuple_delivery_uses_selected_classes_and_retains_the_rhs_residue() {
    let mut program = fixture(
        vec![
            Op::TupleWrite(Root::Local(1), 0, 0, 1, Class::None),
            Op::TupleWrite(Root::Local(2), 0, 0, 2, Class::Counted),
            Op::TupleWrite(Root::Local(3), 0, 0, 3, Class::Linear),
            Op::Cleanup(5, 0),
            Op::Tuple(4, 1, 3),
            Op::Return(4),
        ],
        vec![
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
        ],
        linear_parameter(),
        6,
    );
    program.paths.extend([
        vec![Proj::Field(0)],
        vec![Proj::Field(1)],
        vec![Proj::Field(2)],
    ]);
    let initial = owner_plan(&mut program, &[(0, vec![])]);
    let first = owner_plan(&mut program, &[(0, vec![vec![0]])]);
    let second = owner_plan(&mut program, &[(0, vec![vec![0], vec![1]])]);
    let residue = owner_plan(&mut program, &[(0, vec![vec![0], vec![1], vec![2]])]);
    let all = owner_plan(
        &mut program,
        &[(0, vec![vec![0], vec![1], vec![2]]), (3, vec![])],
    );
    let selected = owner_plan(&mut program, &[(3, vec![])]);
    let handoff = pending_plan(&mut program, all, selected);
    let output = owner_plan(&mut program, &[(4, vec![])]);
    program.bodies[0].code[3] = Op::Cleanup(5, residue);
    program.bodies[0].unwind = vec![initial, first, second, handoff, selected, output];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[handoff as usize]
        .entries
        .push(CleanupDrop {
            slot: 5,
            moved: vec![],
        });
    refusal(
        &program,
        3,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[handoff as usize].entries.pop();
    program.bodies[0].code[0] = Op::TupleWrite(Root::Local(1), 0, 0, 0, Class::Counted);
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn a_join_cannot_weaken_a_borrowed_linear_payload_to_counted() {
    let mut program = fixture(
        vec![
            Op::Bool(1, true),
            Op::JumpIfFalse(1, 4),
            Op::Load(2, Operand::local(0, OperandMode::Borrow)),
            Op::Jump(5),
            Op::Str(2, 0),
            Op::Assign(3, Operand::local(2, OperandMode::Copy)),
            Op::Cleanup(4, 0),
            Op::Return(3),
        ],
        vec![
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::Counted,
            Class::Counted,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        5,
    );
    program.strings.push("counted".into());
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    let handoff = pending_plan(&mut program, owner, 0);
    program.bodies[0].code[6] = Op::Cleanup(4, owner);
    program.bodies[0].unwind = vec![owner; 8];
    program.bodies[0].unwind[6] = handoff;
    program.bodies[0].unwind[7] = 0;
    refusal(&program, 5, "a linear payload is never copied");
    program.bodies[0].code[5] = Op::Unit(3);
    program.bodies[0].result_ownership[5] = Class::None;
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn scalar_writeback_ordinals_do_not_shift_the_restored_linear_prefix() {
    use crate::check::types::FnId;
    use crate::vm::code::Writeback;
    let parameters = vec![
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::None,
        },
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear,
        },
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear,
        },
    ];
    let mut program = fixture(
        vec![
            Op::Call(3, Callee::Fn(FnId(1)), 0, 3, 1),
            Op::Cleanup(4, 0),
            Op::Return(3),
        ],
        vec![Class::None; 3],
        parameters,
        5,
    );
    let all = owner_plan(&mut program, &[(1, vec![]), (2, vec![])]);
    let prefix = owner_plan(&mut program, &[(1, vec![])]);
    let handoff = pending_plan(&mut program, all, 0);
    program.writebacks.push(vec![
        Writeback {
            param: 0,
            source: Operand::local(0, OperandMode::Copy),
            ownership: Class::None,
            span: Span::new(0, 0),
            return_plan: 0,
        },
        Writeback {
            param: 1,
            source: Operand::local(1, OperandMode::Move),
            ownership: Class::Linear,
            span: Span::new(0, 0),
            return_plan: 0,
        },
        Writeback {
            param: 2,
            source: Operand::local(2, OperandMode::Move),
            ownership: Class::Linear,
            span: Span::new(0, 0),
            return_plan: prefix,
        },
    ]);
    program.bodies[0].code[1] = Op::Cleanup(4, all);
    program.bodies[0].unwind = vec![handoff, handoff, 0];
    let mut callee = fixture(
        vec![Op::Unit(3), Op::Return(3)],
        vec![Class::None; 2],
        vec![
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::None,
            },
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::Linear,
            },
        ],
        4,
    )
    .bodies
    .remove(0);
    callee.unwind = vec![all; 2];
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.writebacks[1][2].return_plan = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn map_delivery_handoff_checks_transferred_window_and_retained_owners() {
    let mut program = fixture(
        vec![Op::MapLit(3, 0, 1, false), Op::Cleanup(4, 0), Op::Return(3)],
        vec![Class::Linear, Class::None, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
        ],
        5,
    );
    let input = owner_plan(&mut program, &[(1, vec![]), (2, vec![])]);
    let retained = owner_plan(&mut program, &[(2, vec![])]);
    let after = owner_plan(&mut program, &[(2, vec![]), (3, vec![])]);
    let result = owner_plan(&mut program, &[(3, vec![])]);
    let delivery = pending_plan(&mut program, input, retained);
    let cleanup = pending_plan(&mut program, after, result);
    program.bodies[0].code[1] = Op::Cleanup(4, retained);
    program.bodies[0].unwind = vec![delivery, cleanup, result];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[delivery as usize].kind = PlanKind::PendingCall { resume: input };
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[delivery as usize].kind = PlanKind::PendingCall { resume: 0 };
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

fn source_program(source: &str) -> Program {
    let module = crate::project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    super::super::super::compile(&checked, &units).unwrap()
}

#[test]
fn source_destructuring_move_cannot_be_weakened_to_copy() {
    let mut program = source_program(
        r#"resource Token { n: Int }
struct Pair<A, B> {
    first: A
    second: B
}
fn close(t: Token) {
    match t { Token(n: _) => {} }
}
fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
    Pair(first: p.second, second: p.first)
}
fn main() {
    let q = swap_pair(Pair(first: Token(n: 1), second: Token(n: 2)))
    close(q.first)
    close(q.second)
}
"#,
    );
    let body_index = program
        .bodies
        .iter()
        .position(|body| body.name == "swap_pair")
        .unwrap();
    let pc = program.bodies[body_index]
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match op {
            Op::Load(_, source)
                if source.mode == OperandMode::Move
                    && source.place.path != 0
                    && program.bodies[body_index].result_ownership[pc] == Class::Linear =>
            {
                Some(pc)
            }
            _ => None,
        })
        .expect("resource destructuring emits a selected Move");
    let Op::Load(dst, mut source) = program.bodies[body_index].code[pc] else {
        unreachable!()
    };
    source.mode = OperandMode::Copy;
    program.bodies[body_index].code[pc] = Op::Load(dst, source);
    let expected = Err(ExecutionError::InvalidBytecode {
        body: Some(body_index as u32),
        pc: Some(pc as u32),
        invariant: "a linear payload is never copied",
    });
    assert_eq!(ownership::verify(&program), expected);
    assert_eq!(super::super::verify(&program), expected);
}

#[test]
fn source_combine_second_open_cannot_omit_its_live_resource() {
    let mut program = source_program(include_str!(
        "../../../../../../examples/v0.2/resources.wzi"
    ));
    let body_index = program
        .bodies
        .iter()
        .position(|body| body.name == "combine")
        .unwrap();
    let open = program
        .fns
        .iter()
        .position(|id| program.bodies[id.0 as usize].name == "open")
        .unwrap();
    let pc = program.bodies[body_index]
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| match op {
            Op::Call(_, Callee::Fn(id), ..) if id.0 as usize == open => Some(pc),
            _ => None,
        })
        .nth(1)
        .expect("combine opens the second ledger");
    let mut plan = program.cleanups[program.bodies[body_index].unwind[pc] as usize].clone();
    assert_eq!(
        plan.entries.len(),
        1,
        "the second open retains only ledger a"
    );
    plan.entries.clear();
    let plan_index = program.cleanups.len() as u32;
    program.cleanups.push(plan);
    program.bodies[body_index].unwind[pc] = plan_index;
    let expected = Err(ExecutionError::InvalidBytecode {
        body: Some(body_index as u32),
        pc: Some(pc as u32),
        invariant: "cleanup claims equal independently derived linear ownership",
    });
    assert_eq!(ownership::verify(&program), expected);
    assert_eq!(super::super::verify(&program), expected);
}

fn sliced_owner_fixture() -> Program {
    let mut program = fixture(
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Release(1),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![Class::Linear, Class::None, Class::None, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Counted,
            },
        ],
        4,
    );
    program.paths.push(vec![Proj::Slice(1)]);
    let root = owner_plan(&mut program, &[(0, vec![])]);
    let both = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    let result = owner_plan(&mut program, &[(2, vec![])]);
    let handoff = pending_plan(&mut program, both, result);
    program.bodies[0].code[2] = Op::Cleanup(3, root);
    program.bodies[0].unwind = vec![root, both, handoff, result];
    program
}

#[test]
fn a_slice_selector_can_expire_before_its_linear_residue_is_cleaned() {
    let mut program = sliced_owner_fixture();
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
    crate::vm::memory::optimize(&mut program);
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
}

#[test]
fn an_invalidated_slice_selector_cannot_reidentify_or_read_a_hole() {
    for refill in [false, true] {
        let mut program = sliced_owner_fixture();
        program.bodies[0].code[1] = Op::Int(1, 0);
        program.bodies[0].code[2] = if refill {
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(2, OperandMode::Move),
            )
        } else {
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Copy,
                },
            )
        };
        program.bodies[0].unwind[2] = program.bodies[0].unwind[1];
        refusal(
            &program,
            2,
            if refill {
                "linear ownership is explicitly disposed exactly once"
            } else {
                "ownership reads an available place"
            },
        );
    }
}

#[test]
fn an_abstract_slice_hole_preserves_disjoint_constant_prefixes() {
    let mut program = sliced_owner_fixture();
    program.paths[1] = vec![Proj::Field(0), Proj::Slice(1)];
    program.paths.push(vec![Proj::Field(1)]);
    program.bodies[0].code.insert(
        2,
        Op::Load(
            3,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 2,
                },
                mode: OperandMode::Copy,
            },
        ),
    );
    program.bodies[0].result_ownership.insert(2, Class::None);
    let active = program.bodies[0].unwind[1];
    program.bodies[0].unwind.insert(2, active);
    program.bodies[0].spans.push(Span::new(0, 0));
    program.bodies[0].scalar_results.push(None);
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
    crate::vm::memory::optimize(&mut program);
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
}

#[test]
fn joining_dynamic_holes_intersects_selector_stability() {
    let mut program = fixture(
        vec![
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::JumpIfFalse(2, 4),
            Op::Release(1),
            Op::Jump(5),
            Op::Unit(4),
            Op::Cleanup(4, 0),
            Op::Return(3),
        ],
        vec![
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Counted,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            },
        ],
        5,
    );
    program.paths.push(vec![Proj::Slice(1)]);
    let root = owner_plan(&mut program, &[(0, vec![])]);
    let both = owner_plan(&mut program, &[(0, vec![]), (3, vec![])]);
    let result = owner_plan(&mut program, &[(3, vec![])]);
    let handoff = pending_plan(&mut program, both, result);
    program.bodies[0].code[5] = Op::Cleanup(4, root);
    program.bodies[0].unwind = vec![root, both, both, both, both, handoff, result];
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
}

#[test]
fn default_delivery_preserves_exact_caller_owners_before_result_publication() {
    let mut program = fixture(
        vec![
            Op::CallDefault(1, BodyId(1)),
            Op::Cleanup(2, 0),
            Op::Return(1),
        ],
        vec![Class::None; 3],
        linear_parameter(),
        3,
    );
    let default = fixture(
        vec![Op::Unit(0), Op::Return(0)],
        vec![Class::None; 2],
        Vec::new(),
        1,
    )
    .bodies
    .remove(0);
    program.bodies.push(default);
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    let delivery = pending_plan(&mut program, owner, owner);
    let cleanup = pending_plan(&mut program, owner, 0);
    program.bodies[0].code[1] = Op::Cleanup(2, owner);
    program.bodies[0].unwind = vec![delivery, cleanup, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
    program.cleanups[delivery as usize].kind = PlanKind::PendingCall { resume: 0 };
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::verify(&program), Ok(()));
    program.cleanups[delivery as usize].entries.clear();
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[delivery as usize].entries = vec![
        CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        },
        CleanupDrop {
            slot: 1,
            moved: Vec::new(),
        },
    ];
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn a_counted_argument_call_can_publish_a_linear_result() {
    let program = source_program(
        r#"resource Token { n: Int }
fn close(t: Token) {
    match t { Token(n: _) => {} }
}
fn make(s: String) -> Token {
    let _ = s
    Token(n: 1)
}
fn main() {
    let token = make("text")
    close(token)
}
"#,
    );
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn source_resource_pattern_decomposition_cannot_be_weakened_to_copy() {
    let mut program = source_program(
        r#"resource Token { n: Int }
resource Wrapper { held: Token }
fn close(t: Token) {
    match t { Token(n: _) => {} }
}
fn close(w: Wrapper) {
    match w { Wrapper(held: held) => close(held) }
}
fn main() {
    close(Wrapper(held: Token(n: 1)))
}
"#,
    );
    let (body_index, pc) = program
        .bodies
        .iter()
        .enumerate()
        .find_map(|(body_index, body)| {
            body.code.iter().enumerate().find_map(|(pc, op)| match op {
                Op::Decompose(_, source, _)
                    if source.mode == OperandMode::Move
                        && body.result_ownership[pc] == Class::Linear =>
                {
                    Some((body_index, pc))
                }
                _ => None,
            })
        })
        .expect("resource pattern consumes its nominal owner before binding its linear field");
    let Op::Decompose(dst, mut source, declaration) = program.bodies[body_index].code[pc] else {
        unreachable!()
    };
    source.mode = OperandMode::Copy;
    program.bodies[body_index].code[pc] = Op::Decompose(dst, source, declaration);
    let expected = Err(ExecutionError::InvalidBytecode {
        body: Some(body_index as u32),
        pc: Some(pc as u32),
        invariant: "a linear payload is never copied",
    });
    assert_eq!(ownership::verify(&program), expected);
    assert_eq!(
        super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(body_index as u32),
            pc: Some(pc as u32),
            invariant: "an instruction uses its declared operand domain",
        })
    );
}

#[test]
fn stale_slice_identity_is_refused_after_the_ownership_pass() {
    for refill in [false, true] {
        let mut program = sliced_owner_fixture();
        crate::vm::memory::optimize(&mut program);
        assert_eq!(ownership::verify(&program), Ok(()));
        let cleanup = program.bodies[0]
            .code
            .iter()
            .position(|op| matches!(op, Op::Cleanup(..)))
            .unwrap();
        let active = program.bodies[0].unwind[cleanup];
        program.bodies[0].code[cleanup] = Op::Int(1, 0);
        let pc = cleanup + 1;
        let op = if refill {
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(2, OperandMode::Move),
            )
        } else {
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Copy,
                },
            )
        };
        let body = &mut program.bodies[0];
        body.code.insert(pc, op);
        body.result_ownership.insert(pc, Class::None);
        body.scalar_results.insert(pc, None);
        body.spans.insert(pc, Span::new(0, 0));
        body.unwind.insert(pc, active);
        refusal(
            &program,
            pc as u32,
            if refill {
                "linear ownership is explicitly disposed exactly once"
            } else {
                "ownership reads an available place"
            },
        );
    }
}

#[test]
fn ordinary_call_materializes_only_non_linear_borrowed_window_values() {
    for class in [Class::Counted, Class::Linear] {
        let mut program = fixture(
            vec![
                Op::Load(1, Operand::local(0, OperandMode::Borrow)),
                Op::Call(2, Callee::Fn(crate::check::types::FnId(0)), 1, 1, 0),
                Op::Return(2),
            ],
            vec![class, Class::None, Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            }],
            3,
        );
        program.writebacks.push(Vec::new());
        if class == Class::Linear {
            let owner = owner_plan(&mut program, &[(0, vec![])]);
            program.bodies[0].unwind = vec![owner; 3];
            refusal(&program, 1, "a linear payload is never copied");
        } else {
            assert_eq!(ownership::verify(&program), Ok(()));
        }
    }
}

#[test]
fn moving_a_borrowed_argument_alias_does_not_transfer_its_source_owner() {
    for class in [Class::Counted, Class::Linear] {
        let mut program = fixture(
            vec![
                Op::Load(1, Operand::local(0, OperandMode::Borrow)),
                Op::Assign(2, Operand::local(1, OperandMode::Move)),
                Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 2, 1, 0),
                Op::Return(3),
            ],
            vec![class, class, Class::None, Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            }],
            4,
        );
        program.writebacks.push(Vec::new());
        if class == Class::Linear {
            let owner = owner_plan(&mut program, &[(0, vec![])]);
            program.bodies[0].unwind = vec![owner; 4];
            refusal(&program, 1, "a linear payload is never copied");
        } else {
            assert_eq!(ownership::verify(&program), Ok(()));
        }
    }
}

#[test]
fn copying_a_non_linear_alias_produces_a_fresh_movable_payload() {
    for class in [Class::Counted, Class::Linear] {
        let mut program = fixture(
            vec![
                Op::Load(1, Operand::local(0, OperandMode::Borrow)),
                Op::Assign(2, Operand::local(1, OperandMode::Copy)),
                Op::Assign(3, Operand::local(2, OperandMode::Move)),
                Op::Return(3),
            ],
            vec![class, class, class, Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            }],
            4,
        );
        if class == Class::Linear {
            let owner = owner_plan(&mut program, &[(0, vec![])]);
            program.bodies[0].unwind = vec![owner; 4];
            refusal(&program, 1, "a linear payload is never copied");
        } else {
            assert_eq!(ownership::verify(&program), Ok(()));
        }
    }
}

#[test]
fn source_postcall_release_cannot_reuse_the_inflight_caller_resume() {
    let mut program = source_program(include_str!(
        "../../../../../../examples/v0.2/resources.wzi"
    ));
    assert_eq!(ownership::verify(&program), Ok(()));
    let body_index = program
        .bodies
        .iter()
        .position(|body| body.name == "combine")
        .unwrap();
    let body = &program.bodies[body_index];
    let (call_pc, table) = body
        .code
        .windows(2)
        .enumerate()
        .find_map(|(pc, pair)| {
            let [
                Op::Call(_, Callee::Fn(function), _, _, table),
                Op::Release(_),
            ] = pair
            else {
                return None;
            };
            let callee = &program.bodies[program.fns[function.0 as usize].0 as usize];
            (callee.name == "record").then_some((pc, *table))
        })
        .expect("the original record call has an actual inserted Release");
    let release_pc = call_pc + 1;
    let restored = program.writebacks[table as usize]
        .iter()
        .find(|writeback| writeback.ownership == Class::Linear)
        .unwrap()
        .source
        .place;
    assert_eq!(restored.path, 0);
    let Root::Local(restored_slot) = restored.root else {
        unreachable!()
    };
    let stale = super::super::super::code::resume_plan(&program.cleanups, body.unwind[call_pc]);
    let correct = body.unwind[release_pc];
    assert!(
        !program.cleanups[stale as usize]
            .entries
            .iter()
            .any(|drop| drop.slot == restored_slot)
    );
    assert!(
        program.cleanups[correct as usize]
            .entries
            .iter()
            .any(|drop| drop.slot == restored_slot)
    );
    program.bodies[body_index].unwind[release_pc] = stale;
    let expected = Err(ExecutionError::InvalidBytecode {
        body: Some(body_index as u32),
        pc: Some(release_pc as u32),
        invariant: "cleanup claims equal independently derived linear ownership",
    });
    assert_eq!(ownership::verify(&program), expected);
    assert_eq!(super::super::verify(&program), expected);
}

#[test]
fn optional_counted_cleanup_requires_an_owned_present_payload() {
    let mut program = fixture(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Copy)),
            Op::Cleanup(2, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![Class::Counted, Class::None, Class::None, Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        3,
    );
    let owner = owner_plan(&mut program, &[(1, vec![])]);
    program.bodies[0].code[1] = Op::Cleanup(2, owner);
    let pending = pending_plan(&mut program, owner, 0);
    program.bodies[0].unwind[1] = pending;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[0] = Op::Load(1, Operand::local(0, OperandMode::Borrow));
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].code[0] = Op::Unit(2);
    program.bodies[0].result_ownership[0] = Class::None;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn persistent_cell_storage_is_distinct_from_a_moved_plain_payload() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Release(0),
            Op::Unit(0),
            Op::Return(0),
        ],
        vec![Class::Counted, Class::None, Class::None, Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        2,
    );
    program.bodies[0].cells.push(0);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Unit(1);
    refusal(&program, 3, "ownership reads an available place");
    program.bodies[0].cells.clear();
    refusal(
        &program,
        1,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn never_initialized_release_does_not_create_a_readable_payload() {
    let mut program = fixture(
        vec![Op::Release(0), Op::Unit(1), Op::Return(1)],
        vec![Class::None; 3],
        Vec::new(),
        2,
    );
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Return(0);
    refusal(&program, 2, "ownership reads an available place");
}

#[test]
fn a_live_linear_cell_release_does_not_replace_cleanup() {
    let mut program = fixture(
        vec![
            Op::Release(0),
            Op::Cleanup(1, 0),
            Op::Unit(1),
            Op::Return(1),
        ],
        vec![Class::None; 4],
        linear_parameter(),
        2,
    );
    program.bodies[0].cells.push(0);
    let owned = owner_plan(&mut program, &[(0, vec![])]);
    let pending = pending_plan(&mut program, owned, 0);
    program.bodies[0].code[1] = Op::Cleanup(1, owned);
    program.bodies[0].unwind = vec![owned, pending, 0, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[1] = Op::Unit(1);
    refusal(
        &program,
        2,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn optional_counted_cleanup_states_the_exact_moved_field_paths() {
    let mut program = fixture(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(2, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![Class::Counted, Class::None, Class::None, Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let initial = owner_plan(&mut program, &[(0, vec![])]);
    let holed = owner_plan(&mut program, &[(0, vec![vec![0]])]);
    let pending = pending_plan(&mut program, holed, 0);
    program.bodies[0].code[1] = Op::Cleanup(2, holed);
    program.bodies[0].unwind = vec![initial, pending, 0, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    for moved in [vec![], vec![vec![1]], vec![vec![0], vec![1]]] {
        program.cleanups[pending as usize].entries[0].moved = moved.clone();
        refusal(
            &program,
            1,
            "cleanup claims equal independently derived linear ownership",
        );
        program.cleanups[pending as usize].entries[0].moved = vec![vec![0]];
        program.cleanups[holed as usize].entries[0].moved = moved;
        refusal(
            &program,
            1,
            "cleanup claims equal independently derived linear ownership",
        );
        program.cleanups[holed as usize].entries[0].moved = vec![vec![0]];
    }
}

#[test]
fn borrowed_partial_move_materializes_residue_without_moving_the_external_owner() {
    let mut program = fixture(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 2,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Cleanup(4, 0),
            Op::Assign(4, Operand::local(0, OperandMode::Copy)),
            Op::Return(4),
        ],
        vec![
            Class::Counted,
            Class::Counted,
            Class::Counted,
            Class::None,
            Class::Counted,
            Class::None,
        ],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        5,
    );
    program
        .paths
        .extend([vec![Proj::Field(0)], vec![Proj::Field(1)]]);
    let residue = owner_plan(&mut program, &[(1, vec![vec![0]])]);
    let pending = pending_plan(&mut program, residue, 0);
    program.bodies[0].code[3] = Op::Cleanup(4, residue);
    program.bodies[0].unwind[3] = pending;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Load(
        3,
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 1,
            },
            mode: OperandMode::Copy,
        },
    );
    refusal(&program, 2, "ownership reads an available place");
}

#[test]
fn borrowed_whole_readpath_materializes_the_result_and_moves_out_the_alias_payload() {
    let mut program = fixture(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::ReadPath(2, Operand::local(1, OperandMode::Move)),
            Op::Cleanup(3, 0),
            Op::Assign(3, Operand::local(0, OperandMode::Copy)),
            Op::Return(3),
        ],
        vec![
            Class::Counted,
            Class::Counted,
            Class::None,
            Class::Counted,
            Class::None,
        ],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        4,
    );
    let materialized = owner_plan(&mut program, &[(2, vec![])]);
    let pending = pending_plan(&mut program, materialized, 0);
    program.bodies[0].code[2] = Op::Cleanup(3, materialized);
    program.bodies[0].unwind[2] = pending;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[3] = Op::Assign(3, Operand::local(1, OperandMode::Copy));
    refusal(&program, 3, "ownership reads an available place");
}

#[test]
fn cleanup_callback_scratch_cannot_clobber_a_retained_linear_owner() {
    let mut program = fixture(
        vec![
            Op::Cleanup(0, 0),
            Op::Cleanup(2, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![Class::None; 4],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear
            };
            2
        ],
        3,
    );
    let all = owner_plan(&mut program, &[(0, vec![]), (1, vec![])]);
    let first = owner_plan(&mut program, &[(0, vec![])]);
    let second = owner_plan(&mut program, &[(1, vec![])]);
    let first_pending = pending_plan(&mut program, all, second);
    let second_pending = pending_plan(&mut program, second, 0);
    program.bodies[0].code[0] = Op::Cleanup(0, first);
    program.bodies[0].code[1] = Op::Cleanup(2, second);
    program.bodies[0].unwind = vec![first_pending, second_pending, 0, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[0] = Op::Cleanup(1, first);
    refusal(
        &program,
        0,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn possible_cleanup_callback_does_not_preserve_a_scratch_payload() {
    let mut program = fixture(
        vec![Op::Cleanup(1, 0), Op::Unit(2), Op::Return(1)],
        vec![Class::None; 3],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Counted,
            },
        ],
        3,
    );
    let owned = owner_plan(&mut program, &[(0, vec![])]);
    let pending = pending_plan(&mut program, owned, 0);
    program.bodies[0].code[0] = Op::Cleanup(1, owned);
    program.bodies[0].unwind[0] = pending;
    refusal(&program, 2, "ownership reads an available place");
    program.bodies[0].code[1] = Op::Unit(1);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code = vec![Op::Cleanup(1, 0), Op::Cleanup(2, owned), Op::Return(1)];
    program.bodies[0].unwind = vec![owned, pending, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn read_only_rendering_requires_explicit_linear_disposal() {
    for rendering in [Op::Concat(1, 0, 1), Op::Format(1, 0, 0)] {
        let mut program = fixture(
            vec![rendering, Op::Cleanup(2, 0), Op::Return(1)],
            vec![Class::Counted, Class::None, Class::None],
            linear_parameter(),
            3,
        );
        let owned = owner_plan(&mut program, &[(0, vec![])]);
        let pending = pending_plan(&mut program, owned, 0);
        program.bodies[0].code[1] = Op::Cleanup(2, owned);
        program.bodies[0].unwind = vec![owned, pending, 0];
        assert_eq!(ownership::verify(&program), Ok(()));
        program.bodies[0].code[1] = Op::Unit(2);
        program.bodies[0].unwind[1] = owned;
        program.bodies[0].unwind[2] = owned;
        refusal(
            &program,
            2,
            "linear ownership is explicitly disposed exactly once",
        );
    }
}

#[test]
fn formatting_cannot_overwrite_its_live_linear_input() {
    let mut program = fixture(
        vec![Op::Format(0, 0, 0), Op::Return(0)],
        vec![Class::Counted, Class::None],
        linear_parameter(),
        1,
    );
    let owned = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].unwind = vec![owned; 2];
    refusal(
        &program,
        0,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn generic_interpolation_emits_explicit_disposal_after_rendering() {
    for source in [
        r#"fn label<T: Show>(x: T) -> String { "{x}" }
fn main() uses io { print(label(7)) }"#,
        r#"fn label<T: Show>(x: T) -> String { "{x:>8}" }
fn main() uses io { print(label(7)) }"#,
        r#"fn label<A: Show, B: Show>(a: A, b: B) -> String { "a={a}, b={b}" }
fn main() uses io { print(label(7, "x")) }"#,
    ] {
        let program = source_program(source);
        let body = program
            .bodies
            .iter()
            .find(|body| body.name == "label")
            .unwrap();
        assert!(body.code.iter().any(|op| matches!(op, Op::Cleanup(..))));
        assert!(body.code.iter().any(|op| matches!(op, Op::Concat(..))));
        assert_eq!(ownership::verify(&program), Ok(()));
    }
}

#[test]
fn a_whole_capture_load_uses_its_declared_class() {
    let mut program = fixture(
        vec![
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(0),
        ],
        vec![Class::Counted, Class::None],
        Vec::new(),
        1,
    );
    program.bodies[0]
        .captures
        .push(crate::vm::code::CaptureDecl {
            storage: crate::vm::code::CaptureStorage::Cell,
            ownership: Class::Counted,
        });
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].result_ownership[0] = Class::None;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn empty_generic_variant_branches_keep_the_same_conservative_owner() {
    let mut program = fixture(
        vec![
            Op::Bool(0, true),
            Op::JumpIfFalse(0, 4),
            Op::VariantRef(1, crate::check::types::EnumId(0), 0),
            Op::Jump(5),
            Op::VariantRef(1, crate::check::types::EnumId(0), 1),
            Op::Return(1),
        ],
        vec![
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::Linear,
            Class::None,
        ],
        Vec::new(),
        2,
    );
    let owner = owner_plan(&mut program, &[(1, Vec::new())]);
    program.bodies[0].unwind[3] = owner;
    program.bodies[0].unwind[5] = owner;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].result_ownership[4] = Class::Counted;
    refusal(
        &program,
        5,
        "linear ownership agrees at every control-flow join",
    );
}

#[test]
fn a_never_call_has_no_normal_result_but_returning_calls_stay_strict() {
    let mut program = fixture(
        vec![
            Op::Int(2, 0),
            Op::Call(
                1,
                Callee::Builtin(crate::check::types::BuiltinId(0)),
                2,
                1,
                0,
            ),
            Op::Unreachable,
            Op::Call(0, Callee::Fn(crate::check::types::FnId(0)), 1, 1, 0),
            Op::Return(0),
        ],
        vec![
            Class::None,
            Class::Counted,
            Class::None,
            Class::None,
            Class::None,
        ],
        Vec::new(),
        3,
    );
    program.builtins.push(crate::vm::code::BuiltinDecl {
        kind: crate::check::world::Builtin::Exit,
        first_inout: false,
        first_read: false,
    });
    let pending = pending_plan(&mut program, 0, 0);
    program.bodies[0].unwind[1] = pending;
    program.bodies[0].unwind[3] = pending;
    let mut called = fixture(
        vec![Op::Return(0)],
        vec![Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::None,
        }],
        1,
    )
    .bodies
    .remove(0);
    called.name = "scalar".into();
    program.bodies.push(called);
    program.fns[0] = BodyId(1);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Jump(3);
    refusal(
        &program,
        3,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn a_never_call_stops_normal_flow_without_losing_active_linear_owners() {
    for kind in [
        crate::check::world::Builtin::Exit,
        crate::check::world::Builtin::Panic,
    ] {
        let (argument, argument_class) = if kind == crate::check::world::Builtin::Exit {
            (Op::Int(2, 0), Class::None)
        } else {
            (Op::Str(2, 0), Class::Counted)
        };
        let mut program = fixture(
            vec![
                argument,
                Op::Call(
                    1,
                    Callee::Builtin(crate::check::types::BuiltinId(0)),
                    2,
                    1,
                    0,
                ),
                Op::Unreachable,
                Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 1, 1, 0),
                Op::Return(3),
            ],
            vec![
                argument_class,
                Class::Counted,
                Class::None,
                Class::None,
                Class::None,
            ],
            linear_parameter(),
            4,
        );
        program.builtins.push(crate::vm::code::BuiltinDecl {
            kind,
            first_inout: false,
            first_read: false,
        });
        let owner = owner_plan(&mut program, &[(0, Vec::new())]);
        let pending = pending_plan(&mut program, owner, owner);
        program.bodies[0].unwind = vec![owner, pending, owner, pending, owner];
        let called = fixture(
            vec![Op::Return(0)],
            vec![Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            }],
            1,
        )
        .bodies
        .remove(0);
        program.bodies.push(called);
        program.fns[0] = BodyId(1);
        assert_eq!(ownership::verify(&program), Ok(()), "{kind:?}");
        program.bodies[0].unwind[1] = pending_plan(&mut program, 0, owner);
        refusal(
            &program,
            1,
            "cleanup claims equal independently derived linear ownership",
        );
        program.bodies[0].unwind[1] = pending;
        program.bodies[0].code[2] = Op::Jump(3);
        refusal(
            &program,
            3,
            "ownership declarations agree with transferred payloads",
        );
    }
}

fn dictionary_ownership_fixture(inout: bool) -> Program {
    use crate::check::types::FnId;
    use crate::vm::code::{DictionaryCallDecl, Writeback};
    let mut code = vec![
        Op::Call(1, Callee::Dictionary(0), 0, 1, 0),
        Op::Unit(2),
        Op::Return(2),
    ];
    if inout {
        code.insert(1, Op::Cleanup(2, 0));
    }
    let classes = vec![Class::None; code.len()];
    let mut program = fixture(code, classes, linear_parameter(), 4);
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    let handoff = pending_plan(&mut program, owner, 0);
    program.bodies[0].unwind[0] = handoff;
    let mode = if inout {
        ParamMode::Inout
    } else {
        ParamMode::ByValue
    };
    let callee = fixture(
        vec![Op::Unit(1), Op::Return(1)],
        vec![Class::None; 2],
        vec![ParamDecl {
            mode,
            ownership: Class::None,
        }],
        2,
    )
    .bodies
    .remove(0);
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    program.dictionary_calls.push(DictionaryCallDecl {
        function: FnId(1),
        params: vec![ParamDecl {
            mode,
            ownership: Class::Linear,
        }],
    });
    if inout {
        program.writebacks.push(vec![Writeback {
            param: 0,
            source: Operand::local(0, OperandMode::Move),
            ownership: Class::Linear,
            span: Span::new(0, 0),
            return_plan: 0,
        }]);
        program.bodies[0].code[0] = Op::Call(1, Callee::Dictionary(0), 3, 1, 1);
        program.bodies[0].code[1] = Op::Cleanup(2, owner);
        program.bodies[0].unwind[1] = handoff;
    }
    program
}

#[test]
fn dictionary_erasure_preserves_the_caller_until_actual_transfer() {
    use crate::check::types::FnId;
    let mut program = dictionary_ownership_fixture(false);
    assert_eq!(super::super::verify(&program), Ok(()));
    program.bodies[0].code[0] = Op::Call(1, Callee::Fn(FnId(1)), 0, 1, 0);
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
    program.bodies[0].code[0] = Op::Call(1, Callee::Dictionary(0), 0, 1, 0);
    program.dictionary_calls[0].params[0].ownership = Class::None;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
    program.dictionary_calls[0].params[0].ownership = Class::Linear;
    let active = program.bodies[0].unwind[0] as usize;
    program.cleanups[active].entries.clear();
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn dictionary_declarations_validate_target_arity_modes_and_index() {
    use crate::check::types::FnId;
    let mut program = dictionary_ownership_fixture(false);
    program.dictionary_calls[0].function = FnId(u32::MAX);
    assert!(matches!(
        super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "a dictionary declaration names an existing function",
            ..
        })
    ));
    program.dictionary_calls[0].function = FnId(1);
    program.dictionary_calls[0].params.push(ParamDecl {
        mode: ParamMode::ByValue,
        ownership: Class::Counted,
    });
    assert!(matches!(
        super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "a dictionary declaration supplies its target's total arity",
            ..
        })
    ));
    program.dictionary_calls[0].params.pop();
    program.dictionary_calls[0].params[0].mode = ParamMode::Inout;
    assert!(matches!(
        super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "dictionary parameter modes match the target",
            ..
        })
    ));
    program.dictionary_calls[0].params[0].mode = ParamMode::ByValue;
    program.bodies[0].code[0] = Op::Call(1, Callee::Dictionary(u32::MAX), 0, 1, 0);
    assert!(matches!(
        super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(0),
            invariant: "a dictionary call names an existing declaration"
        })
    ));
}

#[test]
fn dictionary_inout_checks_the_same_copy_and_delivery_obligations() {
    let mut program = dictionary_ownership_fixture(true);
    assert_eq!(super::super::verify(&program), Ok(()));
    program.writebacks[1][0].source.mode = OperandMode::Copy;
    refusal(&program, 0, "a linear payload is never copied");
    program.writebacks[1][0].source.mode = OperandMode::Move;
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    program.writebacks[1][0].return_plan = owner;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}
