use crate::code::{Need, Op, OwnershipClass, Rep, Type, Typing};
use crate::types::{Context, infer};

use super::{Body, CodeLocation, InvalidBytecode, Program};

/// Each body's register types from its entry and narrowings, which its frames must state, checked
/// against every operand whose representation they fix.
pub(super) fn verify(program: &Program) -> Result<Vec<Typing>, InvalidBytecode> {
    let context = program.context();
    program
        .bodies
        .iter()
        .enumerate()
        .map(|(id, body)| body_types(program, &context, body, CodeLocation::in_body(id)))
        .collect()
}

fn body_types(
    program: &Program,
    context: &Context<'_>,
    body: &Body,
    site: CodeLocation,
) -> Result<Typing, InvalidBytecode> {
    let mut failure = Ok(());
    let inferred = infer(context, body, |pc, state| {
        if failure.is_ok() {
            failure = operands(program, body, state, site.at(pc), pc);
        }
    });
    failure?;
    site.require(
        body.frames == inferred.frames,
        "a frame states the register types where control arrives",
    )?;
    for (pc, (narrowing, &narrows)) in body.narrowings.iter().zip(&inferred.narrows).enumerate() {
        site.at(pc).require(
            narrowing.is_none() || narrows,
            "a narrowing narrows a result its operands leave Any",
        )?;
    }
    for (pc, &class) in body.result_ownership.iter().enumerate() {
        let op = body.code[pc];
        site.at(pc).require(
            class == OwnershipClass::None
                || (op.assigned_reg().is_some()
                    && !matches!(op, Op::Store(..))
                    && inferred.typing.result_kind(pc).is_none()),
            "non-results and scalar results have no ownership",
        )?;
    }
    Ok(inferred.typing)
}

fn operands(
    program: &Program,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    pc: usize,
) -> Result<(), InvalidBytecode> {
    let held = |reg: u32| {
        state
            .get(reg as usize)
            .and_then(|ty| ty.rep())
            .filter(|&rep| rep != Rep::Any)
    };
    let op = body.code[pc];
    for (reg, access) in op.effects(program.tables()).accesses {
        if let Some(rep) = held(reg) {
            site.require(
                satisfies(rep, access.need()),
                "a typed operation reads its pointwise representation",
            )?;
        }
    }
    match op {
        Op::Return(src) => {
            if let Some(rep) = held(src) {
                site.require(
                    rep.le(body.result),
                    "a return delivers its body's result representation",
                )?;
            }
        }
        Op::Call(_, callee, start, count, writebacks) => {
            let Some(target) = program
                .function(callee)
                .and_then(|function| program.fns.get(function.0 as usize))
                .and_then(|&target| program.bodies.get(target.0 as usize))
            else {
                return Ok(());
            };
            let seated = &program.writebacks[writebacks as usize];
            for slot in 0..count {
                if seated.iter().any(|writeback| writeback.param == slot) {
                    continue;
                }
                let expected = target.entry.get(slot as usize).and_then(|ty| ty.rep());
                if let (Some(rep), Some(expected)) = (held(start + slot), expected) {
                    site.require(
                        rep.le(expected),
                        "a call's argument has its parameter's representation",
                    )?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn satisfies(rep: Rep, need: Need) -> bool {
    match need {
        Need::Any => true,
        Need::Int => rep == Rep::Int,
        Need::Float => rep == Rep::Float,
        Need::Bool => rep == Rep::Bool,
        Need::Number(kind) => rep == Rep::of_number(kind),
        Need::Boxed => rep.scalar().is_none(),
    }
}
