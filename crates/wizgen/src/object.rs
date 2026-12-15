use cranelift::codegen::ir::UserFuncName;
use cranelift::codegen::isa;
use cranelift::module::{DataDescription, DataId, Linkage, Module, default_libcall_names};
use cranelift::object::{ObjectBuilder, ObjectModule};
use cranelift::prelude::{
    AbiParam, FunctionBuilder, FunctionBuilderContext, InstBuilder, settings, types,
};

use super::{Target, isa_flags};

/// The archive is selected from the verified declarations at object emission.
/// Keep it with the bytes so a caller cannot accidentally link a different runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Runtime {
    Core,
    Component,
}

impl Runtime {
    pub(super) const fn archive(self) -> &'static str {
        match self {
            Self::Core => "libwizbin.a",
            Self::Component => "libwizbin_component.a",
        }
    }

    pub(super) const fn entry(self) -> &'static str {
        match self {
            Self::Core => "wizbin_compiled_main",
            Self::Component => "wizbin_compiled_component_main",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct NativeObject {
    pub(super) bytes: Vec<u8>,
    pub(super) target: Target,
    pub(super) runtime: Runtime,
    pub(super) opens_native: bool,
}

impl AsRef<[u8]> for NativeObject {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

pub(super) fn object_module(target: Target) -> Result<ObjectModule, String> {
    let isa = isa::lookup_by_name(target.triple())
        .map_err(|error| error.to_string())?
        .finish(settings::Flags::new(isa_flags(true, true)?))
        .map_err(|error| error.to_string())?;
    let builder = ObjectBuilder::new(isa, "wizzy", default_libcall_names())
        .map_err(|error| error.to_string())?;
    Ok(ObjectModule::new(builder))
}

pub(super) fn define(
    module: &mut ObjectModule,
    symbol: &str,
    mut description: DataDescription,
    contents: Vec<u8>,
) -> Result<DataId, String> {
    description.define(contents.into_boxed_slice());
    description.set_align(8);
    let data = module
        .declare_data(symbol, Linkage::Export, false, false)
        .map_err(|error| error.to_string())?;
    module
        .define_data(data, &description)
        .map_err(|error| error.to_string())?;
    Ok(data)
}

pub(super) fn define_main<const N: usize>(
    module: &mut ObjectModule,
    data: [DataId; N],
    entry: &str,
) -> Result<(), String> {
    let pointer = module.target_config().pointer_type();
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(types::I32));
    signature.params.push(AbiParam::new(pointer));
    signature.returns.push(AbiParam::new(types::I32));
    let main = module
        .declare_function("main", Linkage::Export, &signature)
        .map_err(|error| error.to_string())?;
    let mut start_signature = signature.clone();
    start_signature
        .params
        .extend(std::iter::repeat_n(AbiParam::new(pointer), data.len()));
    let start = module
        .declare_function(entry, Linkage::Import, &start_signature)
        .map_err(|error| error.to_string())?;
    let mut context = module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, main.as_u32());
    let mut function_context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut context.func, &mut function_context);
    let block = builder.create_block();
    builder.append_block_params_for_function_params(block);
    builder.switch_to_block(block);
    builder.seal_block(block);
    let mut arguments = builder.block_params(block).to_vec();
    for data in data {
        let global = module.declare_data_in_func(data, builder.func);
        arguments.push(builder.ins().symbol_value(pointer, global));
    }
    let start = module.declare_func_in_func(start, builder.func);
    let call = builder.ins().call(start, &arguments);
    let result = builder.inst_results(call)[0];
    builder.ins().return_(&[result]);
    builder.finalize(module.target_config());
    module
        .define_function(main, &mut context)
        .map_err(|error| error.to_string())
}
