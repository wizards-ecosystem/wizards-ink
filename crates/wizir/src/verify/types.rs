use crate::code::{
    Access, BodyId, Callee, Frame, Mode, Need, Op, OwnershipClass, ParamMode, Place, Proj, Rep,
    Root, Type, Typing,
};
use crate::ids::{Close, MainAbi, StructId};
use crate::numeric::IntKind;
use crate::types::{Context, Event, builtins, falls_through, frame_points, walk};

use super::{Body, CodeLocation, InvalidBytecode, Program};

struct Shapes<'program> {
    program: &'program Program,
    enum_fields: Vec<u32>,
}

/// Each body's frames checked in one pass, every operand against its types ([ADR-0228] item 3).
pub(super) fn verify(program: &Program) -> Result<Vec<Typing>, InvalidBytecode> {
    entries(program)?;
    let context = program.context();
    let shapes = Shapes {
        program,
        enum_fields: program
            .enum_variant_arities
            .iter()
            .map(|arities| arities.iter().copied().max().unwrap_or(0))
            .collect(),
    };
    program
        .bodies
        .iter()
        .enumerate()
        .map(|(id, body)| body_types(&shapes, &context, body, CodeLocation::in_body(id)))
        .collect()
}

/// A parameter is lent exactly when it is `read`, a persistent local is owned, and the bodies the
/// host enters take what it passes.
fn entries(program: &Program) -> Result<(), InvalidBytecode> {
    for (id, body) in program.bodies.iter().enumerate() {
        let site = CodeLocation::in_body(id);
        if body.retires_argument {
            site.require(
                matches!(body.entry.as_slice(), [Type::Owned(Rep::Struct(resource))]
                    if program.world.structs.get(resource.0 as usize)
                        .is_some_and(|info| matches!(info.close, Some(Close::Fn(_)))))
                    && matches!(body.params.as_slice(), [param]
                        if param.mode == ParamMode::ByValue && param.ownership == OwnershipClass::Resource)
                    && body.result == Rep::Unit,
                "a retiring frame consumes a resource and returns Unit",
            )?;
        }
        site.require(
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
            Some(Close::Fn(close)) => {
                let body = program.fns[close.0 as usize].0 as usize;
                let closer = &program.bodies[body];
                CodeLocation::in_body(body).require(
                    closer.retires_argument && closer.entry == [Type::Owned(Rep::of_struct(id))],
                    "a resource's close retires its own argument",
                )?;
            }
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
                        && builtins::representation(row, &row.result) == Rep::Unit
                        && matches!(row.params.as_slice(), [param]
                            if builtins::representation(row, param) == Rep::of_struct(id)),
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
    shapes: &Shapes<'_>,
    context: &Context<'_>,
    body: &Body,
    site: CodeLocation,
) -> Result<Typing, InvalidBytecode> {
    let points = frame_points(&body.code);
    let required = points
        .into_iter()
        .enumerate()
        .filter_map(|(pc, point)| point.then_some(pc as u32));
    site.require(
        body.frames.iter().map(|frame| frame.pc).eq(required),
        "frames name every branch target and instruction after an end",
    )?;
    let walked = walk(context, body, &body.frames, |event| match event {
        Event::Before(pc, state) => operands(shapes, body, state, site.at(pc), pc),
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
    shapes: &Shapes<'_>,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    pc: usize,
) -> Result<(), InvalidBytecode> {
    let program = shapes.program;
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
        Op::Load(_, source) | Op::ReadPath(_, source) => {
            place_rep(shapes, body, state, source.place, site).map(drop)
        }
        Op::WritePath(place, _) => place_rep(shapes, body, state, place, site).map(drop),
        Op::CheckPlace(root, path) => {
            place_rep(shapes, body, state, Place { root, path }, site).map(drop)
        }
        Op::IterLen(_, collection) => site.require(
            held(collection).rep().is_some_and(iterable),
            "an iteration length reads a collection",
        ),
        Op::IterAdvance(_, collection) => site.require(
            matches!(held(collection).rep(), Some(Rep::Map | Rep::Set)),
            "an iteration cursor skips tombstones in a map or set",
        ),
        Op::IterElem(_, source, _) => {
            let Root::Local(collection) = source.place.root else {
                unreachable!("a verified iterator has a local collection")
            };
            site.require(
                match held(collection) {
                    Type::Owned(rep) => iterable(rep),
                    Type::Lent(rep) => source.mode == Mode::Copy && iterable(rep),
                    Type::Void => false,
                },
                "an iteration element reads a collection and moves only from an owned one",
            )
        }
        Op::TupleWrite(root, path, tuple, source_path, _) => {
            place_rep(
                shapes,
                body,
                state,
                Place {
                    root: Root::Local(tuple),
                    path: source_path,
                },
                site,
            )?;
            place_rep(shapes, body, state, Place { root, path }, site).map(drop)
        }
        Op::Return(src) => {
            site.require(
                held(src).rep().is_some_and(|rep| rep.le(body.result)),
                "a return delivers its body's result representation",
            )?;
            for (slot, param) in body.params.iter().enumerate() {
                if param.mode == ParamMode::Inout {
                    site.require(
                        state[slot].le(body.entry[slot]),
                        "a return restores each inout parameter's representation",
                    )?;
                }
            }
            Ok(())
        }
        Op::Spawn(_, closure) | Op::Supervise(_, closure, _) => site.require(
            held(closure) == Type::Owned(Rep::Closure),
            "a task runs an owned closure",
        ),
        Op::Call(_, callee, start, count, writebacks) => call(
            shapes,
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

fn iterable(rep: Rep) -> bool {
    matches!(
        rep,
        Rep::List | Rep::Map | Rep::Set | Rep::Deque | Rep::Bytes
    )
}

/// Checks the shape a known representation gives to each step of the path.
fn place_rep(
    shapes: &Shapes<'_>,
    body: &Body,
    state: &[Type],
    place: Place,
    site: CodeLocation,
) -> Result<Rep, InvalidBytecode> {
    let program = shapes.program;
    let mut rep = match place.root {
        Root::Local(reg) => state[reg as usize].rep().unwrap_or(Rep::Any),
        Root::Capture(index) => body.captures[index as usize].rep,
    };
    for &projection in &program.paths[place.path as usize] {
        if let Proj::Slice(selector) = projection {
            site.require(
                state[selector as usize].rep() == Some(Rep::Struct(program.world.range)),
                "a slice selector is a Range",
            )?;
        }
        let selected = match (rep, projection) {
            (Rep::Any, _) | (Rep::List, Proj::Index(_)) | (Rep::Map, Proj::Key(_)) => {
                Some(Rep::Any)
            }
            (Rep::Enum(id), Proj::Field(field))
                if shapes
                    .enum_fields
                    .get(id.0 as usize)
                    .is_some_and(|&arity| field < arity) =>
            {
                Some(Rep::Any)
            }
            (Rep::Tuple(arity), Proj::Field(field)) if field < arity => Some(Rep::Any),
            (Rep::Struct(id), Proj::Field(field))
                if program
                    .world
                    .structs
                    .get(id.0 as usize)
                    .is_some_and(|info| (field as usize) < info.fields.len()) =>
            {
                Some(Rep::Any)
            }
            (Rep::Bytes, Proj::Index(_)) => Some(Rep::Fixed(IntKind::U8)),
            (Rep::Bytes | Rep::List, Proj::Slice(_)) => Some(rep),
            _ => None,
        };
        rep = site.present(
            selected,
            "a projection matches its input representation and fields",
        )?;
    }
    Ok(rep)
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
    shapes: &Shapes<'_>,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    callee: Callee,
    (start, count): (u32, u32),
    writebacks: u32,
) -> Result<(), InvalidBytecode> {
    let program = shapes.program;
    let held = |reg: u32| state.get(reg as usize).copied().unwrap_or(Type::Void);
    let seated = &program.writebacks[writebacks as usize];
    // Whole places retain their representation. A projected field or element can
    // have its type erased in WIR-M, but the path must still be valid.
    let writeback_rep = |place: Place| -> Result<Option<Rep>, InvalidBytecode> {
        let rep = place_rep(shapes, body, state, place, site)?;
        Ok((rep != Rep::Any || program.paths[place.path as usize].is_empty()).then_some(rep))
    };
    if let Callee::Builtin(id) = callee {
        let row = program.world.builtins[id.0 as usize].row;
        for (slot, param) in row.params.iter().enumerate() {
            let writeback = seated
                .first()
                .filter(|writeback| writeback.param as usize == slot);
            let argument = if let Some(writeback) = writeback {
                let Some(rep) = writeback_rep(writeback.source.place)? else {
                    continue;
                };
                Some(rep)
            } else {
                held(start + slot as u32).rep()
            };
            let expected = builtins::representation(row, param);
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
    for writeback in seated {
        let actual = writeback_rep(writeback.source.place)?;
        if let (Some(target), Some(actual)) = (target, actual) {
            site.require(
                target
                    .entry
                    .get(writeback.param as usize)
                    .and_then(|param| param.rep())
                    .is_some_and(|expected| actual.le(expected)),
                "a writeback's source has its parameter's type",
            )?;
        }
    }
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
