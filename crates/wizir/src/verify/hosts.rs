use std::collections::BTreeMap;

use crate::code::{Body, Callee, Mode, Op, Program, Reg, Root};

#[cfg(not(target_family = "wasm"))]
pub(super) use declared::answers;

/// The leading integer fields of a builtin call's operand tuple: a host call's declaration, member
/// and method, which every generated wrapper writes as constants.
pub(crate) type Lead = [Option<i64>; 3];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fact {
    Int(i64),
    Tuple(Lead),
}

type Facts = BTreeMap<Reg, Fact>;

/// The lead of each builtin call control reaches, by instruction.
pub(crate) fn leads(program: &Program, body: &Body) -> BTreeMap<usize, Lead> {
    let mut found = BTreeMap::new();
    let starts = super::block_starts(body);
    let mut entering: BTreeMap<usize, Facts> = BTreeMap::from([(0, Facts::new())]);
    let mut work = vec![0];
    while let Some(start) = work.pop() {
        let Some(mut facts) = entering.get(&start).cloned() else {
            continue;
        };
        let end = starts
            .iter()
            .copied()
            .find(|&next| next > start)
            .unwrap_or(body.code.len());
        for pc in start..end {
            let op = body.code[pc];
            if let Op::Call(_, Callee::Builtin(_), window, _, _) = op {
                let lead = match facts.get(&window) {
                    Some(&Fact::Tuple(lead)) => lead,
                    _ => [None; 3],
                };
                found.insert(pc, lead);
            }
            step(program, op, &mut facts);
            if pc + 1 == end {
                for next in super::successors(op, pc + 1).into_iter().flatten() {
                    if next >= body.code.len() {
                        continue;
                    }
                    let joined = match entering.get(&next) {
                        None => facts.clone(),
                        Some(known) => meet(known, &facts),
                    };
                    if entering.get(&next) != Some(&joined) {
                        entering.insert(next, joined);
                        work.push(next);
                    }
                }
            }
        }
    }
    found
}

fn meet(left: &Facts, right: &Facts) -> Facts {
    left.iter()
        .filter(|(reg, fact)| right.get(reg) == Some(fact))
        .map(|(&reg, &fact)| (reg, fact))
        .collect()
}

fn step(program: &Program, op: Op, facts: &mut Facts) {
    let made = match op {
        Op::Int(_, value) => Some(Fact::Int(value)),
        Op::Assign(_, source) | Op::Load(_, source)
            if program.paths[source.place.path as usize].is_empty()
                && matches!(source.mode, Mode::Copy | Mode::Move) =>
        {
            match source.place.root {
                Root::Local(reg) => facts.get(&reg).copied(),
                Root::Capture(_) => None,
            }
        }
        Op::Tuple(_, start, count) => {
            let mut lead = [None; 3];
            for (field, slot) in (start..start + count).zip(&mut lead) {
                if let Some(&Fact::Int(value)) = facts.get(&field) {
                    *slot = Some(value);
                }
            }
            Some(Fact::Tuple(lead))
        }
        _ => None,
    };
    for reg in op.effects(program.tables()).changes() {
        facts.remove(&reg);
    }
    let dst = match op {
        Op::Int(dst, _) | Op::Assign(dst, _) | Op::Load(dst, _) | Op::Tuple(dst, _, _) => Some(dst),
        _ => None,
    };
    if let (Some(dst), Some(fact)) = (dst, made) {
        facts.insert(dst, fact);
    }
}

#[cfg(not(target_family = "wasm"))]
mod declared {
    use std::iter;

    use crate::builtin::Builtin;
    use crate::code::{Body, Callee, Op, Program, Shape, Type, TypeId, Types, Typing};
    use crate::foreign::binding::{Cross, Returns, Scalar};
    use crate::foreign::declaration::Wit;
    use crate::ids::ModuleId;
    use crate::numeric::{FloatKind, NumKind};
    use crate::run_world::RunWorld;
    use crate::types::Context;

    use super::super::{CodeLocation, InvalidBytecode};
    use super::{Lead, leads};

