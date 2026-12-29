//! Interfaces and conformances as nominal facts
//! ([ADR-0133]).

mod lowering;

pub(super) use lowering::{ConformanceUpdate, InterfaceBounds, InterfaceUpdate};

use std::fmt;

use crate::check::effects::EffectSet;
use crate::check::infer::TableStorage;
use crate::check::traits::TraitSet;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::check::types::{ConformanceId, InterfaceId, Row, Ty, TypeNames, WithParams};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;
use wizir::ids::{EnumId, FnId, ModuleId, StructId};
use wizir::numeric::{FloatKind, IntKind};
use wizir::span::Span;

use super::materialize;
use super::overlap::overlaps_with;
use super::policy::{DeclarationPolicy, with_diagnostic_batch};
use super::{
    FnInfo, ParamSig, TypeDef, World, prepare_bounds_drop, prepare_texts_drop, prepare_ty_drop,
    prepare_ty_vector_drop,
};
use wizir::language::std_modules;

/// Its own type parameters are `Param(0..generics)`; inside a requirement `Self` is `Param(generics)`.
#[derive(Debug)]
pub struct InterfaceInfo {
    pub module: ModuleId,
    pub name: String,
    pub name_span: Span,
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub requirements: Vec<RequirementInfo>,
    pub public: bool,
    pub span: Span,
    /// The item of its module that declares it.
    pub item: u32,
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

/// A signature every conformance supplies a function for.
#[derive(Debug)]
pub struct RequirementInfo {
    pub name: String,
    pub name_span: Span,
    pub docs: String,
    pub params: Vec<ParamSig>,
    pub return_type: Ty,
    /// The ceiling every implementation's inferred authority stays under.
    pub declared_effects: EffectSet,
    pub uses_span: Option<Span>,
    pub effect_params: Vec<u32>,
    pub span: Span,
    /// Its place among the requirements its interface writes.
    pub position: u32,
}

impl RequirementInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        meter.work(1)?;
        for param in &self.params {
            param.prepare_drop(meter)?;
        }
        prepare_ty_drop(&self.return_type, meter)?;
        self.declared_effects.prepare_drop(meter)?;
        meter.work(1)?;
        meter.work(self.effect_params.len())
    }
}

/// The names a requirement's signature reads with: the interface's own parameters, then `Self`.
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

/// The type constructor a conformance is declared for, applied to its own parameters in order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Head {
    Int,
    Fixed(IntKind),
    Float,
    Raw(FloatKind),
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

