use cranelift::codegen::ir::{FuncRef, UserFuncName};
use cranelift::module::Module;
use cranelift::prelude::{
    Block, FunctionBuilder, FunctionBuilderContext, Ieee64, InstBuilder, IntCC, Type as Machine,
    Value, Variable, types,
};
use std::collections::{BTreeMap, HashMap};
use wizexec::compiled::abi;
use wizir::code::{Body, Callee, Mode, Number, Op, Operand, Place, Reg, Root};
use wizir::types::branch_target;

use super::layouts::{Form, Scalar};
use super::references::Reference;
use super::{Compiler, Runtime, Typing, arithmetic, signatures};

#[derive(Clone, Copy)]
pub(super) struct Guest<'program> {
    pub(super) body: &'program Body,
    pub(super) instance: super::Instance,
    pub(super) sites: u32,
}

pub(super) const TEMPORARY: Reg = Reg::MAX;

pub(super) struct Emit<'function, 'compile, 'program, M> {
    pub(super) b: FunctionBuilder<'function>,
    pub(super) compiler: &'compile mut Compiler<'program, M>,
    pub(super) runtime: Runtime<FuncRef>,
    pub(super) ctx: Value,
    pub(super) caller_depth: Value,
    pub(super) caller_stack: Option<(Value, Variable)>,
    pub(super) caller: Option<cranelift::codegen::ir::StackSlot>,
    pub(super) closure: Option<Value>,
    pub(super) cells: BTreeMap<Reg, super::cells::Cell>,
    pub(super) guest: Option<Guest<'program>>,
    pub(super) typing: &'compile Typing,
    pub(super) pc: usize,
    pub(super) variables: HashMap<(Reg, usize, Machine), Variable>,
    pub(super) owners: super::owners::Owners,
    pub(super) unwind: BTreeMap<(u32, Option<usize>), Block>,
    pub(super) selected: HashMap<Place, super::vacancy::Selection>,
    pub(super) failed: Block,
}

impl<'function, 'compile, 'program, M: Module> Emit<'function, 'compile, 'program, M> {
    pub(super) fn guest(&self) -> Guest<'program> {
        self.guest
            .expect("a guest instruction belongs to a verified body")
    }

    pub(super) fn begin(
        compiler: &'compile mut Compiler<'program, M>,
        typing: &'compile Typing,
        guest: Option<Guest<'program>>,
        mut b: FunctionBuilder<'function>,
        runtime: Runtime<FuncRef>,
    ) -> (Self, Block) {
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let ctx = b.block_params(entry)[0];
        let caller_depth = b.ins().load(
            types::I32,
            cranelift::codegen::ir::MemFlagsData::trusted(),
            ctx,
            abi::CONTEXT_DEPTH,
        );
        let caller_stack = guest.map(|_| {
            let charge = b.declare_var(types::I64);
            let zero = b.ins().iconst(types::I64, 0);
            b.def_var(charge, zero);
            let cursor = b.ins().load(
                types::I64,
                cranelift::codegen::ir::MemFlagsData::trusted(),
                ctx,
                abi::CONTEXT_STACK_CURSOR,
            );
            (cursor, charge)
        });
        let failed = b.create_block();
        let closure = guest
            .and_then(|g| g.body.site)
            .map(|_| b.block_params(entry)[1]);
        let owners = super::owners::Owners::new(&mut b);
        (
            Self {
                closure,
                caller: None,
                cells: BTreeMap::new(),
                b,
                compiler,
                runtime,
                ctx,
                caller_depth,
                caller_stack,
                guest,
                typing,
                pc: 0,
                variables: HashMap::new(),
                owners,
                unwind: BTreeMap::new(),
                selected: HashMap::new(),
                failed,
            },
            entry,
        )
    }
}