    /// Native code stores a host call's answer at the call's result type, so that type is the one
    /// the declaration member its constant operands name returns ([ADR-0225] item 7).
    pub(in crate::verify) fn answers(
        program: &Program,
        context: &Context<'_>,
        body: &Body,
        typing: &Typing,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let host = |op: &Op| match *op {
            Op::Call(_, Callee::Builtin(id), ..) => {
                let kind = program.world.builtins[id.0 as usize].row.kind;
                matches!(kind, Builtin::NativeCall | Builtin::ComponentCall).then_some(kind)
            }
            _ => None,
        };
        if !body.code.iter().any(|op| host(op).is_some()) {
            return Ok(());
        }
        for (pc, lead) in leads(program, body) {
            let Some(kind) = host(&body.code[pc]) else {
                continue;
            };
            let site = site.at(pc);
            let answer = {
                let mut types = context.types.borrow_mut();
                if kind == Builtin::NativeCall {
                    native(program, &mut types, body.module, lead)
                } else {
                    component(program, &mut types, body.module, lead)
                }
            };
            let answer = site.present(
                answer,
                "a host call names a member of its declaration by constants",
            )?;
            site.require(
                typing.results[pc].and_then(Type::id) == Some(answer),
                "a host call's result is what its declaration member returns",
            )?;
        }
        Ok(())
    }

    /// What `dispatch` answers: the member's C result, then each region it writes back.
    fn native(
        program: &Program,
        types: &mut Types,
        module: ModuleId,
        [item, member, _]: Lead,
    ) -> Option<TypeId> {
        let binding = &program
            .bindings
            .iter()
            .find(|site| site.module == module && Some(i64::from(site.item)) == item)?
            .binding;
        let member = usize::try_from(member?).ok()?;
        let Some(function) = binding.functions.get(member) else {
            binding
                .resources
                .get(member.checked_sub(binding.functions.len())?)?;
            return Some(types.intern(Shape::Int));
        };
        let raw = types.intern(match function.returns {
            Returns::Value(None) => Shape::Unit,
            Returns::Value(Some(scalar)) => scalar_shape(scalar),
            Returns::Status | Returns::SizeOrError | Returns::Handle | Returns::NullableHandle => {
                Shape::Int
            }
        });
        let regions = function
            .params
            .iter()
            .filter(|cross| matches!(cross, Cross::View { writable: true }))
            .count();
        if regions == 0 {
            return Some(raw);
        }
        let bytes = types.intern(Shape::Bytes);
        let parts = iter::once(raw)
            .chain(iter::repeat_n(bytes, regions))
            .collect();
        Some(types.intern(Shape::Tuple(parts)))
    }

    fn scalar_shape(scalar: Scalar) -> Shape {
        match scalar {
            Scalar::Bool => Shape::Bool,
            Scalar::Int(kind) => Shape::of_number(NumKind::Int(kind)),
            Scalar::Float => Shape::Float,
            Scalar::F32 => Shape::Raw(FloatKind::F32),
            Scalar::F64 => Shape::Raw(FloatKind::F64),
        }
    }

    /// What the component dispatch lifts: an export's result, or a resource method's.
    fn component(
        program: &Program,
        types: &mut Types,
        module: ModuleId,
        [item, member, method]: Lead,
    ) -> Option<TypeId> {
        let declaration = &program
            .components
            .iter()
            .find(|site| site.module == module && Some(i64::from(site.item)) == item)?
            .declaration;
        let member = usize::try_from(member?).ok()?;
        let function = match usize::try_from(method?).ok()? {
            0 => declaration
                .functions
                .iter()
                .find(|function| function.member == member)?,
            method => declaration
                .resources
                .iter()
                .find(|resource| resource.member == member)?
                .methods
                .get(method - 1)?,
        };
        lifted(types, &program.world, &function.result)
    }

    fn lifted(types: &mut Types, world: &RunWorld, wit: &Wit) -> Option<TypeId> {
        let shape = match wit {
            Wit::Bool => Shape::Bool,
            Wit::Int(kind) => Shape::of_number(NumKind::Int(*kind)),
            Wit::F32 => Shape::Raw(FloatKind::F32),
            Wit::F64 => Shape::Raw(FloatKind::F64),
            Wit::Float => Shape::Float,
            Wit::Text => Shape::Str,
            Wit::Bytes => Shape::Bytes,
            Wit::Unit => Shape::Unit,
            Wit::List(item) => Shape::List(lifted(types, world, item)?),
            Wit::Option(item) => Shape::Enum(world.option, vec![lifted(types, world, item)?]),
            Wit::Result(ok, err) => Shape::Enum(
                world.result,
                vec![lifted(types, world, ok)?, lifted(types, world, err)?],
            ),
            Wit::Tuple(items) => Shape::Tuple(
                items
                    .iter()
                    .map(|item| lifted(types, world, item))
                    .collect::<Option<_>>()?,
            ),
            Wit::Own(_) => Shape::Int,
            Wit::Borrow(_) => return None,
        };
        Some(types.intern(shape))
    }
}