impl Head {
    /// The head applied to `Param(0..count)`: the conforming type as its own conformance sees it.
    pub(super) fn applied_to_params<M: Producer>(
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
            Self::Raw(kind) => Ty::Raw(kind),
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

    fn of(ty: &Ty) -> Option<Self> {
        Some(match ty {
            Ty::Int => Self::Int,
            Ty::Fixed(kind) => Self::Fixed(*kind),
            Ty::Float => Self::Float,
            Ty::Raw(kind) => Self::Raw(*kind),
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

    /// The module that declared the type, or `None` for an intrinsic type.
    fn owner(self, world: &World) -> Option<ModuleId> {
        match self {
            Self::Struct(id) => Some(world.struct_info(id).module),
            Self::Enum(id) => Some(world.enum_info(id).module),
            _ => None,
        }
    }
}

/// `conform head<params> to interface<args>`.
#[derive(Debug)]
pub struct ConformanceInfo {
    pub module: ModuleId,
    /// The `conform` item's index among its module's items, which its functions name.
    pub item: u32,
    /// The header, from the conforming type to the interface.
    pub span: Span,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub witnesses: Vec<BoundWitness>,
    /// Absent when the written type cannot conform; the conformance then takes part in nothing.
    pub head: Option<Head>,
    pub interface: Option<InterfaceId>,
    pub args: Vec<Ty>,
    /// One function per requirement, in requirement order.
    pub implementations: Vec<Option<FnId>>,
    /// Written by the compiler: the JSON codec lowering derives for a type.
    pub derived: bool,
}

impl ConformanceInfo {
    /// The conforming type applied to the conformance's own parameters.
    pub fn conforming_type(&self) -> Option<Ty> {
        let head = self.head?;
        Some(ordinary(head.applied_to_params(&Ordinary, self.generics)))
    }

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

/// One interface bound on a type parameter, and one dictionary the generic receives.
#[derive(Clone, PartialEq, Debug)]
pub struct BoundWitness {
    pub param: u32,
    pub interface: InterfaceId,
    pub args: Vec<Ty>,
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

/// One step of how a type meets a bound, listed in preorder: a conformance, then the evidence for each of its own bounds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Evidence {
    /// The asking generic's own bound, by its index among its witnesses.
    Bound(u32),
    Conformance(ConformanceId),
}

#[derive(PartialEq, Eq, Debug)]
pub(in crate::check) enum Entailment {
    Holds(Vec<Evidence>),
    Missing,
    /// The type is not known yet, or already failed; nothing is reported.
    Unknown,
}

/// The bounds in force where a question is asked.
#[derive(Clone, Copy)]
pub(in crate::check) struct BoundScope<'traits> {
    pub(in crate::check) traits: &'traits [TraitSet],
    pub(in crate::check) interfaces: &'traits [BoundWitness],
}

/// Where an implementation's signature parts from its requirement's.
#[derive(PartialEq, Debug)]
enum Mismatch {
    TypeParameters,
    Arity,
    Inout(usize),
    Read(usize),
    Transfer(usize),
    Name(usize),
    Default(usize),
    /// The parameter's type the requirement expects here.
    Type(usize, Ty),
    Escapes(usize),
    /// The result the requirement expects here.
    Result(Ty),
}

impl World {
    pub(crate) fn exported_function(&self, id: FnId) -> bool {
        let function = self.fn_info(id);
        if function.public {
            return true;
        }
        let Some(conformance) = function.conformance.map(|id| self.conformance_info(id)) else {
            return false;
        };
        if conformance.derived {
            return false;
        }
        let (Some(interface), Some(head)) = (conformance.interface, conformance.head) else {
            return false;
        };
        self.interface_info(interface).public
            && match head {
                Head::Struct(id) => self.struct_info(id).public,
                Head::Enum(id) => self.enum_info(id).public,
                _ => true,
            }
    }

    pub fn interface_info(&self, id: InterfaceId) -> &InterfaceInfo {
        &self.interfaces[id.0 as usize]
    }

    pub fn conformance_info(&self, id: ConformanceId) -> &ConformanceInfo {
        &self.conformances[id.0 as usize]
    }

    /// Whether the program itself declared this module, rather than the standard library or the prelude.
    pub(in crate::check) fn declared_by_program(&self, module: ModuleId) -> bool {
        module.0 as usize >= std_modules() && !self.is_prelude(module)
    }

    /// Whether `module` is declared by the same package as `conforming`: a conformance belongs to the package that owns its type or interface ([ADR-0133]).
    pub(in crate::check) fn declared_by_package(
        &self,
        module: ModuleId,
        conforming: ModuleId,
    ) -> bool {
        let package_of = |id: ModuleId| {
            self.modules
                .get(id.0 as usize)
                .map_or("", |info| wizir::run_world::owner_of(&info.name))
        };
        self.declared_by_program(module) && package_of(module) == package_of(conforming)
    }

    /// Whether `ty` meets `interface<args>` where the bounds in `scope` hold.
    pub(in crate::check) fn entails_in(
        &self,
        budget: &dyn Budget,
        ty: &Ty,
        interface: InterfaceId,
        args: &[Ty],
        scope: BoundScope<'_>,
    ) -> Result<Entailment, CompilerError> {
        self.entails_with(&Controlled(budget), ty, interface, args, scope)
    }

    pub(super) fn entails_with<M: DeclarationPolicy>(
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
                    let mut found = None;
                    for (index, bound) in scope.interfaces.iter().enumerate() {
                        meter.work(1)?;
                        if bound.param == *param
                            && bound.interface == interface
                            && equal_tys(meter, &bound.args, &args)?
                        {
                            found = Some(Evidence::Bound(meter.index(index)?));
                            break;
                        }
                    }
                    if found.is_none() {
                        if unsettled(meter, None, &args)? {
                            unknown = true;
                        } else {
                            missing = true;
                        }
                    }
                    found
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
                            let subject = actual
                                .get(bound.param as usize)
                                .copied()
                                .expect("a bound names a conformance parameter");
                            let wanted = instantiate_tys(meter, &bound.args, &actual)?;
                            meter.grow(&mut pending, &mut pending_capacity, 1)?;
                            pending.push((subject, bound.interface, wanted));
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

    /// The prelude's error-conversion interface, which `try` converts through.
    pub fn converts_to(&self) -> Option<InterfaceId> {
        let prelude = self.prelude_module?;
        self.module(prelude).interfaces.get("ConvertsTo").copied()
    }

    /// A conformance other than `chosen` that also applies: a use that reaches two names both rather than picking one.
    pub(in crate::check) fn competing_conformance_in(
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

    /// The type arguments a call of a conformance's function takes for `ty`'s head.
    pub(in crate::check) fn head_arguments_in(
        budget: &dyn Budget,
        ty: &Ty,
    ) -> Result<Vec<Ty>, CompilerError> {
        let meter = Controlled(budget);
        let actual = arguments_of(&meter, ty)?;
        let copied = (|| -> Result<Vec<Ty>, CompilerError> {
            let mut copied = Vec::new();
            meter.grow(&mut copied, &mut 0, actual.len())?;
            for arg in &actual {
                copied.push((*arg).copy_with(&meter)?);
            }
            Ok(copied)
        })()?;
        meter.work(1)?;
        drop(actual);
        Ok(copied)
    }

    /// `Type` to `Interface<args>` in module `m`, as the conformance writes it.
    pub(in crate::check) fn conformance_text_in(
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

    /// The checks on each conformance a module declares: ownership, no earlier cover of the pair, and each implementation's signature.
    pub(in crate::check) fn check_conformances_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.check_conformances_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    /// The conformance of `ty`'s head to `interface<args>`, its bounds judged where it is declared so every module gets one answer.
    fn conformance_for<M: DeclarationPolicy>(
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

    /// The conforming type and the interface instance, as the conformance writes them.
    fn pair_text<M: DeclarationPolicy>(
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
        let mut instance = materialize::text(meter, &self.interface_info(interface).name)?;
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

    fn check_conformances_with<M: DeclarationPolicy>(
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
                    .is_some_and(|module| self.declared_by_package(module, module_id));
                let owns_interface = self
                    .declared_by_package(self.interface_info(interface).module, module_id)
                    || (!owns_type && self.owns_an_argument(meter, module_id, &info.args)?);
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
                        Self::implementation_mismatch(meter, info, requirement, function)?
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

    /// Whether the program declares a nominal type written directly as an interface argument: a type parameter or a container owns nothing.
    fn owns_an_argument<M: Producer>(
        &self,
        meter: &M,
        conforming: ModuleId,
        args: &[Ty],
    ) -> Result<bool, M::Error> {
        for arg in args {
            meter.work(1)?;
            let owner = match arg {
                Ty::Struct(id, _) => self.struct_info(*id).module,
                Ty::Enum(id, _) => self.enum_info(*id).module,
                _ => continue,
            };
            if self.declared_by_package(owner, conforming) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The conformance before `id` for the same type and interface pair: one in a module `id`'s imports from first, then module and source order.
    fn first_overlap<M: Producer>(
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

    /// Where `implementation` parts from `requirement`, read with `Self` as the head and the interface's parameters as its arguments.
    fn implementation_mismatch<M: Producer>(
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
                if wanted.transfer != given.transfer {
                    return Ok(Some(Mismatch::Transfer(index)));
                }
                if index > 0 && wanted.label != given.label {
                    return Ok(Some(Mismatch::Name(index)));
                }
                if given.default.is_some() {
                    return Ok(Some(Mismatch::Default(index)));
                }
                let expected = wanted.ty.instantiate_with(&substitution, meter)?;
                // A bare function parameter forwards whatever it is passed, so it accepts any row.
                let agrees = match (&expected, &given.ty) {
                    (
                        Ty::Fn(wanted_params, wanted_return_type, _),
                        Ty::Fn(given_params, given_return_type, Row::Forwarded),
                    ) if wanted_params.len() == given_params.len() => {
                        let mut agrees =
                            wanted_return_type.agrees_with(given_return_type, meter)?;
                        for (wanted, given) in wanted_params.iter().zip(given_params) {
                            agrees = agrees && wanted.agrees_with(given, meter)?;
                        }
                        agrees
                    }
                    _ => expected.agrees_with(&given.ty, meter)?,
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
            let expected = requirement
                .return_type
                .instantiate_with(&substitution, meter)?;
            if !expected.agrees_with(&implementation.return_type, meter)? {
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

    fn report_mismatch<M: DeclarationPolicy>(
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
        let mut report = |message: fmt::Arguments<'_>| {
            meter.staged_diagnostic(staged, "requirement-mismatch", span, message)
        };
        match mismatch {
            Mismatch::TypeParameters => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: an implementation declares no type parameters of its own, only its conformance's"
            )),
            Mismatch::Arity => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: it takes {} parameter{}, and the requirement takes {}",
                function.params.len(),
                if function.params.len() == 1 { "" } else { "s" },
                requirement.params.len()
            )),
            Mismatch::Inout(index) => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `inout` in only one of them",
                label(index)
            )),
            Mismatch::Read(index) => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `read` in only one of them",
                label(index)
            )),
            Mismatch::Transfer(index) => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `transfer fn` in only one of them",
                label(index)
            )),
            Mismatch::Name(index) => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `{}` in the requirement, so a labelled call reads the same through a bound",
                label(index),
                requirement.params[index]
                    .label
                    .as_deref()
                    .unwrap_or("unnamed")
            )),
            Mismatch::Default(index) => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: its parameter `{}` has a default, and a requirement's parameters have none",
                label(index)
            )),
            Mismatch::Escapes(index) => report(format_args!(
                "`{name}` does not match `{owner}.{name}`: its parameter `{}` is a function the requirement lends for the call, and this stores, returns or captures it",
                label(index)
            )),
            Mismatch::Type(index, expected) => {
                let wanted = meter.type_text(&expected, &names)?;
                let given = meter.type_text(&function.params[index].ty, &names)?;
                report(format_args!(
                    "`{name}` does not match `{owner}.{name}`: its parameter `{}` is `{given}`, and the requirement's, read for this conformance, is `{wanted}`",
                    label(index)
                ))?;
                meter.work(2)?;
                prepare_ty_drop(&expected, meter)?;
                drop((wanted, given, expected));
                Ok(())
            }
            Mismatch::Result(expected) => {
                let wanted = meter.type_text(&expected, &names)?;
                let given = meter.type_text(&function.return_type, &names)?;
                report(format_args!(
                    "`{name}` does not match `{owner}.{name}`: it returns `{given}`, and the requirement, read for this conformance, returns `{wanted}`"
                ))?;
                meter.work(2)?;
                prepare_ty_drop(&expected, meter)?;
                drop((wanted, given, expected));
                Ok(())
            }
        }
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
        copied.push(value.copy_with(meter)?);
    }
    Ok(copied)
}

fn equal_tys<M: Producer>(meter: &M, left: &[Ty], right: &[Ty]) -> Result<bool, M::Error> {
    meter.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        if !left.equal_with(right, meter)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether a type or arguments hold a part inference has not settled or that failed; `Never` is settled.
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

fn arguments_of<'ty, M: Producer>(meter: &M, ty: &'ty Ty) -> Result<Vec<&'ty Ty>, M::Error> {
    let mut values = materialize::vector(meter)?;
    let mut capacity = 0;
    for child in ty.children() {
        meter.work(1)?;
        meter.grow(&mut values, &mut capacity, 1)?;
        values.push(child);
    }
    Ok(values)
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
            owned.push((*arg).copy_with(meter)?);
        }
        owned
    };
    let mut instantiated = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        meter.grow(&mut instantiated, &mut capacity, 1)?;
        instantiated.push(value.instantiate_with(&substitution, meter)?);
    }
    prepare_ty_vector_drop(&substitution, meter)?;
    drop(substitution);
    Ok(instantiated)
}

/// The head's own parameters, then the interface arguments: the shape two conformances are compared by.
fn applied<M: Producer>(meter: &M, generics: u32, args: &[Ty]) -> Result<Ty, M::Error> {
    let mut parts = Vec::new();
    let mut capacity = 0;
    meter.grow(&mut parts, &mut capacity, 1)?;
    meter.nodes(1)?;
    parts.push(Ty::Tuple(params(meter, generics)?));
    for arg in args {
        meter.work(1)?;
        meter.grow(&mut parts, &mut capacity, 1)?;
        parts.push(arg.copy_with(meter)?);
    }
    meter.nodes(1)?;
    Ok(Ty::Tuple(parts))
}
