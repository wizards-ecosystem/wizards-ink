use std::collections::BTreeMap;

use crate::code::{Body, Callee, Mode, Op, Program, Reg, Root};

#[cfg(not(target_family = "wasm"))]
pub(super) use declared::Declared;

/// The leading integer fields of a builtin call's operand tuple: a host call's declaration, member
/// and method, which every generated wrapper writes as constants.
pub(crate) type Lead = [Option<i64>; 3];

/// A builtin call's lead, and the instruction that made its operands.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Operands {
    pub(crate) lead: Lead,
    #[cfg_attr(target_family = "wasm", expect(dead_code))]
    made: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fact {
    Int(i64),
    Tuple(Lead),
}

type Facts = BTreeMap<Reg, (Fact, usize)>;

/// The lead of each builtin call, by instruction, from the constants written earlier in its block:
/// every wrapper builds its operand tuple from literals just before the call.
pub(crate) fn leads(program: &Program, body: &Body) -> BTreeMap<usize, Operands> {
    let starts = super::block_starts(body);
    let mut found = BTreeMap::new();
    let mut facts = Facts::new();
    for (pc, &op) in body.code.iter().enumerate() {
        if starts.binary_search(&pc).is_ok() {
            facts.clear();
        }
        if let Op::Call(_, Callee::Builtin(_), window, _, _) = op {
            let operands = facts
                .get(&window)
                .map_or_else(Operands::default, |&(fact, made)| Operands {
                    lead: match fact {
                        Fact::Int(value) => [Some(value), None, None],
                        Fact::Tuple(lead) => lead,
                    },
                    made: Some(made),
                });
            found.insert(pc, operands);
        }
        step(program, &body.cells, (pc, op), &mut facts);
    }
    found
}

