use super::*;

use crate::check::types::{FnId, ModuleId};
use crate::span::Span;
use crate::vm::code::Body as CompilerBody;

fn body(name: &str, registers: u32, code: Vec<Op>) -> CompilerBody {
    CompilerBody {
        failure_metadata: None,
        name: name.into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            0
        ],
        captures: Vec::new(),
        registers,
        scalar: vec![true; registers as usize],
        scalar_types: vec![None; registers as usize],
        scalar_results: vec![None; code.len()],
        result_ownership: code
            .iter()
            .map(|op| {
                if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                    crate::vm::code::OwnershipClass::Counted
                } else {
                    crate::vm::code::OwnershipClass::None
                }
            })
            .collect(),
        result_scalar: Some(ScalarType::Unit),

        unwind: vec![0; code.len()],
        reuse_capacity: 0,
        copy_calls: Vec::new(),
        retires_argument: false,
        cells: Vec::new(),
        spans: vec![Span::new(0, 0); code.len()],
        code,
    }
}

fn allocation_layout(permuted: bool) -> (crate::vm::Program, BodyId) {
    let helper_a = body(
        "helper_a",
        1,
        vec![Op::Int(0, 7), Op::Release(0), Op::Unit(0), Op::Return(0)],
    );
    let helper_b = body(
        "helper_b",
        1,
        vec![
            Op::Bool(0, true),
            Op::Release(0),
            Op::Unit(0),
            Op::Return(0),
        ],
    );
    if permuted {
        let entry = body(
            "main",
            5,
            vec![
                Op::Str(0, 1),
                Op::Call(1, CompilerCallee::Fn(FnId(1)), 0, 0, 0),
                Op::Str(2, 0),
                Op::Call(3, CompilerCallee::Fn(FnId(2)), 0, 0, 0),
                Op::Unit(4),
                Op::Return(4),
            ],
        );
        (
            crate::vm::Program {
                bodies: vec![helper_b, entry, helper_a],
                fns: vec![BodyId(1), BodyId(2), BodyId(0)],
                strings: vec!["a".into(), "z".into(), "a".into()],
                ..crate::vm::Program::default()
            },
            BodyId(1),
        )
    } else {
        let entry = body(
            "main",
            5,
            vec![
                Op::Str(0, 0),
                Op::Call(1, CompilerCallee::Fn(FnId(1)), 0, 0, 0),
                Op::Str(2, 2),
                Op::Call(3, CompilerCallee::Fn(FnId(2)), 0, 0, 0),
                Op::Unit(4),
                Op::Return(4),
            ],
        );
        (
            crate::vm::Program {
                bodies: vec![entry, helper_a, helper_b],
                fns: vec![BodyId(0), BodyId(1), BodyId(2)],
                strings: vec!["z".into(), "a".into(), "a".into()],
                ..crate::vm::Program::default()
            },
            BodyId(0),
        )
    }
}

#[test]
fn a_transfer_outside_a_local_is_named_as_one() {
    let store = Op::Store(
        Place {
            root: Root::Local(0),
            path: 1,
        },
        Operand::local(1, OperandMode::Copy),
    );
    assert_eq!(instruction_name(store), "non-local transfer");
}

#[test]
fn artifact_bytes_ignore_body_string_and_duplicate_pool_allocation() {
    let (first, first_entry) = allocation_layout(false);
    let (second, second_entry) = allocation_layout(true);
    let signatures = |length: usize| {
        (0..length)
            .map(|_| {
                Some(PortableSignature {
                    parameters: Vec::new(),
                    result: ValueType::Unit,
                })
            })
            .collect()
    };
    let first_reachable = reachable_bodies(&first, first_entry).unwrap();
    let second_reachable = reachable_bodies(&second, second_entry).unwrap();
    let first = encode_program(
        &first,
        first_entry,
        &first_reachable,
        signatures(first.bodies.len()),
    )
    .unwrap();
    let second = encode_program(
        &second,
        second_entry,
        &second_reachable,
        signatures(second.bodies.len()),
    )
    .unwrap();
    assert_eq!(first, second);

    let image = wizrt::decode(&first).unwrap();
    assert_eq!(image.entry(), 0);
    assert_eq!(image.strings(), ["a", "z"]);
}
