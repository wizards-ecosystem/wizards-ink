use cranelift::codegen::ir::UserFuncName;
use cranelift::module::{FuncId, Linkage, Module};
use cranelift::prelude::{FunctionBuilder, FunctionBuilderContext, InstBuilder, types};
use wizexec::compiled::abi::LayoutId;
use wizir::code::{ParamMode, Reg, Shape, Type, TypeId};
use wizir::ids::FnId;

use super::body::Emit;
use super::layouts::Form;
use super::{Compiler, Static, indirect, signatures, values};

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn function_reference(&mut self, dst: Reg, id: FnId) -> Result<(), String> {
        let ty = self
            .typing
            .result(self.pc)
            .and_then(Type::id)
            .ok_or("function reference has no result type")?;
        let key = (id.0, ty.0);
        let layout = if let Some(&(layout, _)) = self.compiler.references.get(&key) {
            layout
        } else {
            let name = format!("fn {}", self.compiler.program.world.fn_info(id).name);
            let layout = self.compiler.layouts.reference(ty, name)?;
            let adapter = define_adapter(self.compiler, id, ty)?;
            self.compiler.references.insert(key, (layout, adapter));
            layout
        };
        let adapter = self.compiler.references[&key].1;
        let value = self.static_value(layout, Static::Function(adapter))?;
        self.write(dst, &[value])
    }
}

fn define_adapter<M: Module>(
    compiler: &mut Compiler<'_, M>,
    id: FnId,
    ty: TypeId,
) -> Result<FuncId, String> {
    let target = *compiler
        .program
        .fns
        .get(id.0 as usize)
        .ok_or("function reference names no body")?;
    let body = compiler.program.body(target);
    let (params, result) = match compiler.layouts.types().get(ty) {
        Some(Shape::Callable(params, result) | Shape::Closure(params, result)) => {
            (params.clone(), *result)
        }
        _ => return Err("function reference needs a callable type".to_owned()),
    };
    if body.site.is_some()
        || body.params.len() != params.len()
        || body.result != result
        || body
            .params
            .iter()
            .any(|param| param.mode != ParamMode::ByValue)
        || body
            .entry
            .iter()
            .take(params.len())
            .map(|entry| entry.id())
            .ne(params.iter().copied().map(Some))
    {
        return Err(format!(
            "function reference has a mismatched ABI: {}",
            body.name
        ));
    }
    let signature =
        indirect::signature(compiler.module, &mut compiler.layouts, compiler.program, ty)?;
    let direct = signatures::signature(
        compiler.module,
        &mut compiler.layouts,
        &compiler.program.world,
        body,
    )?;
    if signature.params.len() != direct.params.len() + 1
        || signature.params[0] != direct.params[0]
        || signature.params[2..] != direct.params[1..]
        || signature.returns != direct.returns
    {
        return Err(format!(
            "function reference has a mismatched machine ABI: {}",
            body.name
        ));
    }
    let target = compiler.declare(target)?;
    let adapter = compiler
        .module
        .declare_function(
            &format!("wizzy_fn_reference_{}_{}", id.0, ty.0),
            Linkage::Local,
            &signature,
        )
        .map_err(|error| error.to_string())?;
    let mut context = compiler.module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, adapter.as_u32());
    let target = compiler
        .module
        .declare_func_in_func(target, &mut context.func);
    let free = compiler
        .module
        .declare_func_in_func(compiler.runtime.free, &mut context.func);
    let mut frontend = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let supplied = builder.block_params(entry).to_vec();
    let mut args = Vec::with_capacity(supplied.len() - 1);
    args.push(supplied[0]);
    args.extend_from_slice(&supplied[2..]);
    let call = builder.ins().call(target, &args);
    let returned = builder.inst_results(call).to_vec();
    let mut offset = 2;
    for (index, &ty) in params.iter().enumerate() {
        let layout: LayoutId = compiler.layouts.define(&compiler.program.world, ty)?;
        let parts = signatures::parts(compiler.layouts.layout(layout));
        if matches!(body.entry[index], Type::Lent(_))
            && !matches!(compiler.layouts.layout(layout).form, Form::Scalar(_))
        {
            values::release(&mut builder, supplied[0], free, supplied[offset]);
        }
        offset += parts.len();
    }
    builder.ins().return_(&returned);
    builder.seal_all_blocks();
    builder.finalize(compiler.module.target_config());
    compiler
        .module
        .define_function(adapter, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .ok_or("native function adapter has no frame layout")?;
    compiler.adapter_frame = compiler
        .adapter_frame
        .max(frame.frame_to_fp_offset as usize + crate::NATIVE_FRAME_SETUP);
    Ok(adapter)
}
