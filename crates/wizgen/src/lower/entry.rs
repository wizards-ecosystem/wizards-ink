use cranelift::codegen::ir::UserFuncName;
use cranelift::module::{FuncId, Linkage, Module};
use cranelift::prelude::{
    AbiParam, FunctionBuilder, FunctionBuilderContext, InstBuilder, IntCC, types,
};
use wizexec::compiled::abi;
use wizir::code::{BodyId, ParamMode, Shape, Type};
use wizir::ids::MainAbi;

use super::Compiler;
use super::layouts::Form;

pub(super) fn define<M: Module>(
    compiler: &mut Compiler<'_, M>,
    body: BodyId,
    main: FuncId,
) -> Result<FuncId, String> {
    let entry = compiler
        .program
        .main
        .ok_or("native program needs a main function")?;
    if compiler.program.fns.get(entry.function.0 as usize) != Some(&body) {
        return Err("native entry does not match the main body".to_owned());
    }
    let guest = compiler.program.body(body);
    if guest.site.is_some() || guest.generics != 0 || !guest.captures.is_empty() {
        return Err("native entry must be a concrete function".to_owned());
    }
    let root = match (entry.abi, guest.params.as_slice()) {
        (MainAbi::Ambient, []) => None,
        (MainAbi::RootCaps, [parameter]) if parameter.mode == ParamMode::ByValue => {
            let Some(Type::Owned(ty)) = guest.entry.first().copied() else {
                return Err("native entry needs an owned Caps parameter".to_owned());
            };
            if !matches!(compiler.layouts.types().get(ty), Some(Shape::Struct(id, args)) if *id == compiler.program.world.caps && args.is_empty())
            {
                return Err("native entry needs a Caps parameter".to_owned());
            }
            Some(ty)
        }
        _ => return Err("native entry has an unsupported parameter form".to_owned()),
    };
    let result = match compiler.layouts.types().get(guest.result) {
        Some(Shape::Unit) => None,
        Some(Shape::Enum(id, args))
            if *id == compiler.program.world.result
                && matches!(args.as_slice(), [unit, _] if matches!(compiler.layouts.types().get(*unit), Some(Shape::Unit))) =>
        {
            Some(guest.result)
        }
        _ => return Err("native entry needs Unit or Result<Unit, E>".to_owned()),
    };
    if root.is_none() && result.is_none() {
        return Ok(main);
    }
    let root_layout = root
        .map(|ty| {
            let layout = compiler.layout(ty)?;
            if !matches!(compiler.layouts.layout(layout).form, Form::Handle { .. }) {
                return Err("native Caps needs an opaque handle layout".to_owned());
            }
            Ok(layout)
        })
        .transpose()?;
    if let Some(result) = result {
        let layout = compiler.layout(result)?;
        compiler
            .layouts
            .prepare_bridge(&compiler.program.world, layout)?;
    }
    let pointer = compiler.module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native entry adapter needs 64-bit pointers".to_owned());
    }
    let mut signature = compiler.module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    signature.returns.push(AbiParam::new(types::I32));
    let function = compiler
        .module
        .declare_function("wizzy_main_adapter", Linkage::Local, &signature)
        .map_err(|error| error.to_string())?;
    let mut context = compiler.module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, function.as_u32());
    let main_ref = compiler
        .module
        .declare_func_in_func(main, &mut context.func);
    let root_ref = root_layout.map(|_| {
        compiler
            .module
            .declare_func_in_func(compiler.runtime.root, &mut context.func)
    });
    let outcome_ref = result.map(|_| {
        compiler
            .module
            .declare_func_in_func(compiler.runtime.outcome, &mut context.func)
    });
    let mut frontend = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let context_pointer = builder.block_params(entry)[0];
    let mut arguments = vec![context_pointer];
    if let Some(layout) = root_layout {
        let layout = builder.ins().iconst(types::I32, i64::from(layout.0));
        let call = builder.ins().call(
            root_ref.expect("a Caps entry imports root"),
            &[context_pointer, layout],
        );
        let caps = builder.inst_results(call)[0];
        let missing = builder.ins().icmp_imm_s(IntCC::Equal, caps, 0);
        let failed = builder.create_block();
        let ready = builder.create_block();
        builder.ins().brif(missing, failed, &[], ready, &[]);
        builder.switch_to_block(failed);
        builder.set_cold_block(failed);
        let status = builder.ins().iconst(types::I32, i64::from(abi::UNWINDING));
        builder.ins().return_(&[status]);
        builder.switch_to_block(ready);
        arguments.push(caps);
    }
    let call = builder.ins().call(main_ref, &arguments);
    let returned = builder.inst_results(call).to_vec();
    let status = returned[0];
    if let Some(outcome) = outcome_ref {
        let failed = builder.create_block();
        let ready = builder.create_block();
        builder.ins().brif(status, failed, &[], ready, &[]);
        builder.switch_to_block(failed);
        builder.set_cold_block(failed);
        builder.ins().return_(&[status]);
        builder.switch_to_block(ready);
        let call = builder.ins().call(outcome, &[context_pointer, returned[1]]);
        let status = builder.inst_results(call)[0];
        builder.ins().return_(&[status]);
    } else {
        builder.ins().return_(&[status]);
    }
    builder.seal_all_blocks();
    builder.finalize(compiler.module.target_config());
    compiler
        .module
        .define_function(function, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .ok_or("native entry adapter has no frame layout")?;
    let bytes = (frame.frame_to_fp_offset as usize)
        .checked_add(crate::NATIVE_FRAME_SETUP)
        .ok_or("native entry adapter frame size overflows")?;
    compiler.adapter_frame = compiler.adapter_frame.max(bytes);
    Ok(function)
}
