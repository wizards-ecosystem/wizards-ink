use std::collections::BTreeMap;

use crate::code::{Body, Callee, Mode, Op, Program, Reg, Root};

#[cfg(not(target_family = "wasm"))]
pub(super) use declared::Declared;

/// The leading integer fields of a builtin call's operand tuple: a host call's declaration, member
/// and method, which every generated wrapper writes as constants.
pub(crate) type Lead = [Option<i64>; 3];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fact {
    Int(i64),
    Tuple(Lead),
}

type Facts = BTreeMap<Reg, Fact>;

/// The lead of each builtin call, by instruction, from the constants written earlier in its block:
/// every wrapper builds its operand tuple from literals just before the call.
pub(crate) fn leads(program: &Program, body: &Body) -> BTreeMap<usize, Lead> {
    let starts = super::block_starts(body);
    let mut found = BTreeMap::new();
    let mut facts = Facts::new();
    for (pc, &op) in body.code.iter().enumerate() {
        if starts.binary_search(&pc).is_ok() {
            facts.clear();
        }
        if let Op::Call(_, Callee::Builtin(_), window, _, _) = op {
            let lead = match facts.get(&window) {
                Some(&Fact::Tuple(lead)) => lead,
                _ => [None; 3],
            };
            found.insert(pc, lead);
        }
        step(program, &body.cells, op, &mut facts);
    }
    found
}

/// A cell register holds no fact: a callee writes it through a capture without naming it. Nor does
/// a register once lent: a write through the loan need not name it.
fn step(program: &Program, cells: &[Reg], op: Op, facts: &mut Facts) {
    let made = match op {
        Op::Int(_, value) => Some(Fact::Int(value)),
        Op::Assign(_, source) | Op::Load(_, source)
            if program.paths[source.place.path as usize].is_empty()
                && matches!(source.mode, Mode::Copy | Mode::Move) =>
        {
            match source.place.root {
                Root::Local(reg) if cells.binary_search(&reg).is_err() => facts.get(&reg).copied(),
                Root::Local(_) | Root::Capture(_) => None,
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
    if let Op::Assign(_, source) | Op::Load(_, source) = op
        && source.mode == Mode::Borrow
        && let Root::Local(lender) = source.place.root
    {
        facts.remove(&lender);
    }
    let dst = match op {
        Op::Int(dst, _) | Op::Assign(dst, _) | Op::Load(dst, _) | Op::Tuple(dst, _, _) => Some(dst),
        _ => None,
    };
    if let (Some(dst), Some(fact)) = (dst, made)
        && cells.binary_search(&dst).is_err()
    {
        facts.insert(dst, fact);
    }
}

#[cfg(not(target_family = "wasm"))]
mod declared {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::iter;

    use crate::builtin::Builtin;
    use crate::code::{Body, Callee, Op, Program, Shape, Type, TypeId, Types, Typing};
    use crate::foreign::binding::{Binding, Cross, Returns, Scalar};
    use crate::foreign::declaration::{Function, Wit};
    use crate::numeric::{FloatKind, NumKind};
    use crate::run_world::RunWorld;
    use crate::types::Context;

    use super::super::{CodeLocation, InvalidBytecode};
    use super::{Lead, leads};

    /// The image's binding and component members by the constants a host call names them with,
    /// and each answer type once derived.
    pub(in crate::verify) struct Declared<'program> {
        bindings: BTreeMap<(u32, i64), &'program Binding>,
        exports: BTreeMap<(u32, i64, i64, i64), &'program Function>,
        answers: RefCell<BTreeMap<(bool, u32, Lead), Option<TypeId>>>,
    }

    impl<'program> Declared<'program> {
        pub(in crate::verify) fn new(program: &'program Program) -> Self {
            let bindings = program
                .bindings
                .iter()
                .map(|site| ((site.module.0, i64::from(site.item)), &*site.binding))
                .collect();
            let mut exports = BTreeMap::new();
            for site in &program.components {
                let at = |member: usize| i64::try_from(member).unwrap_or(i64::MAX);
                let (module, item) = (site.module.0, i64::from(site.item));
                for function in &site.declaration.functions {
                    exports
                        .entry((module, item, at(function.member), 0))
                        .or_insert(function);
                }
                for resource in &site.declaration.resources {
                    for (method, function) in resource.methods.iter().enumerate() {
                        exports
                            .entry((module, item, at(resource.member), at(method + 1)))
                            .or_insert(function);
                    }
                }
            }
            Self {
                bindings,
                exports,
                answers: RefCell::default(),
            }
        }

        /// Native code stores a host call's answer at the call's result type, so that type is the
        /// one the declaration member its constant operands name returns ([ADR-0225] item 7).
        pub(in crate::verify) fn check(
            &self,
            program: &Program,
            context: &Context<'_>,
            body: &Body,
            typing: &Typing,
            site: CodeLocation,
        ) -> Result<(), InvalidBytecode> {
            let host = |op: &Op| match *op {
                Op::Call(_, Callee::Builtin(id), ..) => {
                    let kind = program.world.builtins[id.0 as usize].row.kind;
                    matches!(kind, Builtin::NativeCall | Builtin::ComponentCall)
                        .then_some(kind == Builtin::NativeCall)
                }
                _ => None,
            };
            if !body.code.iter().any(|op| host(op).is_some()) {
                return Ok(());
            }
            for (pc, lead) in leads(program, body) {
                let (Some(native), Some(result)) =
                    (host(&body.code[pc]), typing.results[pc].and_then(Type::id))
                else {
                    continue;
                };
                let answer = *self
                    .answers
                    .borrow_mut()
                    .entry((native, body.module.0, lead))
                    .or_insert_with(|| {
                        let mut types = context.types.borrow_mut();
                        if native {
                            self.native(&mut types, body.module.0, lead)
                        } else {
                            self.component(&mut types, &program.world, body.module.0, lead)
                        }
                    });
                let site = site.at(pc);
                let answer = site.present(
                    answer,
                    "a host call names a member of its declaration by constants",
                )?;
                site.require(
                    result == answer,
                    "a host call's result is what its declaration member returns",
                )?;
            }
            Ok(())
        }

        /// What `dispatch` answers: the member's C result, then each region it writes back.
        fn native(
            &self,
            types: &mut Types,
            module: u32,
            [item, member, _]: Lead,
        ) -> Option<TypeId> {
            let binding = self.bindings.get(&(module, item?))?;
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
                Returns::Status
                | Returns::SizeOrError
                | Returns::Handle
                | Returns::NullableHandle => Shape::Int,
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

        /// What the component dispatch lifts: an export's result, or a resource method's.
        fn component(
            &self,
            types: &mut Types,
            world: &RunWorld,
            module: u32,
            [item, member, method]: Lead,
        ) -> Option<TypeId> {
            let function = self.exports.get(&(module, item?, member?, method?))?;
            lifted(types, world, &function.result)
        }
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
