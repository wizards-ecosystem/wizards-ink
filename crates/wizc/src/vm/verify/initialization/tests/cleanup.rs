use super::*;

fn cleanup_program(params: u32, code: Vec<Op>) -> Program {
    let mut program = program(2, params, code);
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    });
    program
}

#[test]
fn cleanup_reads_owners_without_reading_or_guaranteeing_its_scratch() {
    assert_eq!(
        check(&cleanup_program(
            1,
            vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]
        )),
        Ok(())
    );
    refuses(
        &cleanup_program(1, vec![Op::Cleanup(1, 1), Op::Return(1)]),
        1,
    );
    refuses(
        &cleanup_program(0, vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]),
        0,
    );
}

#[test]
fn cleanup_consumes_plain_owners_and_retains_created_cells() {
    let mut program = cleanup_program(1, vec![Op::Cleanup(1, 1), Op::Return(0)]);
    refuses(&program, 1);
    program.bodies[0].cells = vec![0];
    initialized_storage_has_no_payload(&program, 1);
}

#[test]
fn empty_cleanup_preserves_the_scratch_initialization_state() {
    let mut initialized = program(1, 1, vec![Op::Cleanup(0, 0), Op::Return(0)]);
    assert_eq!(check(&initialized), Ok(()));
    initialized.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        0
    ];
    refuses(&initialized, 1);
}

#[test]
fn possible_cleanup_calls_clear_a_borrowed_scratch_tag() {
    let mut program = with_empty_path(
        4,
        3,
        vec![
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
            Op::Cleanup(1, 1),
            Op::ReadPath(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    );
    program.cleanups.push(CleanupPlan::EMPTY_SCOPE);
    initialized_storage_has_no_payload(&program, 3);
    program.cleanups[1].entries.push(CleanupDrop {
        slot: 0,
        moved: Vec::new(),
    });
    refuses(&program, 3);
}
