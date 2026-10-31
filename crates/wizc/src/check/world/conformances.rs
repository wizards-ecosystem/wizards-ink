//! Interfaces and conformances as nominal facts
//! ([ADR-0133](../../../../../docs/decisions/0133-an-interface-is-conformed-to-explicitly.md)).
//!
//! A conformance is a fact about a type constructor and an interface instance,
//! the same in every module that can ask. Every module of one program is one
//! package until packages land (G-073), so ownership asks only whether the
//! program declared the type or the interface.

use super::type_lowering::{
    BoundRequirement, LoweredTypePath, TypeBoundScope, TypeCheckMode, TypeLoweringDiagnostics,
    TypeLoweringScope, push_bound_check, type_arity,
};
use super::*;

#[cfg(test)]
mod tests;

/// A declared interface. Its own type parameters are `Param(0..generics)`, and
/// inside a requirement `Self` is `Param(generics)`.
#[derive(Debug)]
pub struct InterfaceInfo {
    pub module: ModuleId,
    pub name: String,
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub requirements: Vec<RequirementInfo>,
    pub is_pub: bool,
    pub span: Span,
}

/// A signature every conformance supplies a function for.
#[derive(Debug)]
pub struct RequirementInfo {
    pub name: String,
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub params: Vec<ParamSig>,
    pub ret: Ty,
    /// The ceiling every implementation's inferred authority stays under.
    pub declared_effects: EffectSet,
    pub uses_span: Option<Span>,
    pub effect_params: Vec<u32>,
    pub span: Span,
}

/// The names a requirement's signature reads with: the interface's own
/// parameters, then `Self`.
#[derive(Debug)]
pub struct RequirementNames<'world> {
    pub world: &'world World,
    pub interface: &'world InterfaceInfo,
}

impl TypeNames for RequirementNames<'_> {
    fn struct_name(&self, id: StructId) -> &str {
        TypeNames::struct_name(self.world, id)
    }

    fn enum_name(&self, id: EnumId) -> &str {
        TypeNames::enum_name(self.world, id)
    }

    fn effect_path(&self, id: crate::check::effects::EffectId) -> &str {
        self.world.effects.path(id)
    }

    fn param_name(&self, index: u32) -> Option<&str> {
        if index == self.interface.generics {
            return Some("Self");
        }
        self.interface
            .generic_names
            .get(index as usize)
            .map(String::as_str)
    }
}

/// The type constructor a conformance is declared for, applied to the
/// conformance's own parameters in order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Head {
    Int,
    Fixed(crate::numeric::IntKind),
    Float,
    Bool,
    Str,
    Bytes,
    List,
    Map,
    Set,
    Deque,
    Heap,
    Task,
    Chan,
    Struct(StructId),
    Enum(EnumId),
}

/// `conform head<params> to interface<args>`.
#[derive(Debug)]
pub struct ConformanceInfo {
    pub module: ModuleId,
    /// The `conform` item's index among its module's items, which its
    /// functions name.
    pub item: u32,
    /// The header, from the conforming type to the interface.
    pub span: Span,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub witnesses: Vec<BoundWitness>,
    /// Absent when the written type cannot conform; the conformance then
    /// takes part in nothing.
    pub head: Option<Head>,
    pub interface: Option<InterfaceId>,
    pub args: Vec<Ty>,
    /// One function per requirement, in requirement order.
    pub implementations: Vec<Option<FnId>>,
    /// Written by the compiler: the JSON codec lowering derives for a type.
    pub derived: bool,
}

/// One interface bound on a type parameter, which is also one dictionary the
/// generic receives.
#[derive(Clone, PartialEq, Debug)]
pub struct BoundWitness {
    pub param: u32,
    pub interface: InterfaceId,
    pub args: Vec<Ty>,
}

impl InterfaceInfo {
    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        meter.work(1)?;
        for requirement in &self.requirements {
            requirement.prepare_drop(meter)?;
        }
        Ok(())
    }
}

impl RequirementInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        meter.work(1)?;
        for param in &self.params {
            param.prepare_drop(meter)?;
        }
        prepare_ty_drop(&self.ret, meter)?;
        self.declared_effects.prepare_drop(meter)?;
        meter.work(1)?;
        meter.work(self.effect_params.len())
    }
}

impl ConformanceInfo {
    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        meter.work(1)?;
        for witness in &self.witnesses {
            witness.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for arg in &self.args {
            prepare_ty_drop(arg, meter)?;
        }
        meter.work(1)?;
        meter.work(self.implementations.len())
    }
}

impl BoundWitness {
    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        for arg in &self.args {
            prepare_ty_drop(arg, meter)?;
        }
        Ok(())
    }
}

/// A conformance's header as signature lowering reads it, with the
/// implementations its block supplies.
pub(super) struct ConformanceUpdate {
    pub(super) id: ConformanceId,
    pub(super) head: Option<Head>,
    pub(super) interface: Option<InterfaceId>,
    pub(super) args: Vec<Ty>,
    pub(super) witnesses: Vec<BoundWitness>,
    pub(super) implementations: Vec<Option<FnId>>,
}

/// An interface's requirement signatures, in requirement order.
pub(super) struct InterfaceUpdate {
    pub(super) id: InterfaceId,
    pub(super) requirements: Vec<RequirementSignature>,
}

pub(super) struct RequirementSignature {
    pub(super) params: Vec<ParamSig>,
    pub(super) ret: Ty,
    pub(super) declared_effects: EffectSet,
    pub(super) effect_params: Vec<u32>,
}

/// What a bound, or the interface after `to`, names.
enum NamedBound {
    Interface(InterfaceId),
    /// An interface its module keeps private.
    Private,
    Trait,
    Type,
    /// `alias.Name`, where `alias` is not an imported module.
    NoModule,
    Missing,
}

/// One step of how a type meets an interface bound. An answer lists them in
/// preorder: a conformance is followed by the evidence for each of its own
/// interface bounds, in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Evidence {
    /// The asking generic's own bound, by its index among its witnesses.
    Bound(u32),
    Conformance(ConformanceId),
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) enum Entailment {
    Holds(Vec<Evidence>),
    Missing,
    /// The type is not known yet, or already failed; nothing is reported.
    Unknown,
}

/// The bounds in force where a question is asked.
#[derive(Clone, Copy)]
pub(crate) struct BoundScope<'traits> {
    pub(crate) traits: &'traits [TraitSet],
    pub(crate) interfaces: &'traits [BoundWitness],
}

impl Head {
    pub(crate) fn of(ty: &Ty) -> Option<Self> {
        Some(match ty {
            Ty::Int => Self::Int,
            Ty::Fixed(kind) => Self::Fixed(*kind),
            Ty::Float => Self::Float,
            Ty::Bool => Self::Bool,
            Ty::Str => Self::Str,
            Ty::Bytes => Self::Bytes,
            Ty::List(_) => Self::List,
            Ty::Map(..) => Self::Map,
            Ty::Set(_) => Self::Set,
            Ty::Deque(_) => Self::Deque,
            Ty::Heap(_) => Self::Heap,
            Ty::Task(_) => Self::Task,
            Ty::Chan(_) => Self::Chan,
            Ty::Struct(id, _) => Self::Struct(*id),
            Ty::Enum(id, _) => Self::Enum(*id),
            _ => return None,
        })
    }

