use super::*;
use crate::native::tests::program;

fn without_scalar_annotations(code: Vec<Op>, registers: u32) -> Body {
    let mut body = program(code, registers).bodies.pop().unwrap();
    body.scalar_types.fill(None);
    body.scalar_results.fill(None);
    body
}

#[test]
fn dependency_chains_use_the_default_stack_for_every_preparation_proof() {
    std::thread::spawn(|| {
        const DEPTH: u32 = 2_048;
        let mut code = vec![Op::Int(0, 5)];
        for reg in 1..=DEPTH {
            code.push(match reg % 7 {
                0 => Op::Dup(reg, reg - 1),
                1 => Op::Move(reg, reg - 1),
                2 => Op::Load(reg, Root::Local(reg - 1)),
                3 => Op::Borrow(reg, Root::Local(reg - 1)),
                4 => Op::TakeLoad(reg, Root::Local(reg - 1)),
                5 => Op::Store(Root::Local(reg), reg - 1),
                _ => Op::TakeStore(Root::Local(reg), reg - 1),
            });
        }
        let before = code.len();
        code.push(Op::Return(DEPTH));
        let body = without_scalar_annotations(code, DEPTH + 1);
        assert!(scalar_kind_at(&body, before, DEPTH) == Some(ScalarKind::Int));
        assert!(nonnegative_at(&body, before, DEPTH));
        assert_eq!(nonnegative_remainder_bound(&body, before, DEPTH), Some(5));

        let mut code = vec![Op::Borrow(1, Root::Local(0))];
        for reg in 2..=DEPTH {
            code.push(if reg % 2 == 0 {
                Op::Dup(reg, reg - 1)
            } else {
                Op::Move(reg, reg - 1)
            });
        }
        let before = code.len();
        code.push(Op::Return(DEPTH));
        let mut body = without_scalar_annotations(code, DEPTH + 1);
        body.params = 1;
        assert_eq!(borrowed_list_origin(&body, before, DEPTH), Some((0, 0)));
        assert!(scalar_kind_at(&body, before, DEPTH).is_none());
        assert!(!nonnegative_at(&body, before, DEPTH));
        assert_eq!(nonnegative_remainder_bound(&body, before, DEPTH), None);
    })
    .join()
    .expect("native preparation uses the ordinary thread stack");
}

#[test]
fn shared_dependencies_are_revisited_after_each_predecessor() {
    let mut body = without_scalar_annotations(
        vec![
            Op::Int(0, 2),
            Op::Dup(1, 0),
            Op::Bool(3, true),
            Op::JumpIfTrue(3, 6),
            Op::AddIntImm(2, 1, 1),
            Op::Jump(7),
            Op::MulIntImm(2, 1, 2),
            Op::Return(2),
        ],
        4,
    );
    assert!(scalar_kind_at(&body, 7, 2) == Some(ScalarKind::Int));
    assert!(nonnegative_at(&body, 7, 2));
    assert_eq!(nonnegative_remainder_bound(&body, 7, 2), Some(4));
    body.code[6] = Op::Float(2, 4.0);
    assert!(scalar_kind_at(&body, 7, 2).is_none());
    assert!(!nonnegative_at(&body, 7, 2));
    assert_eq!(nonnegative_remainder_bound(&body, 7, 2), None);
}
