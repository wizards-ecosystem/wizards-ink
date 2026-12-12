use crate::code::{
    Access, BodyId, Callee, Frame, Mode, Need, Op, OwnershipClass, ParamMode, Place, Proj, Rep,
    Root, Shape, Type, TypeId, Types, Typing,
};
use crate::ids::{Close, MainAbi, StructId};
use crate::types::{Context, Event, builtin_signature, falls_through, frame_points, project, walk};

use super::{Body, CodeLocation, InvalidBytecode, Program};

/// Each body's frames checked in one pass, every operand against its types ([ADR-0228] item 3), and
/// the type table with every type the pass derived.
pub(super) fn verify(program: &Program) -> Result<(Vec<Typing>, Types), InvalidBytecode> {
    let context = program.context();
    entries(program, &context)?;
    let typings = program
        .bodies
        .iter()
        .enumerate()
        .map(|(id, body)| body_types(&context, body, CodeLocation::in_body(id)))
        .collect::<Result<_, _>>()?;
    Ok((typings, context.types.into_inner()))
}

/// A type a register can hold: an entry of the table with no type parameter in it.
fn closed(types: &Types, ty: TypeId) -> bool {
    !types.is_open(ty)
}

/// A parameter is lent exactly when it is `read`, a persistent local is owned, every type a body
/// declares is closed, and the bodies the host enters take what it passes.
fn entries(program: &Program, context: &Context<'_>) -> Result<(), InvalidBytecode> {
    let mut types = context.types.borrow_mut();
    for (id, body) in program.bodies.iter().enumerate() {
        let site = CodeLocation::in_body(id);
        site.require(
            closed(&types, body.result)
                && body
                    .captures
                    .iter()
                    .all(|capture| closed(&types, capture.ty))
                && body
                    .narrowings
                    .iter()
                    .flatten()
                    .all(|&ty| closed(&types, ty))
                && body
                    .entry
                    .iter()
                    .chain(
                        body.frames
                            .iter()
                            .flat_map(|frame| frame.registers.iter().flatten().map(|(_, ty)| ty)),
                    )
                    .all(|ty| ty.id().is_some_and(|ty| closed(&types, ty))),
            "a register's type is a closed entry of the type table",
        )?;
        if body.retires_argument {
            site.require(
                matches!(body.entry.as_slice(), [Type::Owned(resource)]
                    if matches!(types.get(*resource), Some(Shape::Struct(resource, _))
                        if program.world.structs.get(resource.0 as usize)
                            .is_some_and(|info| matches!(info.close, Some(Close::Fn(_))))))
                    && matches!(body.params.as_slice(), [param]
                        if param.mode == ParamMode::ByValue && param.ownership == OwnershipClass::Resource)
                    && types.rep(body.result) == Rep::Unit,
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
            &types,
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
                    closer.retires_argument
                        && matches!(closer.entry.as_slice(), [Type::Owned(argument)]
                            if types.rep(*argument) == Rep::of_struct(id)),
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
                let signature = builtin_signature(&mut types, &program.world, close.0, &[]);
                site.require(
                    !row.first_read
                        && !row.first_inout
                        && row.name == "close"
                        && signature.is_some_and(|(params, result)| {
                            types.rep(result) == Rep::Unit
                                && matches!(params.as_slice(), [param]
                                    if types.rep(*param) == Rep::of_struct(id))
                        }),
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
    types: &Types,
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
        matches!(body.entry.first(), Some(Type::Owned(ty)) if types.rep(*ty) == Rep::of_struct(id)),
        invariant,
    )
}

fn body_types(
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
        Event::Before(pc, state) => operands(context, body, state, site.at(pc), pc),
        Event::Arrives(state, frame) => site.at(frame.pc as usize).require(
            within(context, state, frame),
            "the types that fall into a frame are within it",
        ),
        Event::Branches(pc, state, frame) => site.at(pc).require(
            frame.is_some_and(|frame| within(context, state, frame)),
            "a branch reaches a frame its types are within",
        ),
    })?;
    for (pc, (narrowing, &narrows)) in body.narrowings.iter().zip(&walked.narrows).enumerate() {
        site.at(pc).require(
            narrowing.is_none() || narrows,
            "a narrowing narrows the result its operands give",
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

/// A typed frame every register's type is within; a path never reaches an unreachable one.
fn within(context: &Context<'_>, state: &[Type], frame: &Frame) -> bool {
    let types = context.types.borrow();
    frame.registers.as_ref().is_some_and(|registers| {
        registers.iter().all(|&(reg, ty)| {
            state
                .get(reg as usize)
                .is_some_and(|&held| type_le(&types, held, ty))
        })
    })
}

/// `Void` is the top; otherwise one ownership, the type within the other's.
fn type_le(types: &Types, held: Type, ty: Type) -> bool {
    match (held, ty) {
        (_, Type::Void) => true,
        (Type::Owned(held), Type::Owned(ty)) | (Type::Lent(held), Type::Lent(ty)) => {
            types.le(held, ty)
        }
        _ => false,
    }
}

fn operands(
    context: &Context<'_>,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    pc: usize,
) -> Result<(), InvalidBytecode> {
    let held = |reg: u32| state.get(reg as usize).copied().unwrap_or(Type::Void);
    let rep = |ty: Type| ty.id().map(|id| context.types.borrow().rep(id));
    let op = body.code[pc];
    site.require(
        !falls_through(op) || pc + 1 < body.code.len(),
        "the last instruction of a body does not fall through",
    )?;
    let window = match op {
        Op::Call(_, _, start, count, _) => start..start + count,
        _ => 0..0,
    };
    for (reg, access) in op.effects(context.tables).accesses {
        let ty = held(reg);
        match access {
            Access::Drop | Access::Write | Access::Clobber => {}
            Access::Take(_) if window.contains(&reg) => {}
            Access::Take(need) if !transfers(op) => site.require(
                matches!(ty, Type::Owned(_)) && rep(ty).is_some_and(|rep| satisfies(rep, need)),
                "a consumed operand is owned and has its representation",
            )?,
            Access::Read(need) | Access::Take(need) | Access::Update(need) => site.require(
                rep(ty).is_some_and(|rep| satisfies(rep, need)),
                "an operand holds its representation",
            )?,
            Access::Inspect => {
                site.require(ty != Type::Void, "an inspected operand holds a value")?;
            }
        }
    }
    match op {
        Op::Load(_, source) => place_type(context, body, state, source.place, site).map(drop),
        // A copying path read takes a map key as a value: an option of what the key holds.
        Op::ReadPath(_, source) => projected(
            context,
            body,
            state,
            source.place,
            source.mode != Mode::Copy,
            site,
        )
        .map(drop),
        Op::WritePath(place, _) => place_type(context, body, state, place, site).map(drop),
        Op::CheckPlace(root, path) => {
            place_type(context, body, state, Place { root, path }, site).map(drop)
        }
        Op::IterLen(_, collection) => site.require(
            rep(held(collection)).is_some_and(iterable),
            "an iteration length reads a collection",
        ),
        Op::IterAdvance(_, collection) => site.require(
            matches!(rep(held(collection)), Some(Rep::Map | Rep::Set)),
            "an iteration cursor skips tombstones in a map or set",
        ),
        Op::IterElem(_, source, _) => {
            let collection = match source.place.root {
                Root::Local(collection) => held(collection),
                Root::Capture(_) => Type::Void,
            };
            site.require(
                match collection {
                    Type::Owned(_) => rep(collection).is_some_and(iterable),
                    Type::Lent(_) => {
                        source.mode == Mode::Copy && rep(collection).is_some_and(iterable)
                    }
                    Type::Void => false,
                },
                "an iteration element reads a collection and moves only from an owned one",
            )
        }
        Op::TupleWrite(root, path, tuple, source_path, _) => {
            place_type(
                context,
                body,
                state,
                Place {
                    root: Root::Local(tuple),
                    path: source_path,
                },
                site,
            )?;
            place_type(context, body, state, Place { root, path }, site).map(drop)
        }
        Op::Return(src) => {
            let types = context.types.borrow();
            site.require(
                held(src).id().is_some_and(|ty| types.le(ty, body.result)),
                "a return delivers its body's result type",
            )?;
            for (slot, param) in body.params.iter().enumerate() {
                if param.mode == ParamMode::Inout {
                    site.require(
                        type_le(&types, state[slot], body.entry[slot]),
                        "a return restores each inout parameter's type",
                    )?;
                }
            }
            Ok(())
        }
        Op::Spawn(_, closure) | Op::Supervise(_, closure, _) => {
            let types = context.types.borrow();
            site.require(
                matches!(held(closure), Type::Owned(thunk)
                    if matches!(types.get(thunk), Some(Shape::Closure(params, _)) if params.is_empty())),
                "a task runs an owned closure that takes nothing",
            )
        }
        Op::Call(_, callee, start, count, writebacks) => call(
            context,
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

/// The type of a place, each step of its path applying to the type before it.
fn place_type(
    context: &Context<'_>,
    body: &Body,
    state: &[Type],
    place: Place,
    site: CodeLocation,
) -> Result<TypeId, InvalidBytecode> {
    projected(context, body, state, place, true, site)
}

fn projected(
    context: &Context<'_>,
    body: &Body,
    state: &[Type],
    place: Place,
    as_place: bool,
    site: CodeLocation,
) -> Result<TypeId, InvalidBytecode> {
    let mut types = context.types.borrow_mut();
    let any = types.any();
    let mut ty = match place.root {
        Root::Local(reg) => state[reg as usize].id().unwrap_or(any),
        Root::Capture(index) => body.captures[index as usize].ty,
    };
    for &projection in &context.tables.paths[place.path as usize] {
        if let Proj::Slice(selector) = projection {
            let range = state[selector as usize].id().map(|id| types.rep(id));
            site.require(
                range == Some(Rep::Struct(context.world.range)),
                "a slice selector is a Range",
            )?;
        }
        ty = site.present(
            project(&mut types, context.world, ty, projection, as_place),
            "a projection matches its input type and fields",
        )?;
    }
    Ok(ty)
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

/// Every argument is within its parameter's type: a function's entry, a builtin's catalogue
/// signature at its arguments, a constructor's fields at its arguments, a function value's
/// parameters; a bound call's arms take what they are given and check it.
fn call(
    context: &Context<'_>,
    body: &Body,
    state: &[Type],
    site: CodeLocation,
    callee: Callee,
    (start, count): (u32, u32),
    writebacks: u32,
) -> Result<(), InvalidBytecode> {
    let program_bodies = &context.signatures;
    let held = |reg: u32| state.get(reg as usize).copied().unwrap_or(Type::Void);
    let seated = &context.tables.writebacks[writebacks as usize];
    // A projected place erased to Any is checked by the engine as the callee writes it back.
    let mut arguments = Vec::with_capacity(count as usize);
    for slot in 0..count {
        let argument = match seated.iter().find(|writeback| writeback.param == slot) {
            Some(writeback) => {
                let place = writeback.source.place;
                let ty = place_type(context, body, state, place, site)?;
                let erased = matches!(context.types.borrow().get(ty), Some(Shape::Any))
                    && !context.tables.paths[place.path as usize].is_empty();
                (!erased).then_some(ty)
            }
            None => {
                let argument = held(start + slot);
                site.require(argument != Type::Void, "a call's argument holds a value")?;
                argument.id()
            }
        };
        arguments.push(argument);
    }
    let mut types = context.types.borrow_mut();
    let params: Option<Vec<TypeId>> = match callee {
        Callee::Fn(_) | Callee::Dictionary(_) => {
            let function = match callee {
                Callee::Fn(id) => Some(id),
                Callee::Dictionary(index) => context
                    .tables
                    .dictionary_calls
                    .get(index as usize)
                    .map(|declaration| declaration.function),
                _ => None,
            };
            let target = function
                .and_then(|function| context.fns.get(function.0 as usize))
                .and_then(|target| program_bodies.get(target.0 as usize));
            let target = site.present(target, "a call names an existing function")?;
            Some(target.0.clone())
        }
        Callee::Builtin(id) => {
            let signature = builtin_signature(&mut types, context.world, id.0, &arguments);
            Some(
                site.present(signature, "a call names an existing builtin")?
                    .0,
            )
        }
        Callee::Struct(id) => {
            let info = site.present(
                context.world.structs.get(id.0 as usize),
                "a constructor names an existing struct",
            )?;
            let actual: Vec<TypeId> = arguments.iter().flatten().copied().collect();
            Some(
                crate::types::constructed(
                    &mut types,
                    info.generics,
                    &info.field_types,
                    Some(&actual),
                )
                .1,
            )
        }
        Callee::Variant(id, variant) => {
            let payload =
                site.present(
                    context.world.enums.get(id.0 as usize).and_then(|info| {
                        Some((info.generics, info.payloads.get(variant as usize)?))
                    }),
                    "a constructor names an existing variant",
                )?;
            let actual: Vec<TypeId> = arguments.iter().flatten().copied().collect();
            Some(crate::types::constructed(&mut types, payload.0, payload.1, Some(&actual)).1)
        }
        Callee::Value(reg) => {
            let callable = held(reg).id().and_then(|id| match types.get(id) {
                Some(Shape::Closure(params, _) | Shape::Callable(params, _)) => {
                    Some(params.clone())
                }
                _ => None,
            });
            Some(site.present(callable, "a value call's callee is a function value")?)
        }
        Callee::Bound(..) => None,
    };
    // A builtin also takes the dictionaries its bounds need, after its declared parameters.
    let exact = !matches!(callee, Callee::Builtin(_));
    if let Some(params) = params {
        site.require(
            (params.len() == count as usize || (!exact && params.len() < count as usize))
                && arguments.iter().zip(&params).all(|(argument, &param)| {
                    argument.is_none_or(|argument| types.le(argument, param))
                }),
            "a call's argument has its parameter's type",
        )?;
    }
    if matches!(callee, Callee::Struct(_) | Callee::Variant(..)) {
        site.require(
            (start..start + count).all(|reg| matches!(held(reg), Type::Owned(_))),
            "a constructor's fields are owned",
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
