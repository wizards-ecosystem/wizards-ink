use super::*;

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
    let program = super::super::super::super::compile(&checked, &units).unwrap();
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
    super::super::super::super::compile(&checked, &units).unwrap();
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
    assert_eq!(super::super::super::verify(&program), expected);
}

#[test]
fn source_combine_second_open_cannot_omit_its_live_resource() {
    let mut program = source_program(include_str!(
        "../../../../../../../examples/v0.2/resources.wzi"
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
    assert_eq!(super::super::super::verify(&program), expected);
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
        super::super::super::verify(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(body_index as u32),
            pc: Some(pc as u32),
            invariant: "an instruction uses its declared operand domain",
        })
    );
}

#[test]
fn source_postcall_release_cannot_reuse_the_inflight_caller_resume() {
    let mut program = source_program(include_str!(
        "../../../../../../../examples/v0.2/resources.wzi"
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
    let stale =
        super::super::super::super::code::resume_plan(&program.cleanups, body.unwind[call_pc]);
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
    assert_eq!(super::super::super::verify(&program), expected);
}
