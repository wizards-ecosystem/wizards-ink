use cranelift::module::Module;
use cranelift::prelude::{AbiParam, Signature, Type, types};
use wizir::code::{Body, ParamMode, Shape, TypeId};
use wizir::numeric::{FloatKind, IntKind};
use wizir::run_world::RunWorld;

use super::layouts::{Form, Layout, Layouts, Scalar};

pub(super) fn signature(
    module: &impl Module,
    layouts: &mut Layouts,
    world: &RunWorld,
    body: &Body,
    receiver: Option<TypeId>,
) -> Result<Signature, String> {
    let pointer = module.target_config().pointer_type();
    if pointer != types::I64 {
        return Err("native body ABI requires 64-bit pointers".to_owned());
    }

    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    if body.site.is_some() {
        signature.params.push(AbiParam::new(pointer));
    }

    for index in 0..body.params.len() {
        let ty = body
            .entry
            .get(index)
            .copied()
            .and_then(wizir::code::Type::id)
            .ok_or_else(|| format!("native body parameter {index} has no entry type"))?;
        signature.params.extend(
            parts_for(layouts, world, receiver.unwrap_or(ty))?
                .into_iter()
                .map(AbiParam::new),
        );
    }

    signature.returns.push(AbiParam::new(types::I32));
    signature.returns.extend(
        parts_for(layouts, world, body.result)?
            .into_iter()
            .map(AbiParam::new),
    );
    for (index, param) in body.params.iter().enumerate() {
        if param.mode != ParamMode::Inout {
            continue;
        }
        let ty = body
            .entry
            .get(index)
            .copied()
            .and_then(wizir::code::Type::id)
            .ok_or_else(|| format!("native inout parameter {index} has no entry type"))?;
        signature.returns.extend(
            parts_for(layouts, world, ty)?
                .into_iter()
                .map(AbiParam::new),
        );
    }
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
