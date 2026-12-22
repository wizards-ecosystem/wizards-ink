use cranelift::codegen::ir::{MemFlagsData, Signature, StackSlotData, StackSlotKind, UserFuncName};
use cranelift::module::{FuncId, Linkage, Module};
use cranelift::prelude::{
    AbiParam, FunctionBuilder, FunctionBuilderContext, InstBuilder, IntCC, Value, types,
};
use wizexec::compiled::abi;
use wizexec::compiled::fault::TextOp;
use wizir::builtin::Builtin as B;
use wizir::code::{Reg, Shape, Type, TypeId};

use super::body::Emit;
use super::layouts::Form;
use super::unwind::zero;
use super::{Compiler, indirect, signatures};

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn spawn(&mut self, dst: Reg, source: Reg) -> Result<(), String> {
        let Some(Type::Owned(closure_ty)) = self.typing.before(self.pc, source) else {
            return Err("spawn needs an owned closure".to_owned());
        };
        let result = match self.compiler.layouts.types().get(closure_ty) {
            Some(Shape::Closure(params, result)) if params.is_empty() => *result,
            _ => return Err("spawn needs a zero-argument closure".to_owned()),
        };
        let task_layout = self.result_layout()?;
        if !matches!(self.compiler.layouts.layout(task_layout).form, Form::Task { result: ty } if ty == result)
        {
            return Err("spawn result does not match its closure".to_owned());
        }
        let thunk = self.task_thunk(closure_ty, result)?;
        let closure = self.single(source)?;
        let layout = self.b.ins().iconst(types::I32, i64::from(task_layout.0));
        let site = self.site();
        let call = self.b.ins().call(
            self.runtime.spawn,
            &[self.ctx, closure, thunk, layout, site],
        );
        let task = self.b.inst_results(call)[0];
        self.allocated(task);
        self.release(source);
        self.write(dst, &[task])
    }

    pub(super) fn supervise(
        &mut self,
        dst: Reg,
        source: Reg,
        policy: Option<Reg>,
    ) -> Result<(), String> {
        let Some(Type::Owned(closure_ty)) = self.typing.before(self.pc, source) else {
            return Err("supervise needs an owned closure".to_owned());
        };
        let result = match self.compiler.layouts.types().get(closure_ty) {
            Some(Shape::Closure(params, result)) if params.is_empty() => *result,
            _ => return Err("supervise needs a zero-argument closure".to_owned()),
        };
        let world = &self.compiler.program.world;
        let task = self.compiler.layouts.task(world, result)?;
        self.compiler.layouts.fault(world)?;
        let outcome = self.result_layout()?;
        if !matches!(self.compiler.layouts.layout(outcome).form, Form::Enum { declaration } if declaration == world.result)
        {
            return Err("supervise needs a Result outcome".to_owned());
        }
        let thunk = self.task_thunk(closure_ty, result)?;
        let closure = self.single(source)?;
        let policy_value = if let Some(reg) = policy {
            self.single(reg)?
        } else {
            self.b.ins().iconst(types::I64, 0)
        };
        let task = self.b.ins().iconst(types::I32, i64::from(task.0));
        let outcome_layout = self.b.ins().iconst(types::I32, i64::from(outcome.0));
        let site = self.site();
        let call = self.b.ins().call(
            self.runtime.supervise,
            &[
                self.ctx,
                closure,
                thunk,
                task,
                outcome_layout,
                policy_value,
                site,
            ],
        );
        let result = self.b.inst_results(call)[0];
        self.take(source);
        self.allocated(result);
        if let Some(reg) = policy {
            self.release(reg);
        }
        self.write(dst, &[result])
    }

    fn task_thunk(&mut self, closure_ty: TypeId, result: TypeId) -> Result<Value, String> {
        let adapter = if let Some(&adapter) = self.compiler.task_entries.get(&closure_ty) {
            adapter
        } else {
            let adapter =
                define_adapter(self.compiler, closure_ty, &[], result, AdapterKind::Task)?;
            self.compiler.task_entries.insert(closure_ty, adapter);
            adapter
        };
        let adapter = self
            .compiler
            .module
            .declare_func_in_func(adapter, self.b.func);
        Ok(self.b.ins().func_addr(types::I64, adapter))
    }

    pub(super) fn task_handle(&mut self, dst: Reg, source: Reg, join: bool) -> Result<(), String> {
        let handle = self.single(source)?;
        let layout = self.read_layout(source)?;
        let Form::Task { result } = self.compiler.layouts.layout(layout).form else {
            return Err("task operation needs a task handle".to_owned());
        };
        let call = if join {
            let held = self.b.ins().iconst(types::I32, i64::from(layout.0));
            self.b
                .ins()
                .call(self.runtime.join, &[self.ctx, handle, held])
        } else {
            self.b.ins().call(self.runtime.cancel, &[self.ctx, handle])
        };
        let status = self.b.inst_results(call)[0];
        let failed = self.b.create_block();
        let ready = self.b.create_block();
        self.b.ins().brif(status, failed, &[], ready, &[]);
        self.b.switch_to_block(failed);
        self.b.set_cold_block(failed);
        self.release(source);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        self.suspended_failure();
        self.b.switch_to_block(ready);
        if !join {
            self.release(source);
            return self.write(dst, &[]);
        }
        if matches!(
            self.compiler.layouts.types().get(result),
            Some(Shape::Never)
        ) {
            self.release(source);
            let kind = self
                .b
                .ins()
                .iconst(types::I32, abi::TrapKind::Unreachable as i64);
            self.raise(kind);
            return Ok(());
        }
        let result_layout = self.compiler.layout(result)?;
        let address = self.b.ins().iadd_imm_s(handle, i64::from(abi::TASK_RESULT));
        let values = self.load_element(address, result_layout);
        if self.counted_layout(result_layout) {
            let empty = self.b.ins().iconst(types::I64, 0);
            self.b
                .ins()
                .store(MemFlagsData::trusted(), empty, address, 0);
        }
        self.release(source);
        self.write(dst, &values)
    }

    pub(super) fn fault(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        let fault = self.single(start)?;
        match kind {
            B::FaultKind => {
                let layout = self.result_layout()?;
                let Form::Enum { declaration } = self.compiler.layouts.layout(layout).form else {
                    return Err("fault kind needs an enum result".to_owned());
                };
                if declaration != self.compiler.program.world.fault_kind {
                    return Err("fault kind needs FaultKind".to_owned());
                }
                let variants = self.compiler.layouts.layout(layout).variants.len();
                if variants == 0
                    || self
                        .compiler
                        .layouts
                        .layout(layout)
                        .variants
                        .iter()
                        .any(|v| v.as_ref().is_none_or(|v| !v.fields.is_empty()))
                {
                    return Err("FaultKind needs fieldless variants".to_owned());
                }
                let call = self.b.ins().call(self.runtime.fault_kind, &[fault]);
                let tag = self.b.inst_results(call)[0];
                let done = self.b.create_block();
                self.b.append_block_param(done, types::I64);
                for variant in 0..variants {
                    let chosen = self.b.create_block();
                    let next = self.b.create_block();
                    let matches = self.b.ins().icmp_imm_s(IntCC::Equal, tag, variant as i64);
                    self.b.ins().brif(matches, chosen, &[], next, &[]);
                    self.b.switch_to_block(chosen);
                    let value =
                        self.static_value(layout, super::Static::Variant(variant as u32))?;
                    self.b.ins().jump(done, &[value.into()]);
                    self.b.switch_to_block(next);
                }
                let trap = self
                    .b
                    .ins()
                    .iconst(types::I32, abi::TrapKind::Unreachable as i64);
                self.raise(trap);
                self.b.switch_to_block(done);
                let value = self.b.block_params(done)[0];
                self.write(dst, &[value])
            }
            B::FaultRestarts => {
                let call = self.b.ins().call(self.runtime.fault_restarts, &[fault]);
                let restarts = self.b.inst_results(call)[0];
                self.write(dst, &[restarts])
            }
            B::FaultMessage | B::FaultSummary | B::FaultReport | B::FaultSite => {
                let layout = self.result_layout()?;
                if self.compiler.layouts.layout(layout).form != Form::Text {
                    return Err("fault text needs a String result".to_owned());
                }
                let operation = match kind {
                    B::FaultMessage => TextOp::Message,
                    B::FaultSummary => TextOp::Summary,
                    B::FaultReport => TextOp::Report,
                    B::FaultSite => TextOp::Site,
                    _ => unreachable!(),
                };
                let layout = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let operation = self.b.ins().iconst(types::I32, operation as i64);
                let call = self.b.ins().call(
                    self.runtime.fault_text,
                    &[self.ctx, fault, layout, operation],
                );
                let text = self.b.inst_results(call)[0];
                self.allocated(text);
                self.write(dst, &[text])
            }
            B::FaultSuppressed => {
                let world = &self.compiler.program.world;
                let fault_layout = self.compiler.layouts.fault(world)?;
                let layout = self.result_layout()?;
                let Form::Sequence { element } = self.compiler.layouts.layout(layout).form else {
                    return Err("suppressed faults need a List result".to_owned());
                };
                if self.compiler.layouts.layout(fault_layout).ty != element {
                    return Err("suppressed faults need List<Fault>".to_owned());
                }
                let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.fault_suppressed, &[self.ctx, fault, id]);
                let buffer = self.b.inst_results(call)[0];
                self.allocated(buffer);
                self.full_buffer(dst, buffer)
            }
            B::FaultPropagate => {
                self.b
                    .ins()
                    .call(self.runtime.fault_propagate, &[self.ctx, fault]);
                self.propagate();
                Ok(())
            }
            _ => Err(format!("unsupported native fault builtin {kind:?}")),
        }
    }
}

