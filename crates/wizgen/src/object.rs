use std::fmt::Write as _;

use cranelift::codegen::ir::UserFuncName;
use cranelift::module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift::object::{ObjectBuilder, ObjectModule};
use cranelift::prelude::{
    AbiParam, FunctionBuilder, FunctionBuilderContext, InstBuilder, settings, types,
};
use wizir::code::{Body, Callee, Op, OwnershipClass, Program};

use super::eligibility::value_refusal;
use super::{isa_flags, lower_fitting};

const ENTRIES_SYMBOL: &str = "wizzy_entries";
const IMAGE_SYMBOL: &str = "wizzy_image";
const LAUNCH_SYMBOL: &str = "wizzy_launch";
const START_SYMBOL: &str = "wizbin_main";
const WORD: usize = 8;

/// The first instruction of one class in a body that has no native lowering.
pub(super) struct Refusal {
    body: usize,
    pc: usize,
    class: String,
}

/// The relocatable object of an executable for this host's architecture and object format at its
/// baseline CPU: every body of the verified mono `program` compiled, the entry table, the image,
/// `launch`, and a C `main` that hands all three to the runtime archive's `wizbin_main`. The same input gives the same bytes. A program with any instruction the lowering
/// cannot compile is refused, naming each body and instruction class.
pub fn object(program: &Program, launch: &[u8]) -> Result<Vec<u8>, String> {
    program
        .validate_enum_variant_arities()
        .map_err(|error| error.to_string())?;
    let image = wizir::image::encode(program).map_err(|error| error.to_string())?;
    let (mut module, lowered) = lower_fitting(program, || object_module().map(Box::new), true)?;
    if module.target_config().pointer_bytes() as usize != WORD {
        return Err("executables are built for 64-bit targets only".to_string());
    }
    let facts = wizexec::native::facts::encode(&lowered.parts)?;
    let entries = define_entries(&mut module, &lowered.functions, &facts)?;
    let image = define_bytes(&mut module, IMAGE_SYMBOL, &image)?;
    let launch = define_bytes(&mut module, LAUNCH_SYMBOL, launch)?;
    define_main(&mut module, [entries, image, launch])?;
    (*module).finish().emit().map_err(|error| error.to_string())
}

fn object_module() -> Result<ObjectModule, String> {
    let isa = cranelift::native::builder_with_options(false)?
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
fn define_main(module: &mut ObjectModule, data: [DataId; 3]) -> Result<(), String> {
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
        .declare_function(START_SYMBOL, Linkage::Import, &start_signature)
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
    classes: &[OwnershipClass],
) {
    let class = refusal_class(program, &program.bodies[body], pc, classes);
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

fn refusal_class(program: &Program, body: &Body, pc: usize, classes: &[OwnershipClass]) -> String {
    if let Some(reason) = value_refusal(pc, body, program, classes) {
        return reason.to_string();
    }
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
