use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{AbiParam, InstBuilder, Signature, types};
use wizexec::compiled::abi;
use wizir::code::{Program, Reg, Shape, Type, TypeId};

use super::body::Emit;
use super::layouts::Layouts;
use super::signatures::parts;

pub(super) fn signature(
    module: &impl Module,
    layouts: &mut Layouts,
    program: &Program,
    ty: TypeId,
) -> Result<Signature, String> {
    let pointer = module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native closure ABI requires 64-bit pointers".to_owned());
    }
    let (params, result) = match layouts.types().get(ty) {
        Some(Shape::Closure(params, result) | Shape::Callable(params, result)) => {
            (params.clone(), *result)
        }
        _ => return Err("an indirect call needs a closure or callable type".to_owned()),
    };
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    for ty in params {
        if matches!(layouts.types().get(ty), Some(Shape::Never)) {
            continue;
        }
        let layout = layouts.define(&program.world, ty)?;
        signature
            .params
            .extend(parts(layouts.layout(layout)).into_iter().map(AbiParam::new));
    }
    signature.returns.push(AbiParam::new(types::I32));
    if !matches!(layouts.types().get(result), Some(Shape::Never)) {
        let layout = layouts.define(&program.world, result)?;
        signature
            .returns
            .extend(parts(layouts.layout(layout)).into_iter().map(AbiParam::new));
    }
    Ok(signature)
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn call_value(
        &mut self,
        dst: Reg,
        callee: Reg,
        start: Reg,
        count: u32,
        writes: u32,
    ) -> Result<(), String> {
        if writes != 0 {
            return Err("a value call cannot have writebacks".to_owned());
        }
        let callee_layout = self.read_layout(callee)?;
        let ty = self.compiler.layouts.layout(callee_layout).ty;
        let (arity, result) = match self.compiler.layouts.types().get(ty) {
            Some(Shape::Closure(params, result) | Shape::Callable(params, result)) => {
                (params.len(), *result)
            }
            _ => return Err("a value call needs a closure or callable".to_owned()),
        };
        if arity != count as usize {
            return Err("a value call has the wrong argument count".to_owned());
        }
        let signature = signature(
            self.compiler.module,
            &mut self.compiler.layouts,
            self.compiler.program,
            ty,
        )?;
        let signature = self.b.import_signature(signature);
        let closure = self.single(callee)?;
        let code = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            closure,
            abi::CLOSURE_CODE,
        );
        self.require_frame();
        let mut args = vec![self.ctx, closure];
        for index in 0..count {
            let reg = start + index;
            let values = self.read(reg)?;
            if let Some(&owner) = values.first() {
                let layout = self.read_layout(reg)?;
                if self.counted_layout(layout) {
                    if reg == callee
                        || matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_)))
                    {
                        self.retain(owner);
                    } else {
                        self.take(reg);
                    }
                }
            }
            args.extend(values);
        }
        let body = self.guest().body;
        let span = body.spans[self.pc];
        for (i, word) in [body.module.0, span.start, span.end]
            .into_iter()
            .enumerate()
        {
            let value = self.b.ins().iconst(types::I32, i64::from(word));
            self.b.ins().store(
                MemFlagsData::trusted(),
                value,
                self.ctx,
                abi::INDIRECT_SOURCE + 4 * i as i32,
            );
        }
        let call = self.b.ins().call_indirect(signature, code, &args);
        let returned = self.b.inst_results(call).to_vec();
        self.status(returned[0]);
        if matches!(
            self.compiler.layouts.types().get(result),
            Some(Shape::Never)
        ) {
            let kind = self
                .b
                .ins()
                .iconst(types::I32, abi::TrapKind::Unreachable as i64);
            self.raise(kind);
            return Ok(());
        }
        self.write(dst, &returned[1..])
    }
}
