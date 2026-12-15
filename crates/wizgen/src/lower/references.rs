use cranelift::codegen::ir::{MemFlagsData, UserFuncName};
use cranelift::module::{FuncId, Module};
use cranelift::prelude::{FunctionBuilder, FunctionBuilderContext, InstBuilder, types};
use wizexec::compiled::abi;
use wizir::builtin::Builtin;
use wizir::code::{BodyId, Mode, ParamMode, Reg, Shape, Type, TypeId};
use wizir::ids::{BuiltinId, EnumId, FnId, StructId};
use wizir::run_world::RunWorld;

use super::body::Emit;
use super::{Compiler, Static, Typing, indirect, signatures};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reference {
    Function(u32),
    Builtin(u32),
    Struct(u32),
    Variant(u32, u32),
}

#[derive(Clone, Copy)]
enum Forward {
    Function(BodyId),
    Method(BodyId),
    Builtin(u32),
    Struct,
    Variant(u32),
}

impl Reference {
    fn name(self, world: &RunWorld) -> String {
        match self {
            Self::Function(id) => format!("fn {}", world.fn_info(FnId(id)).name),
            Self::Builtin(id) => format!("fn {}", world.builtin(BuiltinId(id))),
            Self::Struct(id) => world.struct_info(StructId(id)).name.clone(),
            Self::Variant(id, tag) => world.enum_info(EnumId(id)).variants[tag as usize].clone(),
        }
    }
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn reference(&mut self, dst: Reg, target: Reference) -> Result<(), String> {
        let ty = self
            .typing
            .result(self.pc)
            .and_then(Type::id)
            .ok_or("function reference has no result type")?;
        let key = (target, ty.0);
        let (layout, adapter) = if let Some(&cached) = self.compiler.references.get(&key) {
            cached
        } else {
            let name = target.name(&self.compiler.program.world);
            let layout = self.compiler.layouts.reference(ty, name)?;
            let (params, result) = match self.compiler.layouts.types().get(ty) {
                Some(Shape::Callable(params, result) | Shape::Closure(params, result)) => {
                    (params.clone(), *result)
                }
                _ => return Err("function reference needs a callable type".to_owned()),
            };
            let forward = match target {
                Reference::Function(id) => {
                    Forward::Function(self.compiler.program.fns[id as usize])
                }
                Reference::Builtin(id) => Forward::Builtin(id),
                Reference::Struct(_) => Forward::Struct,
                Reference::Variant(_, tag) => Forward::Variant(tag),
            };
            let adapter = define_adapter(self.compiler, forward, &params, params.len(), result)?;
            self.compiler.references.insert(key, (layout, adapter));
            (layout, adapter)
        };
        let value = self.static_value(layout, Static::Function(adapter))?;
        self.write(dst, &[value])
    }

