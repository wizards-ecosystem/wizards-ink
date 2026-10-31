use super::*;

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