    /// The module that declared the type, or `None` for an intrinsic type,
    /// which the standard library owns.
    pub(crate) fn owner(self, world: &World) -> Option<ModuleId> {
        match self {
            Self::Struct(id) => Some(world.struct_info(id).module),
            Self::Enum(id) => Some(world.enum_info(id).module),
            _ => None,
        }
    }

    /// The head applied to `Param(0..count)`: the conforming type as its own
    /// conformance sees it.
    pub(in crate::check) fn applied_to_params<M: Producer>(
        self,
        meter: &M,
        count: u32,
    ) -> Result<Ty, M::Error> {
        let args = params(meter, count)?;
        meter.nodes(1)?;
        if let Self::Struct(id) = self {
            return Ok(Ty::Struct(id, args));
        }
        if let Self::Enum(id) = self {
            return Ok(Ty::Enum(id, args));
        }
        let mut args = args.into_iter();
        let mut next = || Box::new(args.next().unwrap_or(Ty::Error));
        Ok(match self {
            Self::Int => Ty::Int,
            Self::Fixed(kind) => Ty::Fixed(kind),
            Self::Float => Ty::Float,
            Self::Bool => Ty::Bool,
            Self::Str => Ty::Str,
            Self::Bytes => Ty::Bytes,
            Self::List => Ty::List(next()),
            Self::Set => Ty::Set(next()),
            Self::Deque => Ty::Deque(next()),
            Self::Heap => Ty::Heap(next()),
            Self::Task => Ty::Task(next()),
            Self::Chan => Ty::Chan(next()),
            Self::Map => {
                let key = next();
                Ty::Map(key, next())
            }
            Self::Struct(_) | Self::Enum(_) => unreachable!("nominal heads returned above"),
        })
    }
}

/// Where an implementation's signature parts from its requirement's.
#[derive(PartialEq, Debug)]
pub(crate) enum Mismatch {
    TypeParameters,
    Arity,
    Inout(usize),
    Read(usize),
    Name(usize),
    Default(usize),
    /// The parameter's type the requirement expects here.
    Type(usize, Ty),
    Escapes(usize),
    /// The result the requirement expects here.
    Result(Ty),
}

impl World {
    /// Where `implementation` parts from `requirement`, read with `Self` as
    /// the conformance's head and the interface's parameters as its
    /// arguments, if it does.
    pub(in crate::check) fn implementation_mismatch<M: Producer>(
        &self,
        meter: &M,
        conformance: &ConformanceInfo,
        requirement: &RequirementInfo,
        implementation: &FnInfo,
    ) -> Result<Option<Mismatch>, M::Error> {
        let Some(head) = conformance.head else {
            return Ok(None);
        };
        if implementation.generics != conformance.generics {
            return Ok(Some(Mismatch::TypeParameters));
        }
        if implementation.params.len() != requirement.params.len() {
            return Ok(Some(Mismatch::Arity));
        }
        let mut substitution = copy_tys(meter, &conformance.args)?;
        let mut capacity = substitution.len() as u64;
        meter.grow(&mut substitution, &mut capacity, 1)?;
        substitution.push(head.applied_to_params(meter, conformance.generics)?);
        let found = (|| {
            for (index, (wanted, given)) in requirement
                .params
                .iter()
                .zip(&implementation.params)
                .enumerate()
            {
                meter.work(1)?;
                if wanted.inout != given.inout {
                    return Ok(Some(Mismatch::Inout(index)));
                }
                if wanted.read != given.read {
                    return Ok(Some(Mismatch::Read(index)));
                }
                if index > 0 && wanted.label != given.label {
                    return Ok(Some(Mismatch::Name(index)));
                }
                if given.default.is_some() {
                    return Ok(Some(Mismatch::Default(index)));
                }
                let expected = wanted.ty.instantiate_for(meter, &substitution)?;
                // A bare function parameter forwards whatever it is passed, so
                // it accepts any row the requirement's parameter has.
                let agrees = match (&expected, &given.ty) {
                    (
                        Ty::Fn(wanted_params, wanted_ret, _),
                        Ty::Fn(given_params, given_ret, Row::Forwarded),
                    ) if wanted_params.len() == given_params.len() => {
                        let mut agrees = wanted_ret.agrees_for(given_ret, meter)?;
                        for (wanted, given) in wanted_params.iter().zip(given_params) {
                            agrees = agrees && wanted.agrees_for(given, meter)?;
                        }
                        agrees
                    }
                    _ => expected.agrees_for(&given.ty, meter)?,
                };
                if !agrees {
                    return Ok(Some(Mismatch::Type(index, expected)));
                }
                prepare_ty_drop(&expected, meter)?;
                drop(expected);
                if wanted.nonescaping && matches!(given.ty, Ty::Fn(..)) && !given.nonescaping {
                    return Ok(Some(Mismatch::Escapes(index)));
                }
            }
            let expected = requirement.ret.instantiate_for(meter, &substitution)?;
            if !expected.agrees_for(&implementation.ret, meter)? {
                return Ok(Some(Mismatch::Result(expected)));
            }
            prepare_ty_drop(&expected, meter)?;
            drop(expected);
            Ok(None)
        })()?;
        prepare_ty_vector_drop(&substitution, meter)?;
        drop(substitution);
        Ok(found)
    }
}

impl World {
    pub fn interface_info(&self, id: InterfaceId) -> &InterfaceInfo {
        &self.interfaces[id.0 as usize]
    }

    pub fn conformance_info(&self, id: ConformanceId) -> &ConformanceInfo {
        &self.conformances[id.0 as usize]
    }

    /// Whether the program itself declared this module, rather than the
    /// standard library or the prelude.
    pub(crate) fn declared_by_program(&self, module: ModuleId) -> bool {
        module.0 as usize >= STD_MODULES && !self.is_prelude(module)
    }

