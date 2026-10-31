use super::*;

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
    assert_eq!(super::super::super::verify(&program), Ok(()));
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
        super::super::super::verify(&program),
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
        super::super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "a dictionary declaration supplies its target's total arity",
            ..
        })
    ));
    program.dictionary_calls[0].params.pop();
    program.dictionary_calls[0].params[0].mode = ParamMode::Inout;
    assert!(matches!(
        super::super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "dictionary parameter modes match the target",
            ..
        })
    ));
    program.dictionary_calls[0].params[0].mode = ParamMode::ByValue;
    program.bodies[0].code[0] = Op::Call(1, Callee::Dictionary(u32::MAX), 0, 1, 0);
    assert!(matches!(
        super::super::super::verify(&program),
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
    assert_eq!(super::super::super::verify(&program), Ok(()));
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
