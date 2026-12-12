mod builtins;

use crate::code::{
    Access, BodyId, Callee, Frame, Mode, Need, Op, OwnershipClass, ParamMode, Rep, Root, Type,
    Typing,
};
use crate::ids::{Close, MainAbi, StructId};
use crate::types::{Context, Event, falls_through, walk};

use super::{Body, CodeLocation, InvalidBytecode, Program};

/// Each body's frames checked in one pass, every operand against its types ([ADR-0228] item 3).
pub(super) fn verify(program: &Program) -> Result<Vec<Typing>, InvalidBytecode> {
    entries(program)?;
    let context = program.context();
    program
        .bodies
        .iter()
        .enumerate()
        .map(|(id, body)| body_types(program, &context, body, CodeLocation::in_body(id)))
        .collect()
}

/// A parameter is lent exactly when it is `read`, a persistent local is owned, and the bodies the
/// host enters take what it passes.
fn entries(program: &Program) -> Result<(), InvalidBytecode> {
    for (id, body) in program.bodies.iter().enumerate() {
        CodeLocation::in_body(id).require(
            body.entry.iter().enumerate().all(|(slot, ty)| {
                let lent = body
                    .params
                    .get(slot)
                    .is_some_and(|param| param.mode == ParamMode::Read);
                matches!((ty, lent), (Type::Owned(_), false) | (Type::Lent(_), true))
            }),
            "an entry lends exactly the read parameters",
        )?;
    }
    if let Some(main) = program.main
        && main.abi == MainAbi::RootCaps
    {
        takes(
            program,
            program.fns.get(main.function.0 as usize).copied(),
            program.world.caps,
            "the entry takes the root capabilities",
        )?;
    }
    for (id, info) in program.world.structs.iter().enumerate() {
        let id = StructId(id as u32);
        match info.close {
            Some(Close::Fn(close)) => takes(
                program,
                program.fns.get(close.0 as usize).copied(),
                id,
                "a resource's close takes the resource",
            )?,
            Some(Close::Builtin(close)) => {
                let site = CodeLocation::default();
                let row = site
                    .get(
                        &program.world.builtins,
                        close.0,
                        "a resource's builtin close names an existing builtin",
                    )?
                    .row;
                site.require(
                    !row.first_read
                        && !row.first_inout
                        && row.name == "close"
                        && row.result == "()"
                        && matches!(row.params.as_slice(), [param]
                            if builtins::parameter(row, param) == Rep::of_struct(id)),
                    "a builtin close takes its resource by value and returns Unit",
                )?;
            }
            None => {}
        }
    }
    Ok(())
}

fn takes(
    program: &Program,
    body: Option<BodyId>,
    id: StructId,
    invariant: &'static str,
) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    let body = site.present(
        body.and_then(|body| program.bodies.get(body.0 as usize)),
        invariant,
    )?;
    site.require(
        body.entry
            .first()
            .is_some_and(|&ty| Type::Owned(Rep::of_struct(id)).le(ty)),
        invariant,
    )
}

fn body_types(
    program: &Program,
    context: &Context<'_>,
    body: &Body,
    site: CodeLocation,
) -> Result<Typing, InvalidBytecode> {
    let walked = walk(context, body, &body.frames, |event| match event {
        Event::Before(pc, state) => operands(program, body, state, site.at(pc), pc),
        Event::Arrives(state, frame) => site.at(frame.pc as usize).require(
            within(state, frame),
            "the types that fall into a frame are within it",
        ),
        Event::Branches(pc, state, frame) => site.at(pc).require(
            frame.is_some_and(|frame| within(state, frame)),
            "a branch reaches a frame its types are within",
        ),
    })?;
    for (pc, (narrowing, &narrows)) in body.narrowings.iter().zip(&walked.narrows).enumerate() {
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
                    && walked.typing.result_kind(pc).is_none()),
            "non-results and scalar results have no ownership",
        )?;
    }
    Ok(walked.typing)
}

fn within(state: &[Type], frame: &Frame) -> bool {
    frame
        .registers
        .iter()
        .all(|&(reg, ty)| state.get(reg as usize).is_some_and(|&held| held.le(ty)))
}

