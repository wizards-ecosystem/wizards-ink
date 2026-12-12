use std::fmt::Write as _;

use cranelift::codegen::ir::UserFuncName;
use cranelift::codegen::isa;
use cranelift::module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift::object::{ObjectBuilder, ObjectModule};
use cranelift::prelude::{
    AbiParam, FunctionBuilder, FunctionBuilderContext, InstBuilder, settings, types,
};
use wizexec::authority::record::{ForeignPolicy, LaunchRecord};
use wizir::code::{Body, Callee, Op, Program};

use super::{Target, isa_flags, lower_fitting};

const ENTRIES_SYMBOL: &str = "wizzy_entries";
const IMAGE_SYMBOL: &str = "wizzy_image";
const LAUNCH_SYMBOL: &str = "wizzy_launch";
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

    const fn entry(self) -> &'static str {
        match self {
            Self::Core => "wizbin_main",
            Self::Component => "wizbin_component_main",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct NativeObject {
    bytes: Vec<u8>,
    pub(super) target: Target,
    pub(super) runtime: Runtime,
    pub(super) opens_native: bool,
}

impl AsRef<[u8]> for NativeObject {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}
const WORD: usize = 8;

/// The first instruction of one class in a body that has no native lowering.
pub(super) struct Refusal {
    body: usize,
    pc: usize,
    class: String,
}

/// The relocatable object of an executable for `target` at its baseline CPU: every body of the
/// verified mono `program` compiled, the entry table, the image, `launch`, and a C `main` that hands
/// all three to the selected runtime entry. The same input gives the same bytes. A program
/// with any instruction the lowering cannot compile is refused, naming each body and instruction class.
pub fn object(
    program: &Program,
    record: &LaunchRecord,
    target: Target,
) -> Result<NativeObject, String> {
    program
        .validate_enum_variant_arities()
        .map_err(|error| error.to_string())?;
    let image = wizir::image::encode(program).map_err(|error| error.to_string())?;
    let opens_native = program
        .bindings
        .iter()
        .any(|site| record.launch.opens(site.module.0, site.item));
    let launch = record
        .encode_for_image(&image, ForeignPolicy::BindingsAndComponents)
        .map_err(|error| format!("cannot build an executable: {error}"))?;
    let (mut module, lowered) =
        lower_fitting(program, || object_module(target).map(Box::new), true)?;
    let facts = wizexec::native::facts::encode(&lowered.parts)?;
    let entries = define_entries(&mut module, &lowered.functions, &facts)?;
    drop(facts);
    drop(lowered);
    let image_data = define_bytes(&mut module, IMAGE_SYMBOL, &image)?;
    drop(image);
    let launch = define_bytes(&mut module, LAUNCH_SYMBOL, &launch)?;
    let runtime = if program.components.is_empty() {
        Runtime::Core
    } else {
        Runtime::Component
    };
    define_main(&mut module, [entries, image_data, launch], runtime)?;
    let bytes = (*module)
        .finish()
        .emit()
        .map_err(|error| error.to_string())?;
    Ok(NativeObject {
        bytes,
        target,
        runtime,
        opens_native,
    })
}

fn object_module(target: Target) -> Result<ObjectModule, String> {
    let isa = isa::lookup_by_name(target.triple())
        .map_err(|error| error.to_string())?
        .finish(settings::Flags::new(isa_flags(true, true)?))
        .map_err(|error| error.to_string())?;
    let builder = ObjectBuilder::new(isa, "wizzy", default_libcall_names())
        .map_err(|error| error.to_string())?;
    Ok(ObjectModule::new(builder))
}

/// The body count, each body's resumable entry or zero, then the facts with their length.
fn define_entries(
    module: &mut ObjectModule,
    functions: &[Option<FuncId>],
    facts: &[u8],
) -> Result<DataId, String> {
    let table = WORD * (1 + functions.len());
    let mut contents = Vec::with_capacity(table + WORD + facts.len());
    contents.extend_from_slice(&(functions.len() as u64).to_le_bytes());
    contents.resize(table, 0);
    contents.extend_from_slice(&(facts.len() as u64).to_le_bytes());
    contents.extend_from_slice(facts);
    let mut description = DataDescription::new();
    for (index, function) in functions.iter().enumerate() {
        if let Some(function) = *function {
            let offset = u32::try_from(WORD * (1 + index))
                .map_err(|_| "the entry table exceeds 4 GiB".to_string())?;
            let reference = module.declare_func_in_data(function, &mut description);
            description.write_function_addr(offset, reference);
        }
    }
    define(module, ENTRIES_SYMBOL, description, contents)
}

/// The bytes after their length.
fn define_bytes(module: &mut ObjectModule, symbol: &str, bytes: &[u8]) -> Result<DataId, String> {
    let mut contents = Vec::with_capacity(WORD + bytes.len());
    contents.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    contents.extend_from_slice(bytes);
    define(module, symbol, DataDescription::new(), contents)
}

fn define(
    module: &mut ObjectModule,
    symbol: &str,
    mut description: DataDescription,
    contents: Vec<u8>,
) -> Result<DataId, String> {
    description.define(contents.into_boxed_slice());
    description.set_align(WORD as u64);
    let data = module
        .declare_data(symbol, Linkage::Export, false, false)
        .map_err(|error| error.to_string())?;
    module
        .define_data(data, &description)
        .map_err(|error| error.to_string())?;
    Ok(data)
}

/// `int main(int argc, char **argv)`, which returns
/// `wizbin_main(argc, argv, &wizzy_entries, &wizzy_image, &wizzy_launch)`.
fn define_main(
    module: &mut ObjectModule,
    data: [DataId; 3],
    runtime: Runtime,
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
        .declare_function(runtime.entry(), Linkage::Import, &start_signature)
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

pub(super) fn refuse(
    refusals: &mut Vec<Refusal>,
    program: &Program,
    body: usize,
    pc: usize,
    refusal: Option<&str>,
) {
    let class = refusal.map_or_else(
        || refusal_class(program, &program.bodies[body], pc),
        str::to_owned,
    );
    if !refusals
        .iter()
        .rev()
        .take_while(|refusal| refusal.body == body)
        .any(|refusal| refusal.class == class)
    {
        refusals.push(Refusal { body, pc, class });
    }
}

pub(super) fn refused(program: &Program, refusals: &[Refusal]) -> String {
    let mut message =
        "the program cannot be built ahead of time: these instructions have no native lowering"
            .to_string();
    for refusal in refusals {
        let _ = write!(
            message,
            "\n  `{}` instruction {}: {}",
            program.bodies[refusal.body].name, refusal.pc, refusal.class
        );
    }
    message
}

fn refusal_class(program: &Program, body: &Body, pc: usize) -> String {
    let op = body.code[pc];
    let Op::Call(_, callee, _, _, writebacks) = op else {
        return op.name().to_string();
    };
    let target = match callee {
        Callee::Fn(_) => "a function".to_string(),
        Callee::Dictionary(_) => "a dictionary entry".to_string(),
        Callee::Builtin(id) => format!("the builtin `{}`", program.world.builtin(id)),
        Callee::Struct(_) => "a struct constructor".to_string(),
        Callee::Variant(..) => "an enum variant".to_string(),
        Callee::Value(_) => "a function value".to_string(),
        Callee::Bound(..) => "a bound requirement".to_string(),
    };
    if writebacks == 0 {
        format!("Call to {target}")
    } else {
        format!("Call to {target} with writebacks")
    }
}