pub(super) fn emit<M: Module>(
    compiler: &mut Compiler<'_, M>,
    frontend: &mut FunctionBuilderContext,
    instance: super::Instance,
    function: cranelift::module::FuncId,
    typing: &Typing,
    sites: u32,
) -> Result<usize, String> {
    let id = instance.body;
    let body = compiler.program.body(id);
    if body.persistent != 0 {
        return Err("native sessions need persistent storage".to_owned());
    }
    let mut context = compiler.module.make_context();
    context.func.signature = compiler
        .module
        .declarations()
        .get_function_decl(function)
        .signature
        .clone();
    context.func.name = UserFuncName::user(0, function.as_u32());
    let runtime = compiler.runtime.imports(compiler.module, &mut context.func);
    let b = FunctionBuilder::new(&mut context.func, frontend);
    let guest = Guest {
        body,
        instance,
        sites,
    };
    let (mut emit, entry) = Emit::begin(compiler, typing, Some(guest), b, runtime);
    emit.bind(entry)?;
    emit.enter()?;
    emit.instructions()?;
    emit.exits()?;
    emit.b.seal_all_blocks();
    emit.b.finalize(emit.compiler.module.target_config());
    compiler
        .module
        .define_function(function, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .ok_or("the native backend returned no frame layout")?;
    Ok(frame.frame_to_fp_offset as usize + crate::NATIVE_FRAME_SETUP)
}

impl<M: Module> Emit<'_, '_, '_, M> {
    fn instructions(&mut self) -> Result<(), String> {
        let mut blocks = BTreeMap::new();
        for (pc, &op) in self.guest().body.code.iter().enumerate() {
            if self.typing.reachable(pc)
                && let Some(target) = branch_target(op)
            {
                blocks
                    .entry(target)
                    .or_insert_with(|| self.b.create_block());
            }
        }
        let mut flowing = true;
        let mut ran = None;
        for (pc, &op) in self.guest().body.code.iter().enumerate() {
            if !self.typing.reachable(pc) {
                continue;
            }
            self.pc = pc;
            if let Some(&block) = blocks.get(&(pc as u32)) {
                if flowing {
                    self.b.ins().jump(block, &[]);
                }
                self.b.switch_to_block(block);
            } else if !flowing {
                return Err(format!("no predecessor for instruction {pc}"));
            }
            if flowing && ran.is_some() {
                self.collect_retired(None, ran);
            }
            ran = Some(pc);
            match op {
                Op::Jump(target) | Op::BackEdge(target) | Op::IncrementInt(_, target) => {
                    if let Op::IncrementInt(reg, _) = op {
                        let index = self.single(reg)?;
                        let next = self.b.ins().iadd_imm_s(index, 1);
                        self.set(reg, &[next]);
                    }
                    if matches!(op, Op::BackEdge(_) | Op::IncrementInt(..)) {
                        self.charge_iteration();
                    } else if target as usize <= pc {
                        self.checkpoint();
                    }
                    self.b.ins().jump(blocks[&target], &[]);
                }
                Op::JumpIfTrue(reg, target) | Op::JumpIfFalse(reg, target) => {
                    let cond = self.single(reg)?;
                    self.branch(
                        cond,
                        blocks[&target],
                        matches!(op, Op::JumpIfTrue(..)),
                        target as usize <= pc,
                    );
                }
                Op::JumpIfIntGe(left, right, target) => {
                    let (left, right) = (self.single(left)?, self.single(right)?);
                    let cond = self
                        .b
                        .ins()
                        .icmp(IntCC::SignedGreaterThanOrEqual, left, right);
                    self.branch(cond, blocks[&target], true, target as usize <= pc);
                }
                Op::Return(reg) => self.finish(reg)?,
                Op::Call(_, Callee::Builtin(id), reg, 1, _)
                    if self.compiler.program.world.builtins[id.0 as usize].row.kind
                        == wizir::builtin::Builtin::Panic =>
                {
                    self.panic(reg)?;
                }
                Op::Panic(reg) => self.panic(reg)?,
                Op::Unreachable => {
                    let kind = self
                        .b
                        .ins()
                        .iconst(types::I32, abi::TrapKind::Unreachable as i64);
                    self.raise(kind);
                }
                _ => self
                    .instruction(op)
                    .map_err(|error| format!("at instruction {pc}: {error}"))?,
            }
            flowing = self.typing.continues(pc);
        }
        if flowing {
            return Err("native body falls off its end".to_owned());
        }
        Ok(())
    }

    pub(super) fn panic(&mut self, reg: Reg) -> Result<(), String> {
        let layout = self.read_layout(reg)?;
        if self.compiler.layouts.layout(layout).form != Form::Text {
            let kind = self
                .b
                .ins()
                .iconst(types::I32, abi::TrapKind::InvalidPanicMessage as i64);
            self.raise(kind);
            return Ok(());
        }
        let message = self.single(reg)?;
        let site = self.site();
        self.b
            .ins()
            .call(self.runtime.panic, &[self.ctx, message, site]);
        self.propagate();
        Ok(())
    }

    fn branch(&mut self, condition: Value, target: Block, when: bool, back: bool) {
        let next = self.b.create_block();
        let taken = if back { self.b.create_block() } else { target };
        let (yes, no) = if when { (taken, next) } else { (next, taken) };
        self.b.ins().brif(condition, yes, &[], no, &[]);
        if back {
            self.b.switch_to_block(taken);
            self.checkpoint();
            self.b.ins().jump(target, &[]);
        }
        self.b.switch_to_block(next);
    }

    fn instruction(&mut self, op: Op) -> Result<(), String> {
        match op {
            Op::Int(dst, value) => {
                let value = self.b.ins().iconst(types::I64, value);
                self.write(dst, &[value])
            }
            Op::Bool(dst, value) => {
                let value = self.b.ins().iconst(types::I8, i64::from(value));
                self.write(dst, &[value])
            }
            Op::Float(dst, value) => {
                let value = self.b.ins().f64const(Ieee64::with_bits(value.to_bits()));
                self.write(dst, &[value])
            }
            Op::FnRef(dst, id) => self.reference(dst, Reference::Function(id.0)),
            Op::BuiltinRef(dst, id) => self.reference(dst, Reference::Builtin(id.0)),
            Op::StructCtorRef(dst, id) => self.reference(dst, Reference::Struct(id.0)),
            Op::ConstRef(dst, id) => self.constant(dst, id),
            Op::Numeric(dst, left, right, op) => self.numeric(dst, left, Some(right), op),
            Op::NumericUnary(dst, left, op) => self.numeric(dst, left, None, op),
            Op::Number(dst, index) => {
                let number = self.compiler.program.numbers[index as usize];
                self.number(dst, number)
            }
            Op::Unit(dst) => self.write(dst, &[]),
            Op::Concat(dst, start, count) => self.render(dst, start, count, None),
            Op::Format(dst, source, spec) => self.render(
                dst,
                source,
                1,
                Some(self.compiler.program.specs[spec as usize]),
            ),
            Op::Str(dst, index) => {
                let id = self.result_layout()?;
                let value = self.static_value(id, super::Static::String(index))?;
                self.write(dst, &[value])
            }
            Op::ReadPath(dst, operand) => self.read_path(dst, operand),
            Op::Assign(dst, operand) | Op::Load(dst, operand) => self.assign(dst, operand),
            Op::Store(target, operand) => {
                self.replace(target, operand)?;
                if let Root::Local(reg) = target.root {
                    self.forget_shadow(reg);
                }
                Ok(())
            }
            Op::WritePath(target, operand) => self.replace(target, operand),
            Op::TupleWrite(root, path, tuple, selected, _) => {
                self.replace(
                    Place { root, path },
                    Operand::at(Root::Local(tuple), selected, Mode::Move),
                )?;
                if let (Root::Local(reg), 0) = (root, path) {
                    self.forget_shadow(reg);
                }
                Ok(())
            }
            Op::Set(dst) | Op::Deque(dst) => self.empty_store(dst),
            Op::CheckPlace(root, path) => self.check_place(root, path),
            Op::Decompose(dst, source, _) => self.decompose(dst, source),
            Op::List(dst, start, count) => self.list(dst, start, count),
            Op::MapLit(dst, start, pairs, cleanup) => self.map_literal(dst, start, pairs, cleanup),
            Op::IterAdvance(dst, source) => self.store_advance(dst, source),
            Op::IterLen(dst, source) => self.iter_len(dst, source),
            Op::IterElem(dst, source, index) => self.iter_elem(dst, source, index),
            Op::Some(dst, source) => self.some(dst, source),
            Op::VariantRef(dst, id, tag)
                if self.compiler.program.enum_variant_arity(id, tag) == Some(0) =>
            {
                self.construct(dst, tag, 0, 0, Mode::Move)
            }
            Op::VariantRef(dst, id, tag) => self.reference(dst, Reference::Variant(id.0, tag)),
            Op::None(dst) => self.construct(dst, 1, 0, 0, Mode::Move),
            Op::ScopeEnter => self.scope(abi::ScopeAction::Enter),
            Op::ScopeExit => self.scope(abi::ScopeAction::Exit),
            Op::Supervise(dst, source, policy) => self.supervise(dst, source, policy),
            Op::Spawn(dst, source) => self.spawn(dst, source),
            Op::Closure(dst, body, captures) => self.make_closure(dst, body, captures),
            Op::Dictionary(dst, conformance, start, count) => {
                self.dictionary(dst, conformance, start, count)
            }
            Op::Call(dst, Callee::Dictionary(index), start, count, writes) => {
                let program = self.compiler.program;
                let function = program.dictionary_calls[index as usize].function;
                self.call(dst, program.fns[function.0 as usize], start, count, writes)
            }
            Op::Call(
                dst,
                callee @ (Callee::Value(_) | Callee::Bound(..)),
                start,
                count,
                writes,
            ) => self.call_value(dst, callee, start, count, writes),
            Op::Release(reg) => {
                if self.cells.contains_key(&reg) {
                    Ok(())
                } else {
                    self.release_binding(reg)
                }
            }
            Op::Call(dst, Callee::Builtin(id), start, count, writes) => {
                self.builtin(dst, id, start, count, writes)
            }
            Op::Call(dst, Callee::Fn(function), start, count, writes) => self.call(
                dst,
                self.compiler.program.fns[function.0 as usize],
                start,
                count,
                writes,
            ),
            Op::CallDefault(dst, id) => self.call(dst, id, 0, 0, 0),
            Op::Call(dst, Callee::Struct(_), start, count, _) | Op::Tuple(dst, start, count) => {
                self.construct(dst, 0, start, count, Mode::Move)
            }
            Op::Call(dst, Callee::Variant(_, tag), start, count, _) => {
                self.construct(dst, tag, start, count, Mode::Move)
            }
            Op::IsVariant(dst, source, _, tag) => self.variant(dst, source, tag),
            Op::Cleanup(_, plan) => self.clean(plan),
            Op::AddInt(dst, a, b)
            | Op::SubInt(dst, a, b)
            | Op::MulInt(dst, a, b)
            | Op::DivInt(dst, a, b)
            | Op::RemInt(dst, a, b)
            | Op::AddFloat(dst, a, b)
            | Op::SubFloat(dst, a, b)
            | Op::MulFloat(dst, a, b)
            | Op::DivFloat(dst, a, b)
            | Op::RemFloat(dst, a, b)
            | Op::Eq(dst, a, b)
            | Op::Ne(dst, a, b)
            | Op::Lt(dst, a, b)
            | Op::Le(dst, a, b)
            | Op::Gt(dst, a, b)
            | Op::Ge(dst, a, b) => self.arithmetic(op, dst, a, Some(b)),
            Op::AddIntImm(dst, a, _)
            | Op::SubIntImm(dst, a, _)
            | Op::MulIntImm(dst, a, _)
            | Op::DivIntImm(dst, a, _)
            | Op::RemIntImm(dst, a, _)
            | Op::NegInt(dst, a)
            | Op::NegFloat(dst, a)
            | Op::Not(dst, a) => self.arithmetic(op, dst, a, None),
            Op::Jump(..)
            | Op::BackEdge(..)
            | Op::IncrementInt(..)
            | Op::JumpIfTrue(..)
            | Op::JumpIfFalse(..)
            | Op::JumpIfIntGe(..)
            | Op::Return(..)
            | Op::Panic(..)
            | Op::Unreachable => unreachable!("control flow is lowered at block boundaries"),
        }
    }

    fn number(&mut self, dst: Reg, number: Number) -> Result<(), String> {
        let layout = self.result_layout()?;
        let parts = signatures::parts(self.compiler.layouts.layout(layout));
        let values = match number {
            Number::Fixed(int) => parts
                .into_iter()
                .enumerate()
                .map(|(i, ty)| {
                    let bits = (int.bits() >> (64 * i)) as u64;
                    self.b.ins().iconst(ty, bits as i64)
                })
                .collect::<Vec<_>>(),
            Number::Raw(raw) => {
                let bits = raw.bits();
                let value = if parts[0] == types::F32 {
                    self.b
                        .ins()
                        .f32const(cranelift::prelude::Ieee32::with_bits(bits as u32))
                } else {
                    self.b.ins().f64const(Ieee64::with_bits(bits))
                };
                vec![value]
            }
        };
        self.write(dst, &values)
    }

    fn arithmetic(&mut self, op: Op, dst: Reg, a: Reg, b: Option<Reg>) -> Result<(), String> {
        let layout = self.read_layout(a)?;
        let form = self.compiler.layouts.layout(layout).form;
        if form == Form::Text {
            return self.compare_text(op, dst, a, b.ok_or("missing text operand")?);
        }
        let Form::Scalar(scalar) = form else {
            return self.compare_aggregate(op, dst, a, b.ok_or("missing comparison operand")?);
        };
        if let Scalar::Fixed(kind) = scalar
            && kind.bits() == 128
        {
            return self.wide_compare(
                op,
                dst,
                a,
                b.ok_or("missing integer operand")?,
                kind.is_signed(),
            );
        }
        let (left, right) = if scalar == Scalar::Unit {
            let unit = self.b.ins().iconst(types::I8, 0);
            (unit, Some(unit))
        } else {
            (self.single(a)?, b.map(|reg| self.single(reg)).transpose()?)
        };
        let trap = self.b.create_block();
        self.b.append_block_param(trap, types::I32);
        let result = arithmetic::emit(
            &mut self.b,
            op,
            scalar,
            left,
            right,
            trap,
            self.runtime.rem_float,
        )?;
        if matches!(
            op,
            Op::Eq(..)
                | Op::Ne(..)
                | Op::Lt(..)
                | Op::Le(..)
                | Op::Gt(..)
                | Op::Ge(..)
                | Op::NegFloat(..)
                | Op::Not(..)
        ) {
            return self.write(dst, &[result]);
        }
        let next = self.b.create_block();
        self.b.ins().jump(next, &[]);
        self.b.switch_to_block(trap);
        let kind = self.b.block_params(trap)[0];
        self.raise(kind);
        self.b.switch_to_block(next);
        self.write(dst, &[result])
    }
}
