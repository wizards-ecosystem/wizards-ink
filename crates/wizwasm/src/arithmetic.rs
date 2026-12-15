use wasm_encoder::{BlockType, Function, Instruction};

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

pub(super) fn emit(f: &mut Function, op: Operation) {
    use Instruction as I;

    f.instruction(&I::LocalSet(1));
    f.instruction(&I::LocalSet(0));
    match op {
        Operation::Add => {
            f.instruction(&I::LocalGet(0));
            f.instruction(&I::LocalGet(1));
            f.instruction(&I::I64Add);
            f.instruction(&I::LocalTee(2));

            f.instruction(&I::LocalGet(0));
            f.instruction(&I::LocalGet(2));
            f.instruction(&I::I64Xor);
            f.instruction(&I::LocalGet(1));
            f.instruction(&I::LocalGet(2));
            f.instruction(&I::I64Xor);
            f.instruction(&I::I64And);
            f.instruction(&I::I64Const(0));
            f.instruction(&I::I64LtS);
            return_if(f, crate::Exit::Overflow.encoded());
        }
        Operation::Sub => {
            f.instruction(&I::LocalGet(0));
            f.instruction(&I::LocalGet(1));
            f.instruction(&I::I64Sub);
            f.instruction(&I::LocalTee(2));

            f.instruction(&I::LocalGet(0));
            f.instruction(&I::LocalGet(1));
            f.instruction(&I::I64Xor);
            f.instruction(&I::LocalGet(0));
            f.instruction(&I::LocalGet(2));
            f.instruction(&I::I64Xor);
            f.instruction(&I::I64And);
            f.instruction(&I::I64Const(0));
            f.instruction(&I::I64LtS);
            return_if(f, crate::Exit::Overflow.encoded());
        }
        Operation::Mul => {
            f.instruction(&I::LocalGet(0));
            f.instruction(&I::LocalGet(1));
            f.instruction(&I::I64Mul);
            f.instruction(&I::LocalTee(2));

            f.instruction(&I::LocalGet(1));
            f.instruction(&I::I64Eqz);
            f.instruction(&I::I32Eqz);
            f.instruction(&I::If(BlockType::Empty));
            signed_division_overflow(f);
            f.instruction(&I::LocalGet(2));
            f.instruction(&I::LocalGet(1));
            f.instruction(&I::I64DivS);
            f.instruction(&I::LocalGet(0));
            f.instruction(&I::I64Ne);
            return_if(f, crate::Exit::Overflow.encoded());
            f.instruction(&I::End);
        }
        Operation::Div => division(f, &I::I64DivS),
        Operation::Rem => division(f, &I::I64RemS),
    }
}

fn division(f: &mut Function, op: &Instruction<'_>) {
    use Instruction as I;

    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I64Eqz);
    return_if(f, crate::Exit::DivisionByZero.encoded());
    signed_division_overflow(f);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(op);
}

fn signed_division_overflow(f: &mut Function) {
    use Instruction as I;

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I64Const(i64::MIN));
    f.instruction(&I::I64Eq);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I64Const(-1));
    f.instruction(&I::I64Eq);
    f.instruction(&I::I32And);
    return_if(f, crate::Exit::Overflow.encoded());
}

fn return_if(f: &mut Function, exit: i32) {
    use Instruction as I;

    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(exit));
    f.instruction(&I::Return);
    f.instruction(&I::End);
}