    /// Whether `ty` meets `interface<args>` where the bounds in `scope` hold.
    pub(crate) fn entails_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        interface: InterfaceId,
        args: &[Ty],
        scope: BoundScope<'_>,
    ) -> Result<Entailment, CompilerError> {
        self.entails_with(&Controlled(budget), ty, interface, args, scope)
    }

    pub(super) fn entails_with<M: Policy>(
        &self,
        meter: &M,
        ty: &Ty,
        interface: InterfaceId,
        args: &[Ty],
        scope: BoundScope<'_>,
    ) -> Result<Entailment, M::Error> {
        meter.nodes(2)?;
        meter.prepay_retirement(2)?;
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        let mut evidence = Vec::new();
        let mut evidence_capacity = 0;
        let mut missing = false;
        let mut unknown = false;
        meter.grow(&mut pending, &mut pending_capacity, 1)?;
        pending.push((ty, interface, copy_tys(meter, args)?));
        while let Some((ty, interface, args)) = pending.pop() {
            meter.work(1)?;
            meter.poll()?;
            let step = match ty {
                Ty::Var(_) | Ty::Error => {
                    unknown = true;
                    None
                }
                Ty::Param(param) => {
                    let mut hit = None;
                    for (index, bound) in scope.interfaces.iter().enumerate() {
                        meter.work(1)?;
                        if bound.param == *param
                            && bound.interface == interface
                            && equal_tys(meter, &bound.args, &args)?
                        {
                            hit = Some(Evidence::Bound(meter.index(index)?));
                            break;
                        }
                    }
                    if hit.is_none() {
                        if unsettled(meter, None, &args)? {
                            unknown = true;
                        } else {
                            missing = true;
                        }
                    }
                    hit
                }
                _ => match self.conformance_for(meter, ty, interface, &args, scope)? {
                    None => {
                        if unsettled(meter, Some(ty), &args)? {
                            unknown = true;
                        } else {
                            missing = true;
                        }
                        None
                    }
                    Some(id) => {
                        let actual = arguments_of(meter, ty)?;
                        for bound in self.conformance_info(id).witnesses.iter().rev() {
                            meter.work(1)?;
                            let theta = actual
                                .get(bound.param as usize)
                                .copied()
                                .expect("a bound names a conformance parameter");
                            let wanted = instantiate_tys(meter, &bound.args, &actual)?;
                            meter.grow(&mut pending, &mut pending_capacity, 1)?;
                            pending.push((theta, bound.interface, wanted));
                        }
                        meter.work(1)?;
                        drop(actual);
                        Some(Evidence::Conformance(id))
                    }
                },
            };
            prepare_ty_vector_drop(&args, meter)?;
            drop(args);
            if let Some(step) = step {
                meter.grow(&mut evidence, &mut evidence_capacity, 1)?;
                evidence.push(step);
            }
        }
        meter.poll()?;
        Ok(if unknown {
            Entailment::Unknown
        } else if missing {
            Entailment::Missing
        } else {
            Entailment::Holds(evidence)
        })
    }

    /// The conformance of `ty`'s head to `interface<args>`, when one exists
    /// and the derived bounds it was declared with hold for `ty`'s arguments.
    /// Those bounds are judged where the conformance is declared, so an opaque
    /// type answers the same to every module that asks.
    fn conformance_for<M: Policy>(
        &self,
        meter: &M,
        ty: &Ty,
        interface: InterfaceId,
        args: &[Ty],
        scope: BoundScope<'_>,
    ) -> Result<Option<ConformanceId>, M::Error> {
        let Some(head) = Head::of(ty) else {
            return Ok(None);
        };
        let actual = arguments_of(meter, ty)?;
        let found = (|| {
            for (index, info) in self.conformances.iter().enumerate() {
                meter.work(1)?;
                if info.head != Some(head) || info.interface != Some(interface) {
                    continue;
                }
                let wanted = instantiate_tys(meter, &info.args, &actual)?;
                let same = equal_tys(meter, &wanted, args)?;
                prepare_ty_vector_drop(&wanted, meter)?;
                drop(wanted);
                if !same {
                    continue;
                }
                for (arg, traits) in actual.iter().zip(&info.bounds) {
                    for &trait_ in traits {
                        meter.work(1)?;
                        if !meter.holds_trait(self, info.module, arg, trait_, scope.traits)? {
                            return Ok(None);
                        }
                    }
                }
                return Ok(Some(ConformanceId(meter.index(index)?)));
            }
            Ok(None)
        })()?;
        meter.work(1)?;
        drop(actual);
        Ok(found)
    }

    /// The prelude's error-conversion interface, which `try` converts through.
    pub(crate) fn converts_to(&self) -> Option<InterfaceId> {
        let prelude = self.prelude_module?;
        self.module(prelude).interfaces.get("ConvertsTo").copied()
    }

    /// A conformance other than `chosen` that also applies to `ty` and
    /// `interface<args>`. Overlap is refused where conformances are declared;
    /// a use that reaches two names both rather than picking one.
    pub(crate) fn competing_conformance_in(
        &self,
        budget: &dyn Budget,
        chosen: ConformanceId,
        ty: &Ty,
        interface: InterfaceId,
        args: &[Ty],
        scope: BoundScope<'_>,
    ) -> Result<Option<ConformanceId>, CompilerError> {
        let meter = Controlled(budget);
        let Some(head) = Head::of(ty) else {
            return Ok(None);
        };
        let actual = arguments_of(&meter, ty)?;
        let found = (|| -> Result<Option<ConformanceId>, CompilerError> {
            'candidates: for (index, info) in self.conformances.iter().enumerate() {
                meter.work(1)?;
                if index == chosen.0 as usize
                    || info.head != Some(head)
                    || info.interface != Some(interface)
                {
                    continue;
                }
                let wanted = instantiate_tys(&meter, &info.args, &actual)?;
                let same = equal_tys(&meter, &wanted, args)?;
                prepare_ty_vector_drop(&wanted, &meter)?;
                drop(wanted);
                if !same {
                    continue;
                }
                for (arg, traits) in actual.iter().zip(&info.bounds) {
                    for &trait_ in traits {
                        meter.work(1)?;
                        if !meter.holds_trait(self, info.module, arg, trait_, scope.traits)? {
                            continue 'candidates;
                        }
                    }
                }
                return Ok(Some(ConformanceId(meter.index(index)?)));
            }
            Ok(None)
        })()?;
        meter.work(1)?;
        drop(actual);
        Ok(found)
    }

    /// The arguments `ty`'s head is applied to: the type arguments a call of a
    /// conformance's function takes for it.
    pub(crate) fn head_arguments_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<Ty>, CompilerError> {
        let meter = Controlled(budget);
        let actual = arguments_of(&meter, ty)?;
        let copied = (|| -> Result<Vec<Ty>, CompilerError> {
            let mut copied = Vec::new();
            meter.grow(&mut copied, &mut 0, actual.len())?;
            for arg in &actual {
                copied.push((*arg).copy_for(&meter)?);
            }
            Ok(copied)
        })()?;
        meter.work(1)?;
        drop(actual);
        Ok(copied)
    }

    /// `Type` to `Interface<args>` in module `m`, as the conformance writes it.
    pub(crate) fn conformance_text_in(
        &self,
        budget: &dyn Budget,
        id: ConformanceId,
    ) -> Result<String, CompilerError> {
        let meter = Controlled(budget);
        let info = self.conformance_info(id);
        let (Some(head), Some(interface)) = (info.head, info.interface) else {
            return crate::compiler_control::materialize::copy_text(
                budget,
                "an unreadable conformance",
            );
        };
        let (conforming, instance) = self.pair_text(&meter, info, head, interface)?;
        let text = crate::compiler_control::materialize::format_text(
            budget,
            format_args!(
                "`{conforming}` to `{instance}` in module `{}`",
                self.module(info.module).name
            ),
        )?;
        meter.work(2)?;
        drop((conforming, instance));
        Ok(text)
    }

    /// The conformance that comes before `id` for the same type and interface
    /// pair, if any: two conformances are one pair when their interface
    /// arguments could be equal. A conformance in a module that `id`'s module
    /// imports from comes first; otherwise the module and source order decide.
    pub(in crate::check) fn first_overlap<M: Producer>(
        &self,
        meter: &M,
        id: ConformanceId,
    ) -> Result<Option<ConformanceId>, M::Error> {
        let info = self.conformance_info(id);
        let (Some(head), Some(interface)) = (info.head, info.interface) else {
            return Ok(None);
        };
        for (index, other) in self.conformances.iter().enumerate() {
            meter.work(1)?;
            if index == id.0 as usize
                || other.head != Some(head)
                || other.interface != Some(interface)
            {
                continue;
            }
            let first = if other.module == info.module {
                index < id.0 as usize
            } else if self.imports_from(meter, info.module, other.module)? {
                true
            } else if self.imports_from(meter, other.module, info.module)? {
                false
            } else {
                index < id.0 as usize
            };
            if !first {
                continue;
            }
            let left = applied(meter, info.generics, &info.args)?;
            let right = applied(meter, other.generics, &other.args)?;
            let overlaps = overlaps_with(meter, &left, &right)?;
            meter.work(2)?;
            drop((left, right));
            if overlaps {
                return Ok(Some(ConformanceId(meter.index(index)?)));
            }
        }
        Ok(None)
    }

    /// Whether `from` imports `to`, or a type or an interface `to` declares.
    fn imports_from<M: Producer>(
        &self,
        meter: &M,
        from: ModuleId,
        to: ModuleId,
    ) -> Result<bool, M::Error> {
        let info = self.module(from);
        for target in info.imports.values() {
            meter.work(1)?;
            if *target == to {
                return Ok(true);
            }
        }
        for def in info.types.values() {
            meter.work(1)?;
            let owner = match *def {
                TypeDef::Struct(id) => self.struct_info(id).module,
                TypeDef::Enum(id) => self.enum_info(id).module,
            };
            if owner == to {
                return Ok(true);
            }
        }
        for id in info.interfaces.values() {
            meter.work(1)?;
            if self.interface_info(*id).module == to {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The head's own parameters, followed by the interface arguments: the shape
/// two conformances of one head and interface are compared by.
fn applied<M: Producer>(meter: &M, generics: u32, args: &[Ty]) -> Result<Ty, M::Error> {
    let mut parts = Vec::new();
    let mut capacity = 0;
    meter.grow(&mut parts, &mut capacity, 1)?;
    meter.nodes(1)?;
    parts.push(Ty::Tuple(params(meter, generics)?));
    for arg in args {
        meter.work(1)?;
        meter.grow(&mut parts, &mut capacity, 1)?;
        parts.push(arg.copy_for(meter)?);
    }
    meter.nodes(1)?;
    Ok(Ty::Tuple(parts))
}

/// The arguments `ty`'s head is applied to, in order.
fn arguments_of<'ty, M: Producer>(meter: &M, ty: &'ty Ty) -> Result<Vec<&'ty Ty>, M::Error> {
    let mut values = bootstrap::materialize::vector(meter)?;
    let mut capacity = 0;
    for child in ty.children() {
        meter.work(1)?;
        meter.grow(&mut values, &mut capacity, 1)?;
        values.push(child);
    }
    Ok(values)
}

fn params<M: Producer>(meter: &M, count: u32) -> Result<Vec<Ty>, M::Error> {
    let mut values = Vec::new();
    let mut capacity = 0;
    for index in 0..count {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut values, &mut capacity, 1)?;
        values.push(Ty::Param(index));
    }
    Ok(values)
}