#[derive(Clone, Copy)]
enum AdapterKind {
    Task,
    Callback,
}

pub(super) fn define_callback(
    compiler: &mut Compiler<'_, impl Module>,
    closure_ty: TypeId,
) -> Result<FuncId, String> {
    let (params, result) = match compiler.layouts.types().get(closure_ty) {
        Some(Shape::Closure(params, result) | Shape::Callable(params, result)) => {
            (params.clone(), *result)
        }
        _ => return Err("a callback needs a callable type".to_owned()),
    };
    define_adapter(compiler, closure_ty, &params, result, AdapterKind::Callback)
}

fn define_adapter<M: Module>(
    compiler: &mut Compiler<'_, M>,
    closure_ty: TypeId,
    params: &[TypeId],
    result: TypeId,
    kind: AdapterKind,
) -> Result<FuncId, String> {
    let program = compiler.program;
    let indirect = indirect::signature(
        compiler.module,
        &mut compiler.layouts,
        program,
        params,
        result,
        &[],
    )?;
    let pointer = compiler.module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native closure adapter needs 64-bit pointers".to_owned());
    }
    let parameters = match kind {
        AdapterKind::Task => 3,
        AdapterKind::Callback => 4,
    };
    let signature = packed_signature(compiler.module, parameters);
    let name = match kind {
        AdapterKind::Task => format!("wizzy_task_{}", closure_ty.0),
        AdapterKind::Callback => format!("wizzy_callback_{}", closure_ty.0),
    };
    let function = compiler
        .module
        .declare_function(&name, Linkage::Local, &signature)
        .map_err(|error| error.to_string())?;
    let mut context = compiler.module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, function.as_u32());
    let mut frontend = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let ctx = builder.block_params(entry)[0];
    let closure = builder.block_params(entry)[1];
    let destination = builder.block_params(entry)[2];
    let code = builder.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        closure,
        abi::CLOSURE_CODE,
    );
    let callee = builder.import_signature(indirect);
    let mut arguments = vec![ctx, closure];
    if matches!(kind, AdapterKind::Callback) {
        let input = builder.block_params(entry)[3];
        for (index, &ty) in params.iter().enumerate() {
            if compiler.layouts.types().is_never(ty) {
                continue;
            }
            let layout = compiler.layout(ty)?;
            let offset = index
                .checked_mul(24)
                .and_then(|bytes| i32::try_from(bytes).ok())
                .ok_or("callback arguments exceed i32")?;
            let mut at = offset;
            for machine in signatures::parts(compiler.layouts.layout(layout)) {
                arguments.push(
                    builder
                        .ins()
                        .load(machine, MemFlagsData::trusted(), input, at),
                );
                at = at
                    .checked_add(
                        i32::try_from(machine.bytes())
                            .map_err(|_| "callback argument exceeds i32")?,
                    )
                    .ok_or("callback arguments exceed i32")?;
            }
        }
    }
    let call = builder.ins().call_indirect(callee, code, &arguments);
    let returned = builder.inst_results(call).to_vec();
    let status = returned[0];
    let failed = builder.create_block();
    let ready = builder.create_block();
    builder.ins().brif(status, failed, &[], ready, &[]);
    builder.switch_to_block(failed);
    builder.ins().return_(&[status]);
    builder.switch_to_block(ready);
    if !matches!(compiler.layouts.types().get(result), Some(Shape::Never)) {
        let layout = compiler.layout(result)?;
        let mut offset = 0_i32;
        for (ty, &value) in signatures::parts(compiler.layouts.layout(layout))
            .into_iter()
            .zip(&returned[1..])
        {
            builder
                .ins()
                .store(MemFlagsData::trusted(), value, destination, offset);
            offset += i32::try_from(ty.bytes()).map_err(|_| "adapter result exceeds i32")?;
        }
    }
    builder.ins().return_(&[status]);
    builder.seal_all_blocks();
    builder.finalize(compiler.module.target_config());
    finish_adapter(compiler, function, context)
}