fn operands(
    program: &Program,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    pc: usize,
) -> Result<(), InvalidBytecode> {
    let held = |reg: u32| state.get(reg as usize).copied().unwrap_or(Type::Void);
    let op = body.code[pc];
    site.require(
        !falls_through(op) || pc + 1 < body.code.len(),
        "the last instruction of a body does not fall through",
    )?;
    let window = match op {
        Op::Call(_, _, start, count, _) => start..start + count,
        _ => 0..0,
    };
    for (reg, access) in op.effects(program.tables()).accesses {
        let ty = held(reg);
        match access {
            Access::Drop | Access::Write | Access::Clobber => {}
            Access::Take(_) if window.contains(&reg) => {}
            Access::Take(need) if !transfers(op) => site.require(
                matches!(ty, Type::Owned(rep) if satisfies(rep, need)),
                "a consumed operand is owned and has its representation",
            )?,
            Access::Read(need) | Access::Take(need) | Access::Update(need) => site.require(
                ty.rep().is_some_and(|rep| satisfies(rep, need)),
                "an operand holds its representation",
            )?,
            Access::Inspect => {
                site.require(ty != Type::Void, "an inspected operand holds a value")?;
            }
        }
    }
    match op {
        Op::Return(src) => site.require(
            held(src).rep().is_some_and(|rep| rep.le(body.result)),
            "a return delivers its body's result representation",
        ),
        Op::Spawn(_, closure) | Op::Supervise(_, closure, _) => site.require(
            held(closure) == Type::Owned(Rep::Closure),
            "a task runs an owned closure",
        ),
        Op::Call(_, callee, start, count, writebacks) => call(
            program,
            body,
            state,
            site,
            callee,
            (start, count),
            writebacks,
        ),
        _ => Ok(()),
    }
}

/// A whole local moved into a register keeps its type, a lent one included.
fn transfers(op: Op) -> bool {
    match op {
        Op::Assign(_, source) | Op::Load(_, source) | Op::Store(_, source) => {
            source.has_empty_path()
                && source.mode == Mode::Move
                && matches!(source.place.root, Root::Local(_))
        }
        _ => false,
    }
}

/// A known callee supplies the expected representation of each argument.
fn call(
    program: &Program,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    callee: Callee,
    (start, count): (u32, u32),
    writebacks: u32,
) -> Result<(), InvalidBytecode> {
    let held = |reg: u32| state.get(reg as usize).copied().unwrap_or(Type::Void);
    let seated = &program.writebacks[writebacks as usize];
    if let Callee::Builtin(id) = callee {
        let row = program.world.builtins[id.0 as usize].row;
        for (slot, param) in row.params.iter().enumerate() {
            let writeback = seated
                .first()
                .filter(|writeback| writeback.param as usize == slot);
            let argument = if let Some(writeback) = writeback {
                let place = writeback.source.place;
                if !program.paths[place.path as usize].is_empty() {
                    // The representation of a projected value is erased.
                    continue;
                }
                match place.root {
                    Root::Local(reg) => held(reg).rep(),
                    Root::Capture(index) => Some(body.captures[index as usize].rep),
                }
            } else {
                held(start + slot as u32).rep()
            };
            let expected = builtins::parameter(row, param);
            site.require(
                argument.is_some_and(|actual| actual.le(expected)),
                "a builtin argument has its declared representation",
            )?;
        }
        return Ok(());
    }
    let target = program
        .function(callee)
        .and_then(|function| program.fns.get(function.0 as usize))
        .and_then(|&target| program.bodies.get(target.0 as usize));
    for slot in 0..count {
        if seated.iter().any(|writeback| writeback.param == slot) {
            continue;
        }
        let argument = held(start + slot);
        let taken = match (target, callee) {
            (Some(target), _) => target
                .entry
                .get(slot as usize)
                .and_then(|param| param.rep())
                .is_some_and(|expected| argument.rep().is_some_and(|rep| rep.le(expected))),
            (None, Callee::Struct(_) | Callee::Variant(..)) => {
                matches!(argument, Type::Owned(_))
            }
            (None, _) => argument != Type::Void,
        };
        site.require(taken, "a call's argument has its parameter's type")?;
    }
    if let Callee::Value(reg) = callee {
        site.require(
            held(reg).rep().is_some_and(|rep| rep.le(Rep::Callable)),
            "a value call's callee is callable",
        )?;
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
        Need::Boxed => rep != Rep::Any && rep.scalar().is_none(),
    }
}