fn copy_tys<M: Producer>(meter: &M, values: &[Ty]) -> Result<Vec<Ty>, M::Error> {
    let mut copied = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        meter.grow(&mut copied, &mut capacity, 1)?;
        copied.push(value.copy_for(meter)?);
    }
    Ok(copied)
}

fn instantiate_tys<M: Producer>(
    meter: &M,
    values: &[Ty],
    args: &[&Ty],
) -> Result<Vec<Ty>, M::Error> {
    let substitution = {
        let mut owned = Vec::new();
        let mut capacity = 0;
        for arg in args {
            meter.work(1)?;
            meter.grow(&mut owned, &mut capacity, 1)?;
            owned.push((*arg).copy_for(meter)?);
        }
        owned
    };
    let mut instantiated = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        meter.grow(&mut instantiated, &mut capacity, 1)?;
        instantiated.push(value.instantiate_for(meter, &substitution)?);
    }
    prepare_ty_vector_drop(&substitution, meter)?;
    drop(substitution);
    Ok(instantiated)
}

/// Whether a type or arguments still hold a part inference has not settled,
/// or one that already failed: no conformance can be ruled out for them yet.
/// `Never` is settled: it conforms to nothing.
fn unsettled<M: Producer>(meter: &M, ty: Option<&Ty>, args: &[Ty]) -> Result<bool, M::Error> {
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    let mut pending = Vec::new();
    let mut capacity = 0;
    meter.grow(
        &mut pending,
        &mut capacity,
        args.len() + usize::from(ty.is_some()),
    )?;
    pending.extend(ty);
    pending.extend(args);
    while let Some(ty) = pending.pop() {
        meter.work(1)?;
        if matches!(ty, Ty::Var(_) | Ty::Error) {
            return Ok(true);
        }
        for child in ty.children() {
            meter.work(1)?;
            meter.grow(&mut pending, &mut capacity, 1)?;
            pending.push(child);
        }
    }
    Ok(false)
}

