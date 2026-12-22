use std::collections::{BTreeMap, HashMap};

use crate::code::{
    Access, Binding, BodyId, Frame, Need, Op, OwnershipClass, ParamMode, Rep, Shape, Type, TypeId,
    Types, Typing,
};
use crate::ids::{Close, MainAbi, StructId};
use crate::image::{MAX_VERIFIER_FACTS, TOO_MANY_FACTS};
use crate::types::{Context, Event, falls_through, frame_points, walk};

use super::traits::{Found, Trait};
use super::{Body, CodeLocation, InvalidBytecode, Program};

/// Each body's frames checked in one pass, every operand against its types ([ADR-0228] item 3), and
/// the type table with every type the pass derived.
pub(super) fn verify(program: &Program) -> Result<(Vec<Typing>, Types), InvalidBytecode> {
    let context = program.context();
    entries(program, &context)?;
    let mut found = Found::default();
    dictionaries(program, &context, &mut found)?;
    #[cfg(not(target_family = "wasm"))]
    let declared = super::hosts::Declared::new(program);
    let typings = program
        .bodies
        .iter()
        .enumerate()
        .map(|(id, body)| {
            let site = CodeLocation::in_body(id);
            let typing = body_types(&context, body, site, &mut found)?;
            #[cfg(not(target_family = "wasm"))]
            declared.check(program, &context, body, &typing, site)?;
            Ok::<_, InvalidBytecode>(typing)
        })
        .collect::<Result<_, _>>()?;
    super::traits::verify(program, &context, found)?;
    Ok((typings, context.types.into_inner()))
}

/// A type a body declares names only its own type parameters and never a closure: a closure is a
/// function value everywhere but the register that made it.
fn declared(types: &Types, body: &Body, ty: TypeId) -> bool {
    types.params(ty) <= body.generics && !matches!(types.get(ty), Some(Shape::Closure(..)))
}

fn takes_every_instance(types: &Types, closer: &Body, id: StructId, arity: u32) -> bool {
    let [Type::Owned(resource)] = closer.entry.as_slice() else {
        return false;
    };
    let Some(Shape::Struct(owner, args)) = types.get(*resource) else {
        return false;
    };
    if *owner != id || closer.generics != arity || args.len() != arity as usize {
        return false;
    }
    let mut seen = vec![false; args.len()];
    args.iter().all(|&arg| {
        let Some(Shape::Param(index)) = types.get(arg) else {
            return false;
        };
        seen.get_mut(*index as usize)
            .is_some_and(|used| !std::mem::replace(used, true))
    })
}

