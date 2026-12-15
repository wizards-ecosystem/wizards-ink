use wizrt::{Callee, Image, Instruction};

#[derive(Clone, Copy)]
pub(super) struct Block {
    pub body: usize,
    pub start: usize,
    pub end: usize,
}

pub(super) struct Blocks {
    pub order: Vec<Block>,
    starts: Vec<Vec<u32>>,
}

impl Blocks {
    pub(super) fn new(image: &Image) -> Self {
        let mut order = Vec::new();
        let mut starts = Vec::with_capacity(image.bodies().len());
        for (index, body) in image.bodies().iter().enumerate() {
            let code = body.code();
            let mut boundary = vec![false; code.len() + 1];
            boundary[code.len()] = true;
            for (pc, instruction) in code.iter().enumerate() {
                match *instruction {
                    Instruction::Jump { target }
                    | Instruction::JumpIfTrue { target, .. }
                    | Instruction::JumpIfFalse { target, .. } => {
                        boundary[target as usize] = true;
                        boundary[pc + 1] = true;
                    }
                    Instruction::Call {
                        callee: Callee::Body(_),
                        ..
                    }
                    | Instruction::Return { .. }
                    | Instruction::Call {
                        callee: Callee::Builtin(wizrt::Builtin::Panic),
                        ..
                    } => {
                        boundary[pc + 1] = true;
                    }
                    _ => {}
                }
            }
            let mut ids = vec![u32::MAX; code.len()];
            let mut start = 0;
            for (end, &split) in boundary.iter().enumerate().skip(1) {
                if split || end - start == 256 {
                    ids[start] = order.len() as u32;
                    order.push(Block {
                        body: index,
                        start,
                        end,
                    });
                    start = end;
                }
            }
            starts.push(ids);
        }
        Self { order, starts }
    }

    pub(super) fn id(&self, body: usize, pc: usize) -> i32 {
        let id = self.starts[body][pc];
        debug_assert_ne!(id, u32::MAX);
        id as i32
    }
}
