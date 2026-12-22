use cranelift::module::Module;
use cranelift::prelude::{AbiParam, Signature, Type, types};
use wizir::code::{ParamMode, Program, Shape, TypeId};
use wizir::numeric::{FloatKind, IntKind};
use wizir::run_world::RunWorld;

use super::layouts::{Form, Layout, Layouts, Scalar};

pub(super) fn signature(
    module: &impl Module,
    layouts: &mut Layouts,
    program: &Program,
    instance: super::Instance,
) -> Result<Signature, String> {
    let world = &program.world;
    let body = program.body(instance.body);
    let pointer = module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native body ABI requires 64-bit pointers".to_owned());
    }

    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    if body.site.is_some() {
        signature.params.push(AbiParam::new(pointer));
    }

    let mut updated = Vec::new();
    for (index, param) in body.params.iter().enumerate() {
        let ty = body.entry[index].id().ok_or("untyped native parameter")?;
        let ty = layouts.resolve(instance, ty)?;
        let parts = parts_for(layouts, world, ty)?;
        signature
            .params
            .extend(parts.iter().copied().map(AbiParam::new));
        if param.mode == ParamMode::Inout {
            updated.extend(parts.into_iter().map(AbiParam::new));
        }
    }

    let result = layouts.resolve(instance, body.result)?;
    signature.returns.push(AbiParam::new(types::I32));
    signature.returns.extend(
        parts_for(layouts, world, result)?
            .into_iter()
            .map(AbiParam::new),
    );
    signature.returns.extend(updated);
    Ok(signature)
}

fn parts_for(layouts: &mut Layouts, world: &RunWorld, ty: TypeId) -> Result<Vec<Type>, String> {
    if matches!(layouts.types().get(ty), Some(Shape::Never)) {
        return Ok(Vec::new());
    }
    let layout = layouts.define(world, ty)?;
    Ok(parts(layouts.layout(layout)))
}

pub(super) fn parts(layout: &Layout) -> Vec<Type> {
    match layout.form {
        Form::Scalar(scalar) => match scalar {
            Scalar::Int | Scalar::Fixed(IntKind::I64 | IntKind::U64) => vec![types::I64],
            Scalar::Float | Scalar::Raw(FloatKind::F64) => vec![types::F64],
            Scalar::Fixed(IntKind::I8 | IntKind::U8) | Scalar::Bool => vec![types::I8],
            Scalar::Fixed(IntKind::I16 | IntKind::U16) => vec![types::I16],
            Scalar::Fixed(IntKind::I32 | IntKind::U32) => vec![types::I32],
            Scalar::Fixed(IntKind::I128 | IntKind::U128) => vec![types::I64, types::I64],
            Scalar::Raw(FloatKind::F32) => vec![types::F32],
            Scalar::Unit => Vec::new(),
        },
        Form::Callable
        | Form::Bridge
        | Form::Environment
        | Form::Channel { .. }
        | Form::Task { .. }
        | Form::Handle { .. }
        | Form::Fault
        | Form::Cell
        | Form::Erased
        | Form::Dictionary
        | Form::Boxed
        | Form::Store(_)
        | Form::Text
        | Form::Tuple
        | Form::Struct { .. }
        | Form::Enum { .. } => {
            vec![types::I64]
        }
        Form::Sequence { .. } => vec![types::I64, types::I64, types::I64],
    }
}