fn equal_tys<M: Producer>(meter: &M, left: &[Ty], right: &[Ty]) -> Result<bool, M::Error> {
    meter.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        if !left.equal_for(right, meter)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Where a bound name is read, which decides what a name that is not an
/// interface is told.
#[derive(Clone, Copy)]
enum BoundSite {
    Bound,
    Conformance,
}

impl World {
    /// What `segments` name where a bound or a conformance's interface goes,
    /// or `None` for a path no bound has.
    fn named_bound(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        segments: &[ast::Name],
    ) -> Result<Option<NamedBound>, CompilerError> {
        let found = match segments {
            [name] => {
                let text = name.text.as_str();
                meter.work(meter.add(1, text.len())?)?;
                if let Some(&id) = self.module(module_id).interfaces.get(text) {
                    return Ok(Some(NamedBound::Interface(id)));
                }
                if let Some(prelude) = self.prelude_module {
                    meter.work(meter.add(1, text.len())?)?;
                    if let Some(&id) = self.module(prelude).interfaces.get(text)
                        && self.interface_info(id).is_pub
                    {
                        return Ok(Some(NamedBound::Interface(id)));
                    }
                }
                if Trait::parse_in(meter.0, text)?.is_some() {
                    NamedBound::Trait
                } else if self.names_type(meter, module_id, text)? {
                    NamedBound::Type
                } else {
                    NamedBound::Missing
                }
            }
            [alias, name] => {
                meter.work(meter.add(1, alias.text.len())?)?;
                let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
                    return Ok(Some(NamedBound::NoModule));
                };
                meter.work(meter.add(1, name.text.len())?)?;
                match self.module(target).interfaces.get(&name.text) {
                    Some(&id) if self.interface_info(id).module == target => {
                        if self.interface_info(id).is_pub {
                            NamedBound::Interface(id)
                        } else {
                            NamedBound::Private
                        }
                    }
                    _ => {
                        meter.work(meter.add(1, name.text.len())?)?;
                        if self.module(target).types.contains_key(&name.text) {
                            NamedBound::Type
                        } else {
                            NamedBound::Missing
                        }
                    }
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(found))
    }

    /// Whether `name` is a built-in type or a type `module_id` can name.
    fn names_type(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        name: &str,
    ) -> Result<bool, CompilerError> {
        for reserved in RESERVED_TYPE_NAMES {
            meter.work(1)?;
            if meter.text_eq(name, reserved)? {
                return Ok(true);
            }
        }
        meter.work(meter.add(1, name.len())?)?;
        Ok(self.module(module_id).types.contains_key(name))
    }

    fn report_bound_name(
        &self,
        meter: &Controlled<'_>,
        found: NamedBound,
        segments: &[ast::Name],
        span: Span,
        site: BoundSite,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let mut written = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut written, &mut 0, segments.len())?;
        for segment in segments {
            written.push(bootstrap::materialize::text_record(meter, &segment.text)?);
        }
        let path = dotted_text(meter, &written)?;
        prepare_texts_drop(&written, meter)?;
        drop(written);
        match found {
            NamedBound::Interface(_) => unreachable!("an interface is not reported"),
            NamedBound::Private => diagnostics.error(
                meter,
                "private-item",
                span,
                format_args!("`{path}` is private: mark it `pub` to use it here"),
            ),
            NamedBound::Trait => match site {
                BoundSite::Bound => diagnostics.error(
                    meter,
                    "type-arity",
                    span,
                    format_args!("`{path}` is a derived trait and takes no type arguments"),
                ),
                BoundSite::Conformance => diagnostics.error(
                    meter,
                    "not-an-interface",
                    span,
                    format_args!(
                        "`{path}` is a derived trait, which a type has structurally: no conformance supplies it"
                    ),
                ),
            },
            NamedBound::Type => match site {
                BoundSite::Bound => diagnostics.error(
                    meter,
                    "not-an-interface",
                    span,
                    format_args!(
                        "`{path}` is a type, not an interface: a bound names a derived trait or an interface"
                    ),
                ),
                BoundSite::Conformance => diagnostics.error(
                    meter,
                    "not-an-interface",
                    span,
                    format_args!(
                        "`{path}` is a type, not an interface: `conform` names an interface after `to`"
                    ),
                ),
            },
            NamedBound::NoModule => diagnostics.error(
                meter,
                "unknown-module",
                span,
                format_args!("`{}` is not an imported module", segments[0].text),
            ),
            NamedBound::Missing => match site {
                BoundSite::Bound => diagnostics.error(
                    meter,
                    "unknown-trait",
                    span,
                    format_args!(
                        "no trait or interface `{path}`: v0.2 derives Show, Eq, Ord, Hash, and Data structurally, and a program declares an interface with `interface`"
                    ),
                ),
                BoundSite::Conformance => diagnostics.error(
                    meter,
                    "unknown-trait",
                    span,
                    format_args!("no interface `{path}` is declared or imported here"),
                ),
            },
        }?;
        meter.work(1)?;
        drop(path);
        Ok(())
    }

    /// The interface bounds written on `generics`, the first of them type
    /// parameter `offset`. Where `allowed` is false an interface bound is
    /// refused: only a call goes through one.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn interface_bounds(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        offset: u32,
        generics: &[ast::GenericParam],
        allowed: bool,
        diagnostics: &mut TransferredVec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<Vec<BoundWitness>, CompilerError> {
        let mut witnesses: Vec<BoundWitness> = bootstrap::materialize::vector(meter)?;
        let mut capacity = 0;
        for (index, param) in generics.iter().enumerate() {
            meter.work(1)?;
            let param_index = meter.index(meter.add(offset as usize, index)?)?;
            for bound in &param.bounds {
                meter.work(1)?;
                let type_ref = scope.module.ty(*bound);
                let span = type_ref.span;
                let (segments, written) = match &type_ref.kind {
                    ast::TypeRefKind::Missing => continue,
                    ast::TypeRefKind::Path { segments, args } => (segments, args),
                    _ => {
                        diagnostics.error(
                            meter,
                            "unknown-trait",
                            span,
                            format_args!(
                                "a bound names a derived trait or an interface, as `Name` or `module.Name`"
                            ),
                        )?;
                        continue;
                    }
                };
                if written.is_empty()
                    && let [name] = segments.as_slice()
                    && Trait::parse_in(meter.0, &name.text)?.is_some()
                {
                    continue;
                }
                let id = match self.named_bound(meter, scope.module_id, segments)? {
                    Some(NamedBound::Interface(id)) => id,
                    Some(other) => {
                        self.report_bound_name(
                            meter,
                            other,
                            segments,
                            span,
                            BoundSite::Bound,
                            diagnostics,
                        )?;
                        continue;
                    }
                    None => {
                        diagnostics.error(
                            meter,
                            "unknown-trait",
                            span,
                            format_args!(
                                "a bound names a derived trait or an interface, as `Name` or `module.Name`"
                            ),
                        )?;
                        continue;
                    }
                };
                if !allowed {
                    diagnostics.error(
                        meter,
                        "interface-bound-place",
                        span,
                        format_args!(
                            "an interface bound goes on a function's or a conformance's type parameter, where a call can go through it; a type's or an interface's own parameters take derived traits only"
                        ),
                    )?;
                    continue;
                }
                let Some(args) = self.interface_arguments(
                    meter,
                    scope,
                    id,
                    written,
                    span,
                    diagnostics,
                    checks,
                    check_capacity,
                )?
                else {
                    continue;
                };
                let mut repeated = false;
                for witness in &witnesses {
                    meter.work(1)?;
                    if witness.param == param_index
                        && witness.interface == id
                        && equal_tys(meter, &witness.args, &args)?
                    {
                        repeated = true;
                        break;
                    }
                }
                if repeated {
                    prepare_ty_vector_drop(&args, meter)?;
                    drop(args);
                    continue;
                }
                let witness = bootstrap::materialize::record(meter, || {
                    Ok(BoundWitness {
                        param: param_index,
                        interface: id,
                        args,
                    })
                })?;
                meter.grow(&mut witnesses, &mut capacity, 1)?;
                witnesses.push(witness);
            }
        }
        Ok(witnesses)
    }

    /// `interface<written>` lowered in `scope`, when the arguments fit it.
    #[expect(clippy::too_many_arguments)]
    fn interface_arguments(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        id: InterfaceId,
        written: &[ast::TypeId],
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<Option<Vec<Ty>>, CompilerError> {
        let mut args = bootstrap::materialize::vector(meter)?;
        let mut capacity = 0;
        for arg in written {
            meter.work(1)?;
            let ty =
                self.lower_signature_type(meter, scope, *arg, diagnostics, checks, check_capacity)?;
            meter.grow(&mut args, &mut capacity, 1)?;
            args.push(ty);
        }
        let info = self.interface_info(id);
        if !type_arity(
            meter,
            args.len(),
            info.generics as usize,
            &info.name,
            span,
            diagnostics,
        )? {
            prepare_ty_vector_drop(&args, meter)?;
            drop(args);
            return Ok(None);
        }
        for (arg, wanted) in args.iter().zip(&info.bounds) {
            for &trait_ in wanted {
                meter.work(1)?;
                push_bound_check(
                    meter,
                    checks,
                    check_capacity,
                    BoundRequirement {
                        scope: TypeBoundScope {
                            module_id: scope.module_id,
                            bounds: scope.bounds,
                        },
                        arg,
                        wanted: trait_,
                        owner: &info.name,
                        span,
                    },
                )?;
            }
        }
        Ok(Some(args))
    }

    /// Each requirement's signature, read with `Self` as the type parameter
    /// after the interface's own.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn interface_signatures(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        id: InterfaceId,
        def: &ast::InterfaceDef,
        diagnostics: &mut TransferredVec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<InterfaceUpdate, CompilerError> {
        let info = self.interface_info(id);
        let receiver = info.generics;
        let mut names = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut names, &mut 0, info.generic_names.len() + 1)?;
        for name in &info.generic_names {
            names.push(bootstrap::materialize::text_record(meter, name)?);
        }
        names.push(bootstrap::materialize::text_record(meter, "Self")?);
        let mut bounds = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut bounds, &mut 0, info.bounds.len() + 1)?;
        for set in &info.bounds {
            bounds.push(set.copy_with(meter)?);
        }
        bounds.push(TraitSet::new_in(meter.0)?);
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &names,
            bounds: &bounds,
        };
        let refused = self.interface_bounds(
            meter,
            scope,
            0,
            &def.generics,
            false,
            diagnostics,
            checks,
            check_capacity,
        )?;
        meter.work(1)?;
        drop(refused);
        let mut requirements = bootstrap::materialize::vector(meter)?;
        let mut capacity = 0;
        for registered in &info.requirements {
            meter.work(1)?;
            let mut written = None;
            for requirement in &def.requirements {
                meter.work(1)?;
                if requirement.span == registered.span {
                    written = Some(requirement);
                    break;
                }
            }
            let written = written.expect("a registered requirement is written in its interface");
            let signature = self.requirement_signature(
                meter,
                scope,
                receiver,
                written,
                diagnostics,
                checks,
                check_capacity,
            )?;
            meter.grow(&mut requirements, &mut capacity, 1)?;
            requirements.push(signature);
        }
        prepare_texts_drop(&names, meter)?;
        prepare_bounds_drop(&bounds, meter)?;
        drop((names, bounds));
        bootstrap::materialize::record(meter, || Ok(InterfaceUpdate { id, requirements }))
    }

    #[expect(clippy::too_many_arguments)]
    fn requirement_signature(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        receiver: u32,
        written: &ast::Requirement,
        diagnostics: &mut TransferredVec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<RequirementSignature, CompilerError> {
        if let Some(first) = written.generics.first() {
            diagnostics.error(
                meter,
                "generic-requirement",
                first.name.span,
                format_args!(
                    "a requirement takes no type parameters of its own: give the interface the parameter, as in `interface Decode<T>`, and each conformance and bound supplies it"
                ),
            )?;
            // The refused parameters stay in scope, so the signature that
            // names them draws nothing more.
            let mut names: Vec<String> = bootstrap::materialize::vector(meter)?;
            let count = meter.add(scope.generics.len(), written.generics.len())?;
            meter.grow(&mut names, &mut 0, count)?;
            for name in scope.generics {
                names.push(bootstrap::materialize::text_record(meter, name)?);
            }
            for generic in &written.generics {
                names.push(bootstrap::materialize::text_record(
                    meter,
                    &generic.name.text,
                )?);
            }
            let mut bounds: Vec<TraitSet> = bootstrap::materialize::vector(meter)?;
            meter.grow(&mut bounds, &mut 0, count)?;
            for set in scope.bounds {
                bounds.push(set.copy_with(meter)?);
            }
            for _ in &written.generics {
                bounds.push(TraitSet::new_in(meter.0)?);
            }
            let widened = TypeLoweringScope {
                generics: &names,
                bounds: &bounds,
                ..scope
            };
            let signature = self.requirement_types(
                meter,
                widened,
                receiver,
                written,
                diagnostics,
                checks,
                check_capacity,
            );
            prepare_texts_drop(&names, meter)?;
            prepare_bounds_drop(&bounds, meter)?;
            drop((names, bounds));
            return signature;
        }
        self.requirement_types(
            meter,
            scope,
            receiver,
            written,
            diagnostics,
            checks,
            check_capacity,
        )
    }

    #[expect(clippy::too_many_arguments)]
    fn requirement_types(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        receiver: u32,
        written: &ast::Requirement,
        diagnostics: &mut TransferredVec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<RequirementSignature, CompilerError> {
        let mut params = bootstrap::materialize::vector(meter)?;
        let mut capacity = 0;
        for param in &written.params {
            meter.work(1)?;
            let ty = self.lower_parameter_type(
                meter,
                scope,
                param.ty,
                param.inout,
                diagnostics,
                checks,
                check_capacity,
            )?;
            if let Some(default) = param.default {
                diagnostics.error(
                    meter,
                    "requirement-default",
                    scope.module.expr(default).span,
                    format_args!(
                        "a requirement's parameters take no defaults: a call through the interface supplies every argument"
                    ),
                )?;
            }
            let pattern = scope.module.pat(param.pattern);
            let label = match &pattern.kind {
                ast::PatKind::Path {
                    segments,
                    args: None,
                } if segments.len() == 1 => {
                    Some(bootstrap::materialize::text(meter, &segments[0].text)?)
                }
                _ => None,
            };
            let lent = matches!(ty, Ty::Fn(..));
            let value = bootstrap::materialize::record(meter, || {
                Ok(ParamSig {
                    label,
                    pattern: param.pattern,
                    inout: param.inout,
                    read: param.read,
                    ty,
                    default: None,
                    span: pattern.span,
                    nonescaping: lent,
                })
            })?;
            meter.grow(&mut params, &mut capacity, 1)?;
            params.push(value);
        }
        let receives = match params.first() {
            Some(first) => match first.ty {
                Ty::Param(index) => index == receiver,
                Ty::Error => true,
                _ => false,
            },
            None => false,
        };
        if !receives && self.json_module != Some(scope.module_id) {
            diagnostics.error(
                meter,
                "requirement-receiver",
                written.name.span,
                format_args!(
                    "`{}` must take the conforming type first, as `value: Self` or `value: inout Self`: that parameter is what a call dispatches on",
                    written.name.text
                ),
            )?;
        }
        let ret = match written.ret {
            Some(ty) => {
                self.lower_signature_type(meter, scope, ty, diagnostics, checks, check_capacity)?
            }
            None => bootstrap::materialize::tuple(meter, bootstrap::materialize::vector(meter)?)?,
        };
        let declared_effects =
            self.resolve_uses_with(meter, scope.module_id, written.uses.as_ref(), diagnostics)?;
        let mut effect_params = bootstrap::materialize::vector(meter)?;
        let mut effect_capacity = 0;
        for (index, param) in params.iter().enumerate() {
            if !matches!(param.ty, Ty::Fn(_, _, Row::Forwarded)) {
                continue;
            }
            let value = bootstrap::materialize::record(meter, || meter.index(index))?;
            meter.grow(&mut effect_params, &mut effect_capacity, 1)?;
            effect_params.push(value);
        }
        bootstrap::materialize::record(meter, || {
            Ok(RequirementSignature {
                params,
                ret,
                declared_effects,
                effect_params,
            })
        })
    }

    /// The conforming type's head, the interface instance, and the bounds a
    /// conformance's header declares.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn conformance_header(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        id: ConformanceId,
        def: &ast::ConformDef,
        diagnostics: &mut TransferredVec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<ConformanceUpdate, CompilerError> {
        let info = self.conformance_info(id);
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &info.generic_names,
            bounds: &info.bounds,
        };
        for param in &def.generics {
            meter.work(1)?;
            let name = param.name.text.as_str();
            let shadows = self.names_type(meter, module_id, name)? || {
                meter.work(meter.add(1, name.len())?)?;
                self.module(module_id).interfaces.contains_key(name)
            };
            if shadows {
                diagnostics.error(
                    meter,
                    "conformance-target",
                    param.name.span,
                    format_args!(
                        "this declares a type parameter named `{name}`: a conformance's parameters stand for its type's own, so it conforms the type for every argument, as in `conform List<T> to ...`"
                    ),
                )?;
            }
        }
        let head = match (def.target.first(), def.target.last()) {
            (Some(first), Some(last)) => {
                let span = Span::new(first.span.start, last.span.end);
                let mut args = bootstrap::materialize::vector(meter)?;
                meter.grow(&mut args, &mut 0, info.generics as usize)?;
                for index in 0..info.generics {
                    args.push(bootstrap::materialize::leaf(meter, || Ty::Param(index))?);
                }
                let ty = self.lower_path_type_with(
                    meter,
                    scope,
                    LoweredTypePath {
                        segments: &def.target,
                        args,
                        span,
                    },
                    diagnostics,
                    &mut TypeCheckMode::Deferred {
                        checks,
                        capacity: check_capacity,
                    },
                )?;
                let mut head = Head::of(&ty);
                if head.is_none() && !matches!(ty, Ty::Error) {
                    diagnostics.error(
                        meter,
                        "conformance-target",
                        span,
                        format_args!(
                            "a conformance names a struct, an enum, or a built-in type, followed by its own type parameters"
                        ),
                    )?;
                }
                meter.work(1)?;
                let takes = ty.children().count();
                if head.is_some() && takes != info.generics as usize {
                    diagnostics.error(
                        meter,
                        "conformance-target",
                        span,
                        format_args!(
                            "`{}` takes {takes} type parameters and this conformance declares {}: a conformance names its type followed by exactly the type's own parameters",
                            last.text, info.generics
                        ),
                    )?;
                    head = None;
                }
                prepare_ty_drop(&ty, meter)?;
                drop(ty);
                head
            }
            _ => None,
        };
        let interface_ref = module.ty(def.interface);
        let span = interface_ref.span;
        let found = match &interface_ref.kind {
            ast::TypeRefKind::Missing => None,
            ast::TypeRefKind::Path { segments, args } => {
                match self.named_bound(meter, module_id, segments)? {
                    Some(NamedBound::Interface(interface)) => self
                        .interface_arguments(
                            meter,
                            scope,
                            interface,
                            args,
                            span,
                            diagnostics,
                            checks,
                            check_capacity,
                        )?
                        .map(|args| (interface, args)),
                    Some(other) => {
                        self.report_bound_name(
                            meter,
                            other,
                            segments,
                            span,
                            BoundSite::Conformance,
                            diagnostics,
                        )?;
                        None
                    }
                    None => {
                        diagnostics.error(
                            meter,
                            "not-an-interface",
                            span,
                            format_args!("`conform` names an interface after `to`"),
                        )?;
                        None
                    }
                }
            }
            _ => {
                diagnostics.error(
                    meter,
                    "not-an-interface",
                    span,
                    format_args!("`conform` names an interface after `to`"),
                )?;
                None
            }
        };
        let (interface, args) = match found {
            Some((interface, args)) => (Some(interface), args),
            None => (None, bootstrap::materialize::vector(meter)?),
        };
        let witnesses = self.interface_bounds(
            meter,
            scope,
            0,
            &def.generics,
            true,
            diagnostics,
            checks,
            check_capacity,
        )?;
        let mut implementations = bootstrap::materialize::vector(meter)?;
        if let Some(interface) = interface {
            let count = self.interface_info(interface).requirements.len();
            meter.grow(&mut implementations, &mut 0, count)?;
            for _ in 0..count {
                meter.work(1)?;
                implementations.push(None);
            }
        }
        bootstrap::materialize::record(meter, || {
            Ok(ConformanceUpdate {
                id,
                head,
                interface,
                args,
                witnesses,
                implementations,
            })
        })
    }

    /// Records `id` as its conformance's implementation of the requirement
    /// it is named for.
    pub(super) fn match_implementation(
        &self,
        meter: &Controlled<'_>,
        update: &mut ConformanceUpdate,
        id: FnId,
        def: &ast::FnDef,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Some(interface) = update.interface else {
            return Ok(());
        };
        let info = self.interface_info(interface);
        let mut found = None;
        for (index, requirement) in info.requirements.iter().enumerate() {
            meter.work(1)?;
            if meter.text_eq(&requirement.name, &def.name.text)? {
                found = Some(index);
                break;
            }
        }
        match found {
            None => diagnostics.error(
                meter,
                "unknown-requirement",
                def.name.span,
                format_args!(
                    "`{}` has no requirement `{}`: a `conform` block holds only the functions its interface requires, and a helper goes at the top level of the module",
                    info.name, def.name.text
                ),
            ),
            Some(index) if update.implementations[index].is_some() => diagnostics.error(
                meter,
                "duplicate-implementation",
                def.name.span,
                format_args!(
                    "`{}.{}` is already implemented in this conformance: a requirement has one implementation",
                    info.name, def.name.text
                ),
            ),
            Some(index) => {
                update.implementations[index] = Some(id);
                Ok(())
            }
        }
    }

    /// Reports each requirement a conformance's block supplies no function for.
    pub(super) fn report_missing_implementations(
        &self,
        meter: &Controlled<'_>,
        update: &ConformanceUpdate,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Some(interface) = update.interface else {
            return Ok(());
        };
        let info = self.interface_info(interface);
        let span = self.conformance_info(update.id).span;
        for (index, implementation) in update.implementations.iter().enumerate() {
            meter.work(1)?;
            if implementation.is_none() {
                diagnostics.error(
                    meter,
                    "missing-requirement",
                    span,
                    format_args!(
                        "this conformance supplies no `{}`, which `{}` requires: write it in the block with the requirement's signature, `Self` read as the conforming type",
                        info.requirements[index].name, info.name
                    ),
                )?;
            }
        }
        Ok(())
    }

    /// A world-owned copy of `values` followed by `then`, which it takes.
    pub(super) fn leading_witnesses(
        &self,
        meter: &Controlled<'_>,
        values: &[BoundWitness],
        then: Vec<BoundWitness>,
    ) -> Result<Vec<BoundWitness>, CompilerError> {
        let mut copied = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut copied, &mut 0, meter.add(values.len(), then.len())?)?;
        for value in values {
            meter.work(1)?;
            let mut args = bootstrap::materialize::vector(meter)?;
            meter.grow(&mut args, &mut 0, value.args.len())?;
            for arg in &value.args {
                args.push(copy_ty_for_world(arg, meter)?);
            }
            copied.push(bootstrap::materialize::record(meter, || {
                Ok(BoundWitness {
                    param: value.param,
                    interface: value.interface,
                    args,
                })
            })?);
        }
        meter.work(meter.add(then.len(), 1)?)?;
        copied.extend(then);
        Ok(copied)
    }
}