fn packed_signature(module: &impl Module, parameters: usize) -> Signature {
    let mut signature = module.make_signature();
    signature.params = vec![AbiParam::new(types::I64); parameters];
    signature.returns = vec![AbiParam::new(types::I32)];
    signature
}

/// The code of a function value held at a type other than its own.
pub(super) fn define_bridge(
    compiler: &mut Compiler<'_, impl Module>,
    held: TypeId,
) -> Result<FuncId, String> {
    let (params, result) = match compiler.layouts.types().get(held) {
        Some(Shape::Closure(params, result) | Shape::Callable(params, result)) => {
            (params.clone(), *result)
        }
        _ => return Err("a bridge needs a callable type".to_owned()),
    };
    let signature = indirect::signature(
        compiler.module,
        &mut compiler.layouts,
        compiler.program,
        &params,
        result,
        &[],
    )?;
    let function = compiler
        .module
        .declare_function(
            &format!("wizzy_bridge_{}", held.0),
            Linkage::Local,
            &signature,
        )
        .map_err(|error| error.to_string())?;
    let mut context = compiler.module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, function.as_u32());
    let [convert, answer] = [
        compiler.runtime.bridge_arguments,
        compiler.runtime.bridge_result,
    ]
    .map(|id| compiler.module.declare_func_in_func(id, &mut context.func));
    let packed = packed_signature(compiler.module, 4);
    let mut frontend = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let supplied = builder.block_params(entry).to_vec();
    let bytes = params
        .len()
        .checked_mul(24)
        .and_then(|bytes| i32::try_from(bytes).ok())
        .ok_or("bridged arguments exceed i32")?;
    let [input, output, entered] = [bytes as u32, 24, 8].map(|size| {
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        builder.ins().stack_addr(types::I64, slot, 0)
    });
    let mut values = supplied[2..].iter();
    for (index, &ty) in params.iter().enumerate() {
        if compiler.layouts.types().is_never(ty) {
            continue;
        }
        let layout = compiler.layout(ty)?;
        let mut at = index as i32 * 24;
        for machine in signatures::parts(compiler.layouts.layout(layout)) {
            let &value = values.next().ok_or("a bridged argument is missing")?;
            builder
                .ins()
                .store(MemFlagsData::trusted(), value, input, at);
            at += machine.bytes() as i32;
        }
    }
    let layout = compiler.layout(held)?;
    let layout = builder.ins().iconst(types::I32, i64::from(layout.0));
    let (ctx, closure) = (supplied[0], supplied[1]);
    let flags = MemFlagsData::trusted();
    let failed = builder.create_block();
    let status = builder.append_block_param(failed, types::I32);
    let proceed = |builder: &mut FunctionBuilder<'_>, call| {
        let status = builder.inst_results(call)[0];
        let next = builder.create_block();
        builder
            .ins()
            .brif(status, failed, &[status.into()], next, &[]);
        builder.switch_to_block(next);
        next
    };
    let call = builder
        .ins()
        .call(convert, &[ctx, closure, layout, input, entered]);
    proceed(&mut builder, call);
    let packed = builder.import_signature(packed);
    let code = builder.ins().load(types::I64, flags, entered, 0);
    let target = builder
        .ins()
        .load(types::I64, flags, closure, abi::BRIDGE_TARGET as i32);
    let call = builder
        .ins()
        .call_indirect(packed, code, &[ctx, target, output, input]);
    proceed(&mut builder, call);
    let call = builder.ins().call(answer, &[ctx, closure, layout, output]);
    let ready = proceed(&mut builder, call);
    let results = if compiler.layouts.types().is_never(result) {
        Vec::new()
    } else {
        let layout = compiler.layout(result)?;
        signatures::parts(compiler.layouts.layout(layout))
    };
    for block in [ready, failed] {
        builder.switch_to_block(block);
        let mut at = 0;
        let mut returned = vec![if block == ready {
            builder.ins().iconst(types::I32, i64::from(abi::RETURNED))
        } else {
            status
        }];
        for &machine in &results {
            returned.push(if block == ready {
                builder
                    .ins()
                    .load(machine, MemFlagsData::trusted(), output, at)
            } else {
                zero(&mut builder, machine)
            });
            at += machine.bytes() as i32;
        }
        builder.ins().return_(&returned);
    }
    builder.seal_all_blocks();
    builder.finalize(compiler.module.target_config());
    finish_adapter(compiler, function, context)
}

fn finish_adapter(
    compiler: &mut Compiler<'_, impl Module>,
    function: FuncId,
    mut context: cranelift::codegen::Context,
) -> Result<FuncId, String> {
    compiler
        .module
        .define_function(function, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .ok_or("native closure adapter has no frame layout")?;
    compiler.adapter_frame = compiler
        .adapter_frame
        .max(frame.frame_to_fp_offset as usize + crate::NATIVE_FRAME_SETUP);
    Ok(function)
}