/// A parameter is lent exactly when it is `read`, a persistent local is owned, every type a body
/// declares is its own, a cell has one type, and the bodies the host enters take what it passes.
fn entries(program: &Program, context: &Context<'_>) -> Result<(), InvalidBytecode> {
    let mut types = context.types.borrow();
    for (id, body) in program.bodies.iter().enumerate() {
        let site = CodeLocation::in_body(id);
        site.require(
            declared(&types, body, body.result)
                && body
                    .captures
                    .iter()
                    .all(|capture| declared(&types, body, capture.ty))
                && body.cell_types.iter().all(|&ty| declared(&types, body, ty))
                && body
                    .entry
                    .iter()
                    .all(|ty| ty.id().is_some_and(|ty| declared(&types, body, ty)))
                && body
                    .annotations
                    .iter()
                    .flatten()
                    .copied()
                    .chain(
                        body.frames
                            .iter()
                            .flat_map(|frame| frame.registers.iter().flatten())
                            .filter_map(|(_, ty)| ty.id()),
                    )
                    .all(|ty| types.params(ty) <= body.generics),
            "a body's types name only its own type parameters",
        )?;
        site.require(
            body.cells.len() == body.cell_types.len()
                && body.entry.iter().enumerate().all(|(reg, ty)| {
                    cell_type(body, reg as u32).is_none_or(|cell| ty.id() == Some(cell))
                }),
            "a cell has one type",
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
    for &body in program.consts.iter().chain(&program.tests) {
        CodeLocation::in_body(body.0 as usize).require(
            program.bodies[body.0 as usize].generics == 0,
            "a body the host enters has no type parameters",
        )?;
    }
    if let Some(main) = program.main {
        let body = program
            .fns
            .get(main.function.0 as usize)
            .and_then(|body| program.bodies.get(body.0 as usize));
        CodeLocation::default().require(
            body.is_some_and(|body| body.generics == 0),
            "a body the host enters has no type parameters",
        )?;
        if main.abi == MainAbi::RootCaps {
            takes(
                program,
                &types,
                program.fns.get(main.function.0 as usize).copied(),
                program.world.caps,
                "the entry takes the root capabilities",
            )?;
        }
    }
    for (id, info) in program.world.structs.iter().enumerate() {
        let id = StructId(id as u32);
        match info.close {
            Some(Close::Fn(close)) => {
                let body = program.fns[close.0 as usize].0 as usize;
                let closer = &program.bodies[body];
                CodeLocation::in_body(body).require(
                    closer.retires_argument,
                    "a resource's close retires its own argument",
                )?;
                CodeLocation::in_body(body).require(
                    takes_every_instance(&types, closer, id, info.generics),
                    "a resource's close takes every instance of its resource",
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
                drop(types);
                let signature = context.builtin(close.0);
                types = context.types.borrow();
                site.require(
                    !row.first_read
                        && !row.first_inout
                        && row.name == "close"
                        && signature.is_some_and(|signature| {
                            types.rep(signature.result) == Rep::Unit
                                && matches!(signature.params.as_slice(), [param]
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

fn cell_type(body: &Body, reg: u32) -> Option<TypeId> {
    let index = body.cells.iter().position(|&cell| cell == reg)?;
    body.cell_types.get(index).copied()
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

/// Every conformance names only its own parameters and its interface's arguments agree in number;
/// every bound call's arm is its interface's conformance in slot order, and its implementation,
/// matched against the requirement at that conformance's arguments and then its bounds'
/// dictionaries, returns the requirement's result there.
fn dictionaries(
    program: &Program,
    context: &Context<'_>,
    found: &mut Found,
) -> Result<(), InvalidBytecode> {
    let site = CodeLocation::default();
    let mut arities: HashMap<u32, usize> = HashMap::new();
    let mut by_interface: HashMap<u32, Vec<usize>> = HashMap::new();
    {
        let types = context.types.borrow();
        for (index, conformance) in program.conformances.iter().enumerate() {
            let own = |ty: &TypeId| {
                types.params(*ty) <= conformance.generics
                    && !matches!(types.get(*ty), Some(Shape::Closure(..)))
            };
            site.require(
                conformance.args.iter().all(own)
                    && conformance
                        .witnesses
                        .iter()
                        .all(|(_, args)| args.iter().all(own)),
                "a conformance's types name only its own type parameters",
            )?;
            if let Some(interface) = conformance.interface {
                site.require(
                    *arities.entry(interface).or_insert(conformance.args.len())
                        == conformance.args.len(),
                    "an interface's conformances give it as many arguments",
                )?;
                by_interface.entry(interface).or_default().push(index);
            }
        }
    }
    for declared in &program.bound_calls {
        {
            let types = context.types.borrow();
            site.require(
                declared
                    .types
                    .iter()
                    .chain(std::iter::once(&declared.result))
                    .all(|ty| !matches!(types.get(*ty), Some(Shape::Closure(..)))),
                "a requirement's types are not closures",
            )?;
        }
        let conformances = by_interface
            .get(&declared.interface)
            .map_or(&[][..], Vec::as_slice);
        site.require(
            declared.arms.len() == conformances.len(),
            "a bound call has an arm for each conformance of its interface",
        )?;
        for (&arm, &conformance) in declared.arms.iter().zip(conformances) {
            let (body, binding) = arm_matches(program, context, declared, arm, conformance)
                .map_err(|invariant| InvalidBytecode {
                    body: None,
                    pc: None,
                    invariant,
                })?;
            found.arms.push((conformance, body, binding));
        }
    }
    Ok(())
}

fn arm_matches(
    program: &Program,
    context: &Context<'_>,
    declared: &crate::code::BoundCallDecl,
    arm: u32,
    conformance: usize,
) -> Result<(BodyId, Binding), &'static str> {
    const MISMATCH: &str = "a bound call's arm takes and returns its requirement's types";
    let conformance = &program.conformances[conformance];
    let function = program
        .dictionary_calls
        .get(arm as usize)
        .ok_or("a bound call's arms name existing declarations")?
        .function;
    let id = *program
        .fns
        .get(function.0 as usize)
        .filter(|id| (id.0 as usize) < program.bodies.len())
        .ok_or("a dictionary declaration names an existing function")?;
    let body = program.body(id);
    let mut types = context.types.borrow_mut();
    let at = Binding::of(&conformance.args);
    let mut expected = declared
        .types
        .iter()
        .map(|&param| types.instantiate(param, &at))
        .collect::<Option<Vec<_>>>()
        .ok_or("a requirement names only its interface's arguments")?;
    for (interface, args) in &conformance.witnesses {
        expected.push(types.intern(Shape::Dict(*interface, args.clone())));
    }
    let result = types
        .instantiate(declared.result, &at)
        .ok_or("a requirement names only its interface's arguments")?;
    let params: Vec<TypeId> = body
        .entry
        .iter()
        .take(body.params.len())
        .filter_map(|ty| ty.id())
        .collect();
    if params.len() != expected.len() {
        return Err(MISMATCH);
    }
    let mut binding = Binding::default();
    let pairs = params.iter().copied().zip(expected.iter().copied());
    if !types.bind_arguments(pairs, &mut binding) {
        return Err(MISMATCH);
    }
    for ((&param, &actual), declaration) in params.iter().zip(&expected).zip(&body.params) {
        let param = types.instantiate(param, &binding).ok_or(MISMATCH)?;
        let fits = if declaration.mode == ParamMode::Inout {
            param == actual
        } else {
            types.within(actual, param)
        };
        if !fits {
            return Err(MISMATCH);
        }
    }
    let returned = types.instantiate(body.result, &binding).ok_or(MISMATCH)?;
    if types.within(returned, result) {
        Ok((id, binding))
    } else {
        Err(MISMATCH)
    }
}

fn body_types(
    context: &Context<'_>,
    body: &Body,
    site: CodeLocation,
    found: &mut Found,
) -> Result<Typing, InvalidBytecode> {
    let id = BodyId(site.body.expect("a body's site"));
    let points = frame_points(&body.code);
    let required = points
        .into_iter()
        .enumerate()
        .filter_map(|(pc, point)| point.then_some(pc as u32));
    site.require(
        body.frames.iter().map(|frame| frame.pc).eq(required),
        "frames name every branch target and instruction after an end",
    )?;
    let mut asked = Vec::new();
    let mut first = BTreeMap::new();
    let walked = walk(
        context,
        body,
        &body.frames,
        |event| match event {
            Event::Before(pc, state) => {
                super::traits::asked(&context.types.borrow(), body.code[pc], state, &mut asked);
                for question in asked.drain(..) {
                    first.entry(question).or_insert(pc);
                }
                operands(context, body, state, pc)
            }
            Event::Arrives(state, frame) => within(context, body, state, frame)
                .then_some(())
                .ok_or("the types that fall into a frame are within it"),
            Event::Branches(_, state, frame) => frame
                .is_some_and(|frame| within(context, body, state, frame))
                .then_some(())
                .ok_or("a branch reaches a frame its types are within"),
        },
        true,
    )
    .map_err(|refused| InvalidBytecode {
        body: site.body,
        pc: Some(refused.pc as u32),
        invariant: refused.invariant,
    })?;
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
    for (pc, op) in body.code.iter().enumerate() {
        if let Op::MapLit(..) | Op::Set(_) = op
            && let Some(made) = walked.typing.results[pc].and_then(Type::id)
            && let Shape::Map(key, _) | Shape::Set(key) = context.types.borrow().shape(made)
        {
            first.entry((*key, Trait::Hash)).or_insert(pc);
        }
    }
    let asked = first.into_iter();
    found
        .asked
        .extend(asked.map(|((ty, wanted), pc)| (id, pc, ty, wanted)));
    found.bound = found.bound.saturating_add(walked.bound);
    site.require(found.bound <= MAX_VERIFIER_FACTS, TOO_MANY_FACTS)?;
    let uses = walked.uses.into_iter();
    found
        .uses
        .extend(uses.map(|((generic, binding), pc)| (id, pc, generic, binding)));
    Ok(walked.typing)
}

/// A typed frame every register's type is within, a cell's being its own; a path never reaches an
/// unreachable one.
fn within(context: &Context<'_>, body: &Body, state: &[Type], frame: &Frame) -> bool {
    let types = context.types.borrow();
    frame.registers.as_ref().is_some_and(|registers| {
        registers.iter().all(|&(reg, ty)| {
            cell_type(body, reg).is_none_or(|cell| ty.id() == Some(cell))
                && state
                    .get(reg as usize)
                    .is_some_and(|&held| match (held, ty) {
                        (Type::Owned(held), Type::Owned(ty))
                        | (Type::Lent(held), Type::Lent(ty)) => types.within(held, ty),
                        _ => false,
                    })
        })
    })
}

fn operands(
    context: &Context<'_>,
    body: &Body,
    state: &[Type],
    pc: usize,
) -> Result<(), &'static str> {
    let types = context.types.borrow();
    let held = |reg: u32| state.get(reg as usize).copied().unwrap_or(Type::Void);
    let has = |ty: Type, need: Need| {
        ty.id()
            .is_some_and(|id| types.is_never(id) || satisfies(types.rep(id), need))
    };
    let op = body.code[pc];
    if falls_through(op) && pc + 1 >= body.code.len() {
        return Err("the last instruction of a body does not fall through");
    }
    let window = match op {
        Op::Call(_, _, start, count, _) => start..start + count,
        _ => 0..0,
    };
    for (reg, access) in op.effects(context.tables).accesses {
        let ty = held(reg);
        match access {
            Access::Drop | Access::Write | Access::Clobber => {}
            Access::Take(_) if window.contains(&reg) => {}
            Access::Take(need) if !transfers(op) => {
                if !(matches!(ty, Type::Owned(_)) && has(ty, need)) {
                    return Err("a consumed operand is owned and has its representation");
                }
            }
            Access::Read(need) | Access::Take(need) | Access::Update(need) => {
                if !has(ty, need) {
                    return Err("an operand holds its representation");
                }
            }
            Access::Inspect => {
                if ty == Type::Void {
                    return Err("an inspected operand holds a value");
                }
            }
        }
    }
    Ok(())
}

/// A whole local moved into a register keeps its type, a lent one included.
fn transfers(op: Op) -> bool {
    match op {
        Op::Assign(_, source) | Op::Load(_, source) | Op::Store(_, source) => {
            source.has_empty_path()
                && source.mode == crate::code::Mode::Move
                && matches!(source.place.root, crate::code::Root::Local(_))
        }
        _ => false,
    }
}

fn satisfies(rep: Rep, need: Need) -> bool {
    match need {
        Need::Any => true,
        Need::Int => rep == Rep::Int,
        Need::Float => rep == Rep::Float,
        Need::Bool => rep == Rep::Bool,
        Need::Number(kind) => rep == Shape::of_number(kind).rep(),
        Need::Boxed => rep != Rep::Any && rep.scalar().is_none(),
    }
}