    fn forward(
        &mut self,
        target: Forward,
        params: &[TypeId],
        supplied_count: usize,
        result: TypeId,
        entry: cranelift::prelude::Block,
    ) -> Result<(), String> {
        let program = self.compiler.program;
        let supplied = self.b.block_params(entry).to_vec();
        let mut offset = 2;
        for (reg, &ty) in params[..supplied_count].iter().enumerate() {
            let layout = self.compiler.layout(ty)?;
            let width = signatures::parts(self.compiler.layouts.layout(layout)).len();
            self.set(reg as Reg, &supplied[offset..offset + width]);
            if self.counted_layout(layout) {
                self.own(reg as Reg, supplied[offset]);
            }
            offset += width;
        }
        for (index, &ty) in params[supplied_count..].iter().enumerate() {
            if !matches!(self.compiler.layouts.types().get(ty), Some(Shape::Dict(..))) {
                return Err("a witness needs a dictionary type".to_owned());
            }
            let offset = i32::try_from(index)
                .ok()
                .and_then(|i| i.checked_mul(8))
                .and_then(|bytes| bytes.checked_add(abi::DICTIONARY_WITNESSES))
                .ok_or("dictionary offset exceeds i32")?;
            let witness =
                self.b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), supplied[1], offset);
            self.retain(witness);
            let reg = (supplied_count + index) as Reg;
            self.set(reg, &[witness]);
            self.own(reg, witness);
        }
        let count = params.len() as Reg;
        let dst = count;
        match target {
            Forward::Method(body) => self.call(dst, body, 0, count, 0)?,
            Forward::Function(body) => {
                let callee = program.body(body);
                if callee
                    .params
                    .iter()
                    .any(|param| param.mode == ParamMode::Inout)
                {
                    return Err("indirect inout parameters require writebacks".to_owned());
                }
                self.call(dst, body, 0, count, 0)?;
            }
            Forward::Builtin(id) => {
                let kind = program.world.builtins[id as usize].row.kind;
                if kind == Builtin::Panic {
                    self.checkpoint();
                    return self.panic(0);
                }
                self.builtin(dst, BuiltinId(id), 0, count, 0)?;
            }
            Forward::Struct => self.construct(dst, 0, 0, count, Mode::Move)?,
            Forward::Variant(tag) => self.construct(dst, tag, 0, count, Mode::Move)?,
        }
        if !matches!(
            self.compiler.layouts.types().get(result),
            Some(Shape::Never)
        ) {
            let mut results = vec![self.b.ins().iconst(types::I32, i64::from(abi::RETURNED))];
            results.extend(self.read_as(dst, result)?);
            self.take(dst);
            if let Forward::Method(body) = target {
                for (i, param) in program.body(body).params.iter().enumerate() {
                    if param.mode == ParamMode::Inout {
                        results.extend(self.read(i as Reg)?);
                        self.take(i as Reg);
                    }
                }
            }
            self.leave(&results);
        }
        Ok(())
    }
}

pub(super) fn method_adapter<M: Module>(
    compiler: &mut Compiler<'_, M>,
    arm: u32,
    params: &[TypeId],
    result: TypeId,
) -> Result<FuncId, String> {
    let program = compiler.program;
    let declaration = &program.dictionary_calls[arm as usize];
    let body = program.fns[declaration.function.0 as usize];
    let callee = program.body(body);
    if declaration.params.len() < params.len() {
        return Err("method has fewer parameters than its requirement".to_owned());
    }
    let mut all = params.to_vec();
    for entry in &callee.entry[params.len()..declaration.params.len()] {
        all.push(entry.id().ok_or("untyped method witness")?);
    }
    define_adapter(compiler, Forward::Method(body), &all, params.len(), result)
}

fn define_adapter<M: Module>(
    compiler: &mut Compiler<'_, M>,
    target: Forward,
    params: &[TypeId],
    supplied_count: usize,
    result: TypeId,
) -> Result<FuncId, String> {
    let signature = indirect::signature(
        compiler.module,
        &mut compiler.layouts,
        compiler.program,
        &params[..supplied_count],
        result,
        match target {
            Forward::Method(body) => &compiler.program.body(body).params,
            _ => &[],
        },
    )?;
    let adapter = compiler
        .module
        .declare_anonymous_function(&signature)
        .map_err(|error| error.to_string())?;
    let mut context = compiler.module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, adapter.as_u32());
    let runtime = compiler.runtime.imports(compiler.module, &mut context.func);
    let mut frontend = FunctionBuilderContext::new();
    let builder = FunctionBuilder::new(&mut context.func, &mut frontend);
    let typing = Typing::reference(params, result);
    let (mut emit, entry) = Emit::begin(compiler, &typing, None, builder, runtime);
    emit.forward(target, params, supplied_count, result, entry)?;
    emit.exits()?;
    emit.b.seal_all_blocks();
    emit.b.finalize(emit.compiler.module.target_config());
    compiler
        .module
        .define_function(adapter, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .ok_or("native reference has no frame layout")?;
    compiler.adapter_frame = compiler
        .adapter_frame
        .max(frame.frame_to_fp_offset as usize + crate::NATIVE_FRAME_SETUP);
    Ok(adapter)
}
