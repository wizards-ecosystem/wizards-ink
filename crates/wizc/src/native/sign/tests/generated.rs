use super::*;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

const VALUES: [i64; 7] = [i64::MIN, -1, 0, 1, 7, i64::MAX - 1, i64::MAX];

const IMMEDIATES: [i64; 9] = [-8, -2, -1, 0, 1, 2, 3, 8, i64::MAX];

const LONGEST: usize = 24;

struct Generated {
    program: Program,
    int_params: Vec<Reg>,
    bool_param: Option<Reg>,
}

struct Generator<'a> {
    rng: &'a mut Rng,
    code: Vec<Op>,
    ints: Vec<Reg>,
    bool_reg: Reg,
    registers: u32,
    target: usize,
}

impl Generator<'_> {
    fn int(&mut self) -> Reg {
        self.rng.pick(&self.ints)
    }

    fn remaining(&self) -> usize {
        self.target.saturating_sub(self.code.len() + 1)
    }

    fn compare(&mut self) {
        let (a, b) = (self.int(), self.int());
        let dst = self.bool_reg;
        self.code.push(match self.rng.below(6) {
            0 => Op::Eq(dst, a, b),
            1 => Op::Ne(dst, a, b),
            2 => Op::Lt(dst, a, b),
            3 => Op::Le(dst, a, b),
            4 => Op::Gt(dst, a, b),
            _ => Op::Ge(dst, a, b),
        });
    }

    fn call(&mut self, dst: Reg) {
        let start = self.int();
        let count = u32::from(
            self.rng.below(2) == 0 && start + 1 < self.registers && start + 1 != self.bool_reg,
        );
        let writebacks = self.rng.below(2) as u32;
        self.code
            .push(Op::Call(dst, Callee::Fn(FnId(0)), start, count, writebacks));
    }

    fn straight(&mut self, dst: Reg) {
        let (a, b) = (self.int(), self.int());
        let value = self.rng.pick(&VALUES);
        let immediate = self.rng.pick(&IMMEDIATES);
        let op = match self.rng.below(19) {
            0 => Op::Int(dst, value),
            1 => Op::Assign(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            2 => Op::Assign(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            3 => Op::AddInt(dst, a, b),
            4 => Op::SubInt(dst, a, b),
            5 => Op::MulInt(dst, a, b),
            6 => Op::AddIntImm(dst, a, immediate),
            7 => Op::SubIntImm(dst, a, immediate),
            8 => Op::MulIntImm(dst, a, immediate),
            9 => Op::DivIntImm(dst, a, immediate),
            10 => Op::RemIntImm(dst, a, immediate),
            11 => Op::NegInt(dst, a),
            12 => Op::Release(dst),
            13 => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            14 => Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            15 => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            16 => Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            17 => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(a),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            _ => return self.call(dst),
        };
        self.code.push(op);
    }

    fn condition(&mut self) {
        match self.rng.below(3) {
            0 => {
                let value = self.rng.below(2) == 0;
                self.code.push(Op::Bool(self.bool_reg, value));
            }
            1 => self.compare(),
            _ => {}
        }
    }

    fn branch(&mut self, depth: usize) {
        self.condition();
        let jump = self.code.len();
        let taken = self.rng.below(2) == 0;
        self.code.push(Op::Jump(0));
        let count = 1 + self.rng.below(3);
        self.items(depth + 1, count);
        if self.rng.below(2) == 0 && self.remaining() >= 2 {
            let skip = self.code.len();
            self.code.push(Op::Jump(0));
            let otherwise = self.code.len() as u32;
            self.code[jump] = if taken {
                Op::JumpIfTrue(self.bool_reg, otherwise)
            } else {
                Op::JumpIfFalse(self.bool_reg, otherwise)
            };
            self.items(depth + 1, count);
            self.code[skip] = Op::Jump(self.code.len() as u32);
        } else {
            let end = self.code.len() as u32;
            self.code[jump] = if taken {
                Op::JumpIfTrue(self.bool_reg, end)
            } else {
                Op::JumpIfFalse(self.bool_reg, end)
            };
        }
    }

    fn range_loop(&mut self, depth: usize) {
        let index = self.int();
        let limit = self.int();
        if index == limit {
            return self.straight(index);
        }
        let start = self.rng.below(2) as i64;
        self.code.push(Op::Int(index, start));
        if self.rng.below(4) == 0 {
            let from = self.int();
            self.code.push(Op::Assign(
                limit,
                Operand {
                    place: Place {
                        root: Root::Local(from),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ));
        } else {
            let end = self.rng.below(5) as i64;
            self.code.push(Op::Int(limit, end));
        }
        let top = self.code.len() as u32;
        let exit = self.code.len();
        self.code.push(Op::JumpIfIntGe(index, limit, 0));
        let count = self.rng.below(3);
        self.items(depth + 1, count);
        match self.rng.below(5) {
            0 => self.straight(index),
            1 => self.straight(limit),
            _ => {}
        }
        self.code.push(Op::IncrementInt(index, top));
        self.code[exit] = Op::JumpIfIntGe(index, limit, self.code.len() as u32);
    }

    fn items(&mut self, depth: usize, count: usize) {
        for _ in 0..count {
            let remaining = self.remaining();
            if remaining == 0 {
                return;
            }
            let choice = self.rng.below(10);
            if choice < 2 && depth < 2 && remaining >= 6 {
                self.range_loop(depth);
            } else if choice < 5 && depth < 2 && remaining >= 3 {
                self.branch(depth);
            } else if choice == 5 {
                self.compare();
            } else {
                let dst = self.int();
                self.straight(dst);
            }
        }
    }
}

fn generate(rng: &mut Rng) -> Generated {
    let registers = 3 + rng.below(4) as u32;
    let bool_first = rng.below(2) == 0;
    let bool_reg = if bool_first { 0 } else { registers - 1 };
    let ints: Vec<Reg> = (0..registers).filter(|reg| *reg != bool_reg).collect();
    let int_param_count = rng.below(3).min(ints.len());
    let (int_params, bool_param): (Vec<Reg>, Option<Reg>) = if bool_first {
        ((1..=int_param_count as u32).collect(), Some(0))
    } else {
        ((0..int_param_count as u32).collect(), None)
    };
    let params = int_params.len() as u32 + u32::from(bool_param.is_some());
    let target = 4 + rng.below(16);
    let mut generator = Generator {
        rng,
        code: Vec::new(),
        ints: ints.clone(),
        bool_reg,
        registers,
        target,
    };
    for reg in 0..registers {
        if reg < params || generator.rng.below(4) == 0 {
            continue;
        }
        if reg == bool_reg {
            let value = generator.rng.below(2) == 0;
            generator.code.push(Op::Bool(reg, value));
        } else {
            let value = generator.rng.pick(&VALUES);
            generator.code.push(Op::Int(reg, value));
        }
    }
    while generator.remaining() > 0 {
        generator.items(0, 1);
    }
    let result = generator.int();
    generator.code.push(Op::Return(result));
    let code = generator.code;
    let writeback_root = generator.rng.pick(&ints);
    let mut program = integer_program(code, registers, params, &[bool_reg]);
    program.writebacks.push(writeback(writeback_root, 0));
    Generated {
        program,
        int_params,
        bool_param,
    }
}

const STEP_BUDGET: usize = 200;

const EXECUTION_BUDGET: usize = 256;

struct Checks<'a> {
    program: &'a Program,
    facts: &'a SignFacts,
    guards: &'a RangeGuards,
    label: &'a str,
}

impl Checks<'_> {
    fn body(&self) -> &Body {
        &self.program.bodies[0]
    }

    fn check(&self, machine: &Machine) {
        let pc = machine.pc;
        let body = self.body();
        assert!(
            self.facts.bound(pc, 0).is_some(),
            "{}: instruction {pc} executed but was analyzed as unreachable\n{}",
            self.label,
            self.listing()
        );
        for (reg, slot) in machine.regs.iter().enumerate() {
            let reg = reg as Reg;
            if self.facts.nonnegative_at(pc, reg) {
                assert!(
                    matches!(slot, Slot::Int(value) if *value >= 0),
                    "{}: r{reg} claimed nonnegative before {pc} {:?} but holds {slot:?}\n{}",
                    self.label,
                    body.code[pc],
                    self.listing()
                );
            }
            if let Some(bound) = self.facts.upper_bound_at(pc, reg) {
                assert!(
                    matches!(slot, Slot::Int(value) if u64::try_from(*value).is_ok_and(|value| value <= bound)),
                    "{}: r{reg} claimed at most {bound} before {pc} {:?} but holds {slot:?}\n{}",
                    self.label,
                    body.code[pc],
                    self.listing()
                );
            }
        }
        if let Op::IncrementInt(reg, _) = body.code[pc]
            && self.guards.step_fits(pc, reg)
        {
            let slot = machine.regs[reg as usize];
            assert!(
                matches!(slot, Slot::Int(value) if value < i64::MAX),
                "{}: the step of r{reg} at {pc} was licensed but it holds {slot:?}\n{}",
                self.label,
                self.listing()
            );
        }
    }

    fn listing(&self) -> String {
        self.body()
            .code
            .iter()
            .enumerate()
            .map(|(pc, op)| format!("{pc:3} {op:?}\n"))
            .collect()
    }
}

struct Tally {
    completed: usize,
    malformed: usize,
    runaway: usize,
    states: usize,
}

fn explore(checks: &Checks<'_>, initial: Machine, tally: &mut Tally) {
    let body = checks.body();
    let mut pending = vec![initial];
    let mut executions = 0;
    while let Some(mut machine) = pending.pop() {
        executions += 1;
        if executions > EXECUTION_BUDGET {
            return;
        }
        let exit = loop {
            if machine.steps == STEP_BUDGET {
                break Exit::Runaway;
            }
            machine.steps += 1;
            tally.states += 1;
            checks.check(&machine);
            match step(body.code[machine.pc], &mut machine) {
                Ok(None) => {}
                Ok(Some((dst, _, _, writebacks))) => {
                    let mut written = vec![dst];
                    for writeback in &checks.program.writebacks[writebacks as usize] {
                        if let Root::Local(root) = writeback.source.place.root {
                            written.push(root);
                        }
                    }
                    for choice in 0..VALUES.len().pow(written.len() as u32) {
                        let mut forked = machine.clone();
                        let mut remaining = choice;
                        for &reg in &written {
                            forked.regs[reg as usize] = Slot::Int(VALUES[remaining % VALUES.len()]);
                            remaining /= VALUES.len();
                        }
                        pending.push(forked);
                    }
                    break Exit::Forked;
                }
                Err(exit) => break exit,
            }
        };
        match exit {
            Exit::Forked => {}
            Exit::Completed => tally.completed += 1,
            Exit::Malformed => tally.malformed += 1,
            Exit::Runaway => tally.runaway += 1,
        }
    }
}

#[test]
#[allow(
    clippy::print_stdout,
    reason = "the oracle's tallies are this test's report under --nocapture"
)]
fn random_programs_never_contradict_a_claimed_fact() {
    let mut tally = Tally {
        completed: 0,
        malformed: 0,
        runaway: 0,
        states: 0,
    };
    let mut programs = 0;
    for seed in [0x5EED_0001_u64, 0x5EED_0002, 0x5EED_0003, 0x5EED_0004] {
        let mut rng = Rng(seed);
        for index in 0..256 {
            let generated = generate(&mut rng);
            let program = &generated.program;
            let body = &program.bodies[0];
            assert!((4..=LONGEST).contains(&body.code.len()));
            let facts = SignFacts::analyze(body, program);
            let guards = RangeGuards::analyze(body, program);
            let label = format!("seed {seed:#x} program {index}");
            let checks = Checks {
                program,
                facts: &facts,
                guards: &guards,
                label: &label,
            };
            let int_choices = VALUES.len().pow(generated.int_params.len() as u32);
            let bool_choices = if generated.bool_param.is_some() { 2 } else { 1 };
            for choice in 0..int_choices * bool_choices {
                let mut regs = vec![Slot::Uninit; body.registers as usize];
                let mut remaining = choice;
                for &param in &generated.int_params {
                    regs[param as usize] = Slot::Int(VALUES[remaining % VALUES.len()]);
                    remaining /= VALUES.len();
                }
                if let Some(param) = generated.bool_param {
                    regs[param as usize] = Slot::Bool(remaining % 2 == 1);
                }
                explore(
                    &checks,
                    Machine {
                        pc: 0,
                        regs,
                        steps: 0,
                    },
                    &mut tally,
                );
            }
            programs += 1;
        }
    }
    assert_eq!(programs, 1024);
    let attempted = tally.completed + tally.runaway;
    println!(
        "{programs} programs, {} states, {} of {attempted} executions completed, {} malformed",
        tally.states, tally.completed, tally.malformed
    );
    assert!(tally.completed * 2 >= attempted);
}
