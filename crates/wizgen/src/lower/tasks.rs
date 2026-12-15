use cranelift::codegen::ir::{MemFlagsData, UserFuncName};
use cranelift::module::{FuncId, Linkage, Module};
use cranelift::prelude::{AbiParam, FunctionBuilder, FunctionBuilderContext, InstBuilder, types};
use wizexec::compiled::abi;
use wizir::code::{Reg, Shape, Type, TypeId};

use super::body::Emit;
use super::layouts::Form;
use super::{Compiler, indirect, signatures};

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn spawn(&mut self, dst: Reg, source: Reg) -> Result<(), String> {
        let closure_ty = match self.typing.before(self.pc, source) {
            Some(Type::Owned(ty)) => ty,
            _ => return Err("spawn needs an owned closure".to_owned()),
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
        let adapter = if let Some(&adapter) = self.compiler.task_entries.get(&closure_ty) {
            adapter
        } else {
            let adapter = define_adapter(self.compiler, closure_ty, result)?;
            self.compiler.task_entries.insert(closure_ty, adapter);
            adapter
        };
        let adapter = self
            .compiler
            .module
            .declare_func_in_func(adapter, self.b.func);
        let thunk = self.b.ins().func_addr(types::I64, adapter);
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

    pub(super) fn task_handle(&mut self, dst: Reg, source: Reg, join: bool) -> Result<(), String> {
        let handle = self.single(source)?;
        let layout = self.read_layout(source)?;
        let Form::Task { result } = self.compiler.layouts.layout(layout).form else {
            return Err("task operation needs a task handle".to_owned());
        };
        let entry = if join {
            self.runtime.join
        } else {
            self.runtime.cancel
        };
        let call = self.b.ins().call(entry, &[self.ctx, handle]);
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
}

fn define_adapter<M: Module>(
    compiler: &mut Compiler<'_, M>,
    closure_ty: TypeId,
    result: TypeId,
) -> Result<FuncId, String> {
    let program = compiler.program;
    let indirect = indirect::signature(
        compiler.module,
        &mut compiler.layouts,
        program,
        &[],
        result,
        &[],
    )?;
    let pointer = compiler.module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native task adapter needs 64-bit pointers".to_owned());
    }
    let mut signature = compiler.module.make_signature();
    signature
        .params
        .extend([pointer, pointer, pointer].map(AbiParam::new));
    signature.returns.push(AbiParam::new(types::I32));
    let function = compiler
        .module
        .declare_function(
            &format!("wizzy_task_{}", closure_ty.0),
            Linkage::Local,
            &signature,
        )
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
    let call = builder.ins().call_indirect(callee, code, &[ctx, closure]);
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
            offset += i32::try_from(ty.bytes()).map_err(|_| "task result exceeds i32")?;
        }
    }
    builder.ins().return_(&[status]);
    builder.seal_all_blocks();
    builder.finalize(compiler.module.target_config());
    compiler
        .module
        .define_function(function, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .ok_or("native task adapter has no frame layout")?;
    compiler.adapter_frame = compiler
        .adapter_frame
        .max(frame.frame_to_fp_offset as usize + crate::NATIVE_FRAME_SETUP);
    Ok(function)
}