impl World {
    /// Checks each conformance a module declares: that the program owns its
    /// type or its interface, that no earlier conformance covers the same
    /// pair, and that every implementation has its requirement's signature.
    pub(crate) fn check_conformances_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.check_conformances_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn check_conformances_with<M: Policy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            for (index, info) in self.conformances.iter().enumerate() {
                meter.work(1)?;
                if info.module != module_id {
                    continue;
                }
                let (Some(head), Some(interface)) = (info.head, info.interface) else {
                    continue;
                };
                let id = ConformanceId(meter.index(index)?);
                if !info.derived
                    && Some(interface) == self.json_interface()
                    && Some(module_id) != self.json_module
                {
                    let (conforming, _) = self.pair_text(meter, info, head, interface)?;
                    meter.staged_diagnostic(
                        staged,
                        "derived-conformance",
                        info.span,
                        format_args!(
                            "`{conforming}` cannot be conformed to `Json` by hand: the compiler derives each type's one JSON encoding from its declaration, so convert to a type whose encoding is the one you need, such as `json.Value`"
                        ),
                    )?;
                    meter.work(1)?;
                    drop(conforming);
                    continue;
                }
                let owns_type = head
                    .owner(self)
                    .is_some_and(|module| self.declared_by_program(module));
                let owns_interface = self
                    .declared_by_program(self.interface_info(interface).module)
                    || (!owns_type && self.owns_an_argument(meter, &info.args)?);
                let first = self.first_overlap(meter, id)?;
                if !owns_type || !owns_interface || first.is_some() {
                    let (conforming, instance) = self.pair_text(meter, info, head, interface)?;
                    if !owns_type && !owns_interface {
                        meter.staged_diagnostic(
                            staged,
                            "foreign-conformance",
                            info.span,
                            format_args!(
                                "neither `{conforming}` nor `{instance}` is declared by this program, and neither is a type written directly as one of its arguments, so this conformance belongs with one of them: wrap the type in a struct this program declares and conform that"
                            ),
                        )?;
                    }
                    if let Some(first) = first {
                        let module = &self.module(self.conformance_info(first).module).name;
                        meter.staged_diagnostic(
                            staged,
                            "duplicate-conformance",
                            info.span,
                            format_args!(
                                "`{conforming}` already conforms to `{instance}` in module `{module}`: a type conforms to an interface in one place, so the answer is the same in every module"
                            ),
                        )?;
                    }
                    meter.work(2)?;
                    drop((conforming, instance));
                }
                let requirements = &self.interface_info(interface).requirements;
                for (requirement, implementation) in requirements.iter().zip(&info.implementations)
                {
                    meter.work(1)?;
                    let Some(implementation) = implementation else {
                        continue;
                    };
                    let function = self.fn_info(*implementation);
                    if let Some(mismatch) =
                        self.implementation_mismatch(meter, info, requirement, function)?
                    {
                        self.report_mismatch(
                            meter,
                            staged,
                            interface,
                            requirement,
                            function,
                            mismatch,
                        )?;
                    }
                }
            }
            meter.poll()
        })
    }

    /// Whether the program declares a nominal type written directly as one of
    /// the interface's arguments: such a type owns the conformance as the
    /// interface would. A type parameter, or a standard container holding a
    /// program's type, owns nothing.
    fn owns_an_argument<M: Producer>(&self, meter: &M, args: &[Ty]) -> Result<bool, M::Error> {
        for arg in args {
            meter.work(1)?;
            let owner = match arg {
                Ty::Struct(id, _) => self.struct_info(*id).module,
                Ty::Enum(id, _) => self.enum_info(*id).module,
                _ => continue,
            };
            if self.declared_by_program(owner) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The conforming type and the interface instance, as the conformance
    /// writes them.
    fn pair_text<M: Policy>(
        &self,
        meter: &M,
        info: &ConformanceInfo,
        head: Head,
        interface: InterfaceId,
    ) -> Result<(String, String), M::Error> {
        let names = WithParams {
            names: self,
            params: &info.generic_names,
        };
        let conforming = head.applied_to_params(meter, info.generics)?;
        let shown = meter.type_text(&conforming, &names)?;
        meter.work(1)?;
        drop(conforming);
        let mut instance =
            bootstrap::materialize::text(meter, &self.interface_info(interface).name)?;
        let mut capacity = instance.len() as u64;
        for (index, arg) in info.args.iter().enumerate() {
            meter.work(1)?;
            meter.append(
                &mut instance,
                &mut capacity,
                if index == 0 { "<" } else { ", " },
            )?;
            let arg = meter.type_text(arg, &names)?;
            meter.append(&mut instance, &mut capacity, &arg)?;
            meter.work(1)?;
            drop(arg);
        }
        if !info.args.is_empty() {
            meter.append(&mut instance, &mut capacity, ">")?;
        }
        Ok((shown, instance))
    }

    fn report_mismatch<M: Policy>(
        &self,
        meter: &M,
        staged: &mut M::DiagnosticStaging,
        interface: InterfaceId,
        requirement: &RequirementInfo,
        function: &FnInfo,
        mismatch: Mismatch,
    ) -> Result<(), M::Error> {
        let names = WithParams {
            names: self,
            params: &function.generic_names,
        };
        let owner = &self.interface_info(interface).name;
        let name = &requirement.name;
        let label = |index: usize| {
            function.params[index]
                .label
                .as_deref()
                .unwrap_or("the receiver")
        };
        let span = function.name_span;
        match mismatch {
            Mismatch::TypeParameters => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: an implementation declares no type parameters of its own, only its conformance's"
                ),
            ),
            Mismatch::Arity => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: it takes {} parameter{}, and the requirement takes {}",
                    function.params.len(),
                    if function.params.len() == 1 { "" } else { "s" },
                    requirement.params.len()
                ),
            ),
            Mismatch::Inout(index) => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `inout` in only one of them",
                    label(index)
                ),
            ),
            Mismatch::Read(index) => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `read` in only one of them",
                    label(index)
                ),
            ),
            Mismatch::Name(index) => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `{}` in the requirement, so a labelled call reads the same through a bound",
                    label(index),
                    requirement.params[index].label.as_deref().unwrap_or("unnamed")
                ),
            ),
            Mismatch::Default(index) => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: its parameter `{}` has a default, and a requirement's parameters have none",
                    label(index)
                ),
            ),
            Mismatch::Escapes(index) => meter.staged_diagnostic(
                staged,
                "requirement-mismatch",
                span,
                format_args!(
                    "`{name}` does not match `{owner}.{name}`: its parameter `{}` is a function the requirement lends for the call, and this stores, returns or captures it",
                    label(index)
                ),
            ),
            Mismatch::Type(index, expected) => {
                let wanted = meter.type_text(&expected, &names)?;
                let given = meter.type_text(&function.params[index].ty, &names)?;
                meter.staged_diagnostic(
                    staged,
                    "requirement-mismatch",
                    span,
                    format_args!(
                        "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `{given}`, and the requirement's, read for this conformance, is `{wanted}`",
                        label(index)
                    ),
                )?;
                meter.work(2)?;
                prepare_ty_drop(&expected, meter)?;
                drop((wanted, given, expected));
                Ok(())
            }
            Mismatch::Result(expected) => {
                let wanted = meter.type_text(&expected, &names)?;
                let given = meter.type_text(&function.ret, &names)?;
                meter.staged_diagnostic(
                    staged,
                    "requirement-mismatch",
                    span,
                    format_args!(
                        "`{name}` does not match `{owner}.{name}`: it returns `{given}`, and the requirement, read for this conformance, returns `{wanted}`"
                    ),
                )?;
                meter.work(2)?;
                prepare_ty_drop(&expected, meter)?;
                drop((wanted, given, expected));
                Ok(())
            }
        }
    }
}