/// A cell register holds no fact: a callee writes it through a capture without naming it. Nor does
/// a register once lent: a write through the loan need not name it.
fn step(program: &Program, cells: &[Reg], (pc, op): (usize, Op), facts: &mut Facts) {
    let made = match op {
        Op::Int(_, value) => Some((Fact::Int(value), pc)),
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
                if let Some(&(Fact::Int(value), _)) = facts.get(&field) {
                    *slot = Some(value);
                }
            }
            Some((Fact::Tuple(lead), pc))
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
    use std::rc::Rc;

    use crate::builtin::Builtin;
    use crate::code::{Body, Callee, Op, Program, Shape, Type, TypeId, Types, Typing};
    use crate::foreign::binding::{Binding, Cross, Returns, Scalar};
    use crate::foreign::declaration::{Declaration, Function, Wit};
    use crate::numeric::{FloatKind, NumKind};
    use crate::run_world::RunWorld;
    use crate::types::Context;

    use super::super::{CodeLocation, InvalidBytecode};
    use super::{Lead, leads};

    #[derive(Clone, Copy, Debug)]
    enum Slot {
        Exact(TypeId),
        /// A struct whose one field has this type: a callable's holder, or a consumed resource.
        Held(TypeId),
    }

    /// What a host call passes, after its declaration's number, and what it returns.
    struct Member {
        operands: Vec<Slot>,
        result: TypeId,
    }

    type Members = BTreeMap<(u32, u32, Lead), Option<Rc<Member>>>;

    /// The image's binding and component members by the constants a host call names them with,
    /// and each member's types once derived.
    pub(in crate::verify) struct Declared<'program> {
        bindings: BTreeMap<(u32, i64), &'program Binding>,
        components: BTreeMap<(u32, i64), &'program Declaration>,
        exports: BTreeMap<(u32, i64, i64, i64), &'program Function>,
        members: RefCell<Members>,
    }

    impl<'program> Declared<'program> {
        pub(in crate::verify) fn new(program: &'program Program) -> Self {
            let bindings = program
                .bindings
                .iter()
                .map(|site| ((site.module.0, i64::from(site.item)), &*site.binding))
                .collect();
            let mut components = BTreeMap::new();
            let mut exports = BTreeMap::new();
            for site in &program.components {
                let at = |member: usize| i64::try_from(member).unwrap_or(i64::MAX);
                let (module, item) = (site.module.0, i64::from(site.item));
                components
                    .entry((module, item))
                    .or_insert(&*site.declaration);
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
                components,
                exports,
                members: RefCell::default(),
            }
        }

        /// Native code reads a host call's operands and stores its answer at the types the call's
        /// registers have, so those are the types the declaration member its constant operands name
        /// takes and returns ([ADR-0225] item 7).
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
                    matches!(
                        kind,
                        Builtin::NativeCall
                            | Builtin::NativeTwin
                            | Builtin::ComponentInstantiate
                            | Builtin::ComponentCall
                            | Builtin::ComponentClose
                    )
                    .then_some((id.0, kind))
                }
                _ => None,
            };
            if !body.code.iter().any(|op| host(op).is_some()) {
                return Ok(());
            }
            for (pc, operands) in leads(program, body) {
                let (Some((builtin, kind)), Some(result)) =
                    (host(&body.code[pc]), typing.results[pc].and_then(Type::id))
                else {
                    continue;
                };
                let mut types = context.types.borrow_mut();
                let member = self
                    .members
                    .borrow_mut()
                    .entry((builtin, body.module.0, operands.lead))
                    .or_insert_with(|| {
                        self.member(
                            &mut types,
                            &program.world,
                            kind,
                            body.module.0,
                            operands.lead,
                        )
                        .map(Rc::new)
                    })
                    .clone();
                let site = site.at(pc);
                let member = site.present(
                    member,
                    "a host call names a member of its declaration by constants",
                )?;
                site.require(
                    result == member.result,
                    "a host call's result is what its declaration member returns",
                )?;
                let passed = operands
                    .made
                    .and_then(|made| typing.results[made])
                    .and_then(Type::id);
                site.require(
                    passed.is_some_and(|passed| {
                        takes(&mut types, &program.world, &member.operands, passed)
                    }),
                    "a host call's operands are what its declaration member takes",
                )?;
            }
            Ok(())
        }

        fn member(
            &self,
            types: &mut Types,
            world: &RunWorld,
            kind: Builtin,
            module: u32,
            lead: Lead,
        ) -> Option<Member> {
            let [item, member, method] = lead;
            let int = types.intern(Shape::Int);
            let ints = |count| iter::repeat_n(Slot::Exact(int), count);
            Some(match kind {
                Builtin::NativeCall => self.native(types, module, lead)?,
                Builtin::NativeTwin => Member {
                    operands: self.native(types, module, lead)?.operands,
                    result: types.intern(Shape::Bool),
                },
                Builtin::ComponentInstantiate => Member {
                    operands: self
                        .components
                        .get(&(module, item?))?
                        .imports
                        .iter()
                        .map(|import| {
                            let params = import
                                .params
                                .iter()
                                .map(|param| lifted(types, world, param))
                                .collect::<Option<_>>()?;
                            let result = lifted(types, world, &import.result)?;
                            Some(Slot::Held(types.intern(Shape::Callable(params, result))))
                        })
                        .collect::<Option<_>>()?,
                    result: int,
                },
                Builtin::ComponentCall => {
                    let function = self.exports.get(&(module, item?, member?, method?))?;
                    let own = usize::from(method != Some(0));
                    let params = function.params.iter().skip(own).map(|param| match param {
                        Wit::Borrow(_) => Some(Slot::Exact(int)),
                        Wit::Own(_) => Some(Slot::Held(int)),
                        param => lifted(types, world, param).map(Slot::Exact),
                    });
                    let operands = ints(3).map(Some).chain(params).collect::<Option<_>>()?;
                    Member {
                        operands,
                        result: lifted(types, world, &function.result)?,
                    }
                }
                Builtin::ComponentClose => {
                    self.components.get(&(module, item?))?;
                    Member {
                        operands: ints(2).collect(),
                        result: types.intern(Shape::Unit),
                    }
                }
                _ => return None,
            })
        }

        /// A binding member's C arguments, and what `dispatch` answers: its C result, then each
        /// region it writes back.
        fn native(
            &self,
            types: &mut Types,
            module: u32,
            [item, member, _]: Lead,
        ) -> Option<Member> {
            let binding = self.bindings.get(&(module, item?))?;
            let member = usize::try_from(member?).ok()?;
            let int = types.intern(Shape::Int);
            let mut operands = vec![Slot::Exact(int)];
            let Some(function) = binding.functions.get(member) else {
                binding
                    .resources
                    .get(member.checked_sub(binding.functions.len())?)?;
                operands.push(Slot::Exact(int));
                return Some(Member {
                    operands,
                    result: int,
                });
            };
            for cross in &function.params {
                operands.push(match cross {
                    Cross::Scalar(scalar) => Slot::Exact(types.intern(scalar_shape(*scalar))),
                    Cross::View { .. } => Slot::Exact(types.intern(Shape::Bytes)),
                    Cross::Text => Slot::Exact(types.intern(Shape::Str)),
                    Cross::Handle => Slot::Exact(int),
                    Cross::Callback(callback) => {
                        let params = callback
                            .params
                            .iter()
                            .map(|&scalar| types.intern(scalar_shape(scalar)))
                            .collect();
                        let result =
                            types.intern(callback.result.map_or(Shape::Unit, scalar_shape));
                        Slot::Held(types.intern(Shape::Callable(params, result)))
                    }
                });
            }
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
            let result = if regions == 0 {
                raw
            } else {
                let bytes = types.intern(Shape::Bytes);
                let parts = iter::once(raw)
                    .chain(iter::repeat_n(bytes, regions))
                    .collect();
                types.intern(Shape::Tuple(parts))
            };
            Some(Member { operands, result })
        }
    }

    /// Whether `passed` is the declaration's number followed by `operands`: a lone `Int` when there
    /// are none.
    fn takes(types: &mut Types, world: &RunWorld, operands: &[Slot], passed: TypeId) -> bool {
        let int = types.intern(Shape::Int);
        let parts = match types.shape(passed) {
            Shape::Tuple(parts) => parts.clone(),
            _ => vec![passed],
        };
        parts.len() == operands.len() + 1
            && parts[0] == int
            && parts[1..].iter().zip(operands).all(|(&part, slot)| {
                let held = match *slot {
                    Slot::Exact(ty) => return part == ty,
                    Slot::Held(ty) => ty,
                };
                let Shape::Struct(id, args) = types.shape(part).clone() else {
                    return false;
                };
                if crate::types::catalogue::opaque(id) {
                    return false;
                }
                let [field] = world.struct_info(id).field_types[..] else {
                    return false;
                };
                types.instantiate(field, &crate::code::Binding::of(&args)) == Some(held)
            })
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
