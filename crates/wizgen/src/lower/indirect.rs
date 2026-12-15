use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{AbiParam, InstBuilder, Signature, Value, types};
use wizexec::compiled::abi;
use wizir::code::{Callee, ParamDecl, ParamMode, Program, Reg, Shape, Type, TypeId};

use super::body::Emit;
use super::layouts::Layouts;
use super::signatures::parts;

pub(super) fn signature(
    module: &impl Module,
    layouts: &mut Layouts,
    program: &Program,
    params: &[TypeId],
    result: TypeId,
    modes: &[ParamDecl],
) -> Result<Signature, String> {
    let pointer = module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native closure ABI requires 64-bit pointers".to_owned());
    }
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    for &ty in params {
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
    for (&ty, param) in params.iter().zip(modes) {
        if param.mode == ParamMode::Inout {
            let layout = layouts.define(&program.world, ty)?;
            signature
                .returns
                .extend(parts(layouts.layout(layout)).into_iter().map(AbiParam::new));
        }
    }
    Ok(signature)
}

impl<M: Module> Emit<'_, '_, '_, M> {
    fn method(
        &mut self,
        dictionary: Value,
        index: u32,
        params: Vec<TypeId>,
        result: TypeId,
    ) -> Result<Value, String> {
        let key = (index, params, result);
        let table = if let Some(&table) = self.compiler.dispatch.get(&key) {
            table
        } else {
            let program = self.compiler.program;
            let bound = &program.bound_calls[index as usize];
            if bound.arms.is_empty() {
                return Err("a bound call has no implementation".to_owned());
            }
            let arms = bound
                .arms
                .iter()
                .map(|&arm| super::references::method_adapter(self.compiler, arm, &key.1, result))
                .collect::<Result<Vec<_>, _>>()?;
            let table = self.compiler.dispatch_table(&arms)?;
            self.compiler.dispatch.insert(key, table);
            table
        };
        let data = self
            .compiler
            .module
            .declare_data_in_func(table, self.b.func);
        let base = self.b.ins().symbol_value(types::I64, data);
        let slot = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            dictionary,
            abi::DICTIONARY_SLOT,
        );
        let offset = self.b.ins().ishl_imm_u(slot, 3);
        let entry = self.b.ins().iadd(base, offset);
        Ok(self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), entry, 0))
    }

    pub(super) fn call_value(
        &mut self,
        dst: Reg,
        callee: Callee,
        start: Reg,
        count: u32,
        writes: u32,
    ) -> Result<(), String> {
        let mut updates = self.updates(writes)?;
        let (callee, params, result, method) = match callee {
            Callee::Value(reg) => {
                let layout = self.read_layout(reg)?;
                let ty = self.compiler.layouts.layout(layout).ty;
                let Some(Shape::Closure(params, result) | Shape::Callable(params, result)) =
                    self.compiler.layouts.types().get(ty)
                else {
                    return Err("a value call needs a closure or callable".to_owned());
                };
                (reg, params.clone(), *result, None)
            }
            Callee::Bound(reg, index) => {
                let params = (start..start + count)
                    .map(|arg| {
                        if let Some(update) = updates.iter().find(|u| u.param == arg - start) {
                            return Ok(self.compiler.layouts.layout(update.target.layout).ty);
                        }
                        self.typing
                            .before(self.pc, arg)
                            .and_then(Type::id)
                            .ok_or("untyped method argument")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let result = self
                    .typing
                    .result(self.pc)
                    .and_then(Type::id)
                    .ok_or("untyped method result")?;
                (reg, params, result, Some(index))
            }
            _ => return Err("invalid indirect call".to_owned()),
        };
        if params.len() != count as usize {
            return Err("an indirect call has the wrong arity".to_owned());
        }
        let signature = signature(
            self.compiler.module,
            &mut self.compiler.layouts,
            self.compiler.program,
            &params,
            result,
            method.map_or(&[][..], |index| {
                &self.compiler.program.bound_calls[index as usize].params
            }),
        )?;
        let signature = self.b.import_signature(signature);
        let closure = self.single(callee)?;
        let code = if let Some(index) = method {
            self.method(closure, index, params, result)?
        } else {
            self.b.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                closure,
                abi::CLOSURE_CODE,
            )
        };
        self.require_frame();
        let mut args = vec![self.ctx, closure];
        let layout = if self.compiler.layouts.types().is_never(result) {
            None
        } else {
            Some(self.compiler.layout(result)?)
        };
        let mut offset = 1 + layout.map_or(0, |id| parts(self.compiler.layouts.layout(id)).len());
        for index in 0..count {
            if let Some(update) = updates.iter_mut().find(|u| u.param == index) {
                let layout = update.target.layout;
                args.extend(self.pass_update(update, None, layout, &mut offset)?);
                continue;
            }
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
        let previous = self.link_caller();
        let call = self.b.ins().call_indirect(signature, code, &args);
        self.unlink_caller(previous);
        let returned = self.b.inst_results(call).to_vec();
        self.status(returned[0]);
        let Some(layout) = layout else {
            let kind = self
                .b
                .ins()
                .iconst(types::I32, abi::TrapKind::Unreachable as i64);
            self.raise(kind);
            return Ok(());
        };
        self.deliver(dst, &updates, &returned, layout, layout)
    }
}
