mod bootstrap;
mod conformances;
mod declarations;
mod derived;
mod effect_resources;
mod functions;
mod imports;
mod overlap;
mod policy;
mod receiver;
mod register;
mod resources;
mod storage;
#[cfg(test)]
mod tests;
mod type_lowering;

use crate::numeric::{Family, FloatKind, IntKind, IntOp, Target};
pub(crate) use conformances::{BoundScope, Entailment};
pub use conformances::{
    BoundWitness, ConformanceInfo, Evidence, Head, InterfaceInfo, RequirementInfo, RequirementNames,
};
use conformances::{ConformanceUpdate, InterfaceUpdate};
pub use declarations::key_of;
pub use functions::FunctionSet;
#[cfg(test)]
use overlap::overlaps;
use overlap::overlaps_with;
use policy::{Policy, with_diagnostic_batch};
pub(crate) use receiver::{UfcsCandidates, UfcsSelection};
use resources::ResourceShapes;
use storage::{MapStorage, ModuleStorage, WorldStorage};

use std::collections::{HashMap, HashSet};

use crate::ast;
use crate::check::infer::TableStorage;

use crate::check::effects::{self, EffectSet, Effects};
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire::{self, Transferred, TransferredVec};
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::check::types::*;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

pub(in crate::check) struct RejectedSignature {
    pub names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub witnesses: Vec<BoundWitness>,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

impl retire::Retirement for RejectedSignature {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.names as &dyn retire::Retirement,
                &self.bounds,
                &self.witnesses,
                &self.params,
                &self.ret,
            ],
        )
    }
}

#[derive(Clone, Copy)]
enum HashablePosition {
    MapKey,
    SetElement,
}

impl HashablePosition {
    fn diagnostic(
        self,
        budget: &dyn Budget,
        span: Span,
        shown: &str,
        blamed: &str,
        culprit: &Ty,
        missing: Trait,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        match self {
            Self::MapKey => match culprit {
                Ty::Param(_) => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "map-key-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a map key: `{blamed}` needs a `{}` bound",
                        missing.name()
                    ),
                ),
                Ty::Float => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "map-key-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a map key: `Float` is deliberately not hashable; \
                         choose an Int or String key"
                    ),
                ),
                _ => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "map-key-type",
                    span,
                    format_args!("`{shown}` cannot be a map key: `{blamed}` has no hash"),
                ),
            },
            Self::SetElement => match culprit {
                Ty::Param(_) => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "set-element-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a set element; `{blamed}` needs a `{}` bound",
                        missing.name()
                    ),
                ),
                Ty::Float => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "set-element-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a set element; `Float` is deliberately not \
                         hashable; choose an Int or String element"
                    ),
                ),
                _ => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "set-element-type",
                    span,
                    format_args!("`{shown}` cannot be a set element; `{blamed}` has no hash"),
                ),
            },
        }
    }
}

pub struct World {
    pub effects: Effects,
    pub modules: Vec<ModuleInfo>,
    pub structs: Vec<StructInfo>,
    pub enums: Vec<EnumInfo>,
    pub fns: Vec<FnInfo>,
    fn_sites: HashMap<(ModuleId, ast::ItemId), FnId>,
    pub consts: Vec<ConstInfo>,
    pub tests: Vec<TestInfo>,
    pub interfaces: Vec<InterfaceInfo>,
    pub conformances: Vec<ConformanceInfo>,
    pub builtins: Vec<BuiltinSig>,
    pub prelude_values: HashMap<String, ValueDef>,
    /// What the prelude module itself defines, beside the builtins in
    /// `prelude_values`. Two shelves because a `ValueDef` is either builtins or
    /// functions, and a name could one day be both: no name is today, so
    /// merging them would mean inventing a variant for a case that does not
    /// exist.
    pub prelude_fns: HashMap<String, FunctionSet>,
    /// The prelude's own module, which is part of every program and part of
    /// nobody's program: tools report on what was written, not on this.
    pub prelude_module: Option<ModuleId>,
    /// `std.json`, when the program imports it: standard source like the
    /// prelude, and the module `import std.json` names.
    pub json_module: Option<ModuleId>,
    pub range: StructId,
    pub caps: StructId,
    pub utf8_error: StructId,
    pub option: EnumId,
    pub result: EnumId,
    pub parse_error: EnumId,
    pub fs_error: EnumId,
    pub desc: EnumId,
    resource_shapes: ResourceShapes,
    trait_tables: traits::TableCache,
    storage: WorldStorage,
}

pub struct ModuleInfo {
    pub name: String,
    pub types: HashMap<String, TypeDef>,
    pub values: HashMap<String, ValueDef>,
    pub variants: HashMap<String, Vec<(EnumId, u32)>>,
    pub imports: HashMap<String, ModuleId>,
    /// Names an import whose path did not resolve would have bound: one mark
    /// per name, answering in the value and the type namespace alike and kept
    /// apart so nothing reading `imports` or `types` mistakes it for a
    /// binding ([ADR-0119]).
    pub marked_imports: HashSet<String>,
    /// Interfaces declared here or imported by name. An interface is not a
    /// type, so it never sits in `types`.
    pub interfaces: HashMap<String, InterfaceId>,
    storage: ModuleStorage,
}

impl std::fmt::Debug for World {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("World")
            .field("effects", &self.effects)
            .field("modules", &self.modules)
            .field("structs", &self.structs)
            .field("enums", &self.enums)
            .field("fns", &self.fns)
            .field("fn_sites", &self.fn_sites)
            .field("consts", &self.consts)
            .field("tests", &self.tests)
            .field("interfaces", &self.interfaces)
            .field("conformances", &self.conformances)
            .field("builtins", &self.builtins)
            .field("prelude_values", &self.prelude_values)
            .field("prelude_fns", &self.prelude_fns)
            .field("prelude_module", &self.prelude_module)
            .field("json_module", &self.json_module)
            .field("range", &self.range)
            .field("caps", &self.caps)
            .field("utf8_error", &self.utf8_error)
            .field("option", &self.option)
            .field("result", &self.result)
            .field("parse_error", &self.parse_error)
            .field("fs_error", &self.fs_error)
            .field("desc", &self.desc)
            .field("resource_shapes", &self.resource_shapes)
            .finish()
    }
}

impl std::fmt::Debug for ModuleInfo {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("ModuleInfo")
            .field("name", &self.name)
            .field("types", &self.types)
            .field("values", &self.values)
            .field("variants", &self.variants)
            .field("imports", &self.imports)
            .field("marked_imports", &self.marked_imports)
            .field("interfaces", &self.interfaces)
            .finish()
    }
}

impl World {
    pub(in crate::check) fn prepare_drop<M: Producer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        self.effects.prepare_drop(meter)?;
        meter.work(1)?;
        for module in &self.modules {
            module.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.structs {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.enums {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.fns {
            info.prepare_drop(meter)?;
        }
        self.storage.fn_sites.prepare_drop(meter, &self.fn_sites)?;
        meter.work(1)?;
        for info in &self.consts {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.tests {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.interfaces {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.conformances {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for signature in &self.builtins {
            signature.prepare_drop(meter)?;
        }
        self.storage
            .prelude_values
            .prepare_drop(meter, &self.prelude_values)?;
        self.storage
            .prelude_fns
            .prepare_drop(meter, &self.prelude_fns)?;
        self.resource_shapes.prepare_drop(meter)?;
        self.trait_tables.prepare_drop(meter)?;
        self.storage.prepare_drop(meter)?;
        Ok(())
    }
}

impl ModuleInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        self.storage.types.prepare_drop(meter, &self.types)?;
        self.storage.values.prepare_drop(meter, &self.values)?;
        self.storage.variants.prepare_drop(meter, &self.variants)?;
        self.storage.imports.prepare_drop(meter, &self.imports)?;
        self.storage
            .marked_imports
            .prepare_drop(meter, &self.marked_imports)?;
        self.storage
            .interfaces
            .prepare_drop(meter, &self.interfaces)?;
        self.storage.prepare_drop(meter)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeDef {
    Struct(StructId),
    Enum(EnumId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ValueDef {
    /// One name, one or more functions, resolved on the first argument's
    /// type ([ADR-0037](../../../../docs/decisions/0037-surface-forks.md) §2).
    Fns(FunctionSet),
    Const(ConstId),
    Builtins(Vec<BuiltinId>),
    Variant(EnumId, u32),
}

impl ValueDef {
    /// The function this name means, when it means exactly one.
    ///
    /// A name that carries several is resolved on its first argument, which
    /// only a call site can do: every other caller wants the sole one.
    pub fn sole_fn(&self) -> Option<FnId> {
        match self {
            ValueDef::Fns(set) if set.len() == 1 => Some(set[0]),
            _ => None,
        }
    }

    pub fn fns(&self) -> &[FnId] {
        match self {
            ValueDef::Fns(set) => set,
            _ => &[],
        }
    }
}

#[derive(Debug)]
pub struct StructInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    /// One entry per type parameter: the traits it is bounded by, closed under
    /// implication.
    pub bounds: Vec<TraitSet>,
    pub fields: Vec<(String, Ty)>,
    pub is_pub: bool,
    pub is_opaque: bool,
    /// Declared `resource`: linear, non-copyable, must be consumed
    /// ([crate::check::linear]).
    pub is_resource: bool,
    /// The `close` a resource is abandoned to when a path leaves without
    /// consuming it.
    pub close: Option<FnId>,
    pub span: Span,
}

#[derive(Debug)]
pub struct EnumInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub variants: Vec<(String, Vec<Ty>)>,
    /// Each variant's payload labels, in variant order; empty when no variant
    /// of the enum is labeled.
    pub labels: Vec<Vec<String>>,
    pub is_pub: bool,
    pub is_opaque: bool,
    pub span: Span,
}

impl EnumInfo {
    pub fn variant(&self, name: &str) -> Option<u32> {
        self.variants
            .iter()
            .position(|(v, _)| v == name)
            .map(|i| i as u32)
    }

    /// The labels of a labeled variant, or nothing for a positional one.
    pub fn variant_labels(&self, variant: u32) -> &[String] {
        self.labels.get(variant as usize).map_or(&[], Vec::as_slice)
    }
}

#[derive(Debug)]
pub struct FnInfo {
    pub module: ModuleId,
    pub site: ast::ItemId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    /// What the author called them, in order: the IR uses indices, and a
    /// diagnostic that says `T0` is one the author cannot read.
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    /// Its interface bounds in order, each a dictionary the function takes.
    /// An implementation's begin with its conformance's.
    pub witnesses: Vec<BoundWitness>,
    /// The conformance whose `conform` block declares it.
    pub conformance: Option<ConformanceId>,
    pub params: Vec<ParamSig>,
    pub ret: Ty,
    /// What the `uses` clause claims, resolved. A bare signature claims nothing.
    pub declared_effects: EffectSet,
    pub uses_span: Option<Span>,
    /// Where a machine-written `uses` clause is inserted or replaced from.
    pub sig_end: u32,
    /// Parameters of function type: bare `fn` in parameter position is
    /// effect-polymorphic, so whatever is passed carries its effects to us.
    pub effect_params: Vec<u32>,
    pub body: ast::ExprId,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct ParamSig {
    pub label: Option<String>,
    pub pattern: ast::PatId,
    pub inout: bool,
    pub read: bool,
    pub ty: Ty,
    pub default: Option<ast::ExprId>,
    pub span: Span,
    /// Whether a closure written here can outlive the call
    /// ([escape](super::escape)). Only a `fn`-typed parameter is ever asked.
    pub nonescaping: bool,
}

#[derive(Debug)]
pub struct ConstInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub annotation: Option<Ty>,
    pub value: ast::ExprId,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct TestInfo {
    pub module: ModuleId,
    pub name: String,
    pub body: ast::ExprId,
    pub span: Span,
}

#[derive(Debug)]
pub(crate) enum SignatureTypeCheck {
    MapKey {
        key: Ty,
        bounds: Vec<TraitSet>,
        names: Vec<String>,
        span: Span,
    },
    SetElement {
        element: Ty,
        bounds: Vec<TraitSet>,
        names: Vec<String>,
        span: Span,
    },
    Bound {
        arg: Ty,
        wanted: Trait,
        outer: Vec<TraitSet>,
        owner: String,
        span: Span,
    },
}

struct FunctionSignatureUpdate {
    id: FnId,
    witnesses: Vec<BoundWitness>,
    params: Vec<ParamSig>,
    ret: Ty,
    declared_effects: EffectSet,
    effect_params: Vec<u32>,
}

type EnumSignatureUpdate = (EnumId, Vec<(String, Vec<Ty>)>, Vec<Vec<String>>);
type BareVariantEntry = (String, EnumId, u32);
type BareVariantMap = HashMap<String, Vec<(EnumId, u32)>>;
type PreparedBareVariants = (BareVariantMap, MapStorage);

struct SignaturePlan {
    structs: Vec<(StructId, Vec<(String, Ty)>)>,
    enums: Vec<EnumSignatureUpdate>,
    interfaces: Vec<InterfaceUpdate>,
    conformances: Vec<ConformanceUpdate>,
    functions: Vec<FunctionSignatureUpdate>,
    consts: Vec<(ConstId, Option<Ty>)>,
    variants: BareVariantMap,
    variant_storage: MapStorage,
    checks: Vec<SignatureTypeCheck>,
}

enum TypeCheckMode<'a> {
    Immediate,
    Deferred {
        checks: &'a mut Vec<SignatureTypeCheck>,
        capacity: &'a mut u64,
    },
}

#[derive(Clone, Copy)]
struct TypeLoweringScope<'a> {
    module_id: ModuleId,
    module: &'a ast::Module,
    generics: &'a [String],
    bounds: &'a [TraitSet],
}

#[derive(Clone, Copy)]
struct TypeBoundScope<'a> {
    module_id: ModuleId,
    bounds: &'a [TraitSet],
}

#[derive(Clone, Copy)]
struct BoundRequirement<'a> {
    scope: TypeBoundScope<'a>,
    arg: &'a Ty,
    wanted: Trait,
    owner: &'a str,
    span: Span,
}

#[derive(Clone, Copy)]
struct HashableRequirement<'a> {
    from: ModuleId,
    ty: &'a Ty,
    bounds: &'a [TraitSet],
    names: &'a [String],
    span: Span,
    position: HashablePosition,
}

struct LoweredTypePath<'a> {
    segments: &'a [ast::Name],
    args: Vec<Ty>,
    span: Span,
}

struct TypeApplication {
    def: TypeDef,
    args: Vec<Ty>,
    span: Span,
}

trait TypeLoweringDiagnostics<M: Producer> {
    fn error(
        &mut self,
        meter: &M,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), M::Error>;

    fn require_bound(
        &mut self,
        meter: &M,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), M::Error>;

    fn require_hashable(
        &mut self,
        meter: &M,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), M::Error>;
}

impl<M: Producer> TypeLoweringDiagnostics<M> for Vec<Diagnostic> {
    fn error(
        &mut self,
        _meter: &M,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), M::Error> {
        self.push(Diagnostic::error(code, span, message.to_string()));
        Ok(())
    }

    fn require_bound(
        &mut self,
        _meter: &M,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), M::Error> {
        world.require_type_bound(requirement, self);
        Ok(())
    }

    fn require_hashable(
        &mut self,
        _meter: &M,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), M::Error> {
        match requirement.position {
            HashablePosition::MapKey => world.require_hashable_key(
                requirement.from,
                requirement.ty,
                requirement.bounds,
                requirement.names,
                requirement.span,
                self,
            ),
            HashablePosition::SetElement => world.require_hashable_set_element(
                requirement.from,
                requirement.ty,
                requirement.bounds,
                requirement.names,
                requirement.span,
                self,
            ),
        }
        Ok(())
    }
}

impl TypeLoweringDiagnostics<Controlled<'_>> for TransferredVec<Diagnostic> {
    fn error(
        &mut self,
        meter: &Controlled<'_>,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let diagnostic = retire::diagnostic(meter.0, Severity::Error, code, span, message)?;
        self.push(meter.0, diagnostic)
    }

    fn require_bound(
        &mut self,
        meter: &Controlled<'_>,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), CompilerError> {
        if let Some(diagnostic) = world.require_type_bound_in(meter.0, requirement)? {
            self.push(meter.0, diagnostic)?;
        }
        Ok(())
    }

    fn require_hashable(
        &mut self,
        meter: &Controlled<'_>,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), CompilerError> {
        if let Some(diagnostic) = world.require_hashable_in(meter.0, requirement)? {
            self.push(meter.0, diagnostic)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct BuiltinSig {
    pub name: &'static str,
    pub generics: u32,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub first_inout: bool,
    pub first_read: bool,
    pub kind: Builtin,
}

impl StructInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        meter.work(1)?;
        for (name, ty) in &self.fields {
            let _ = name;
            meter.work(2)?;
            prepare_ty_drop(ty, meter)?;
        }
        Ok(())
    }
}

impl EnumInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        meter.work(1)?;
        for (name, payload) in &self.variants {
            let _ = name;
            meter.work(3)?;
            for ty in payload {
                prepare_ty_drop(ty, meter)?;
            }
        }
        for labels in &self.labels {
            prepare_texts_drop(labels, meter)?;
        }
        Ok(())
    }
}

impl FnInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        meter.work(1)?;
        for witness in &self.witnesses {
            witness.prepare_drop(meter)?;
        }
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

impl ParamSig {
    /// How a signature spells this parameter's mode before its type.
    pub fn mode_prefix(&self) -> &'static str {
        mode_prefix(self.inout, self.read)
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        if self.label.is_some() {
            meter.work(1)?;
        }
        prepare_ty_drop(&self.ty, meter)
    }
}

impl ConstInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        if let Some(annotation) = &self.annotation {
            prepare_ty_drop(annotation, meter)?;
        }
        Ok(())
    }
}

impl TestInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)
    }
}

impl BuiltinSig {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        for ty in &self.params {
            prepare_ty_drop(ty, meter)?;
        }
        prepare_ty_drop(&self.ret, meter)
    }
}

fn prepare_texts_drop<M: Materializer>(values: &[String], meter: &M) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.work(values.len())
}

fn prepare_bounds_drop<M: Materializer>(values: &[TraitSet], meter: &M) -> Result<(), M::Error> {
    meter.work(1)?;
    for value in values {
        value.prepare_drop(meter)?;
    }
    Ok(())
}

fn prepare_ty_drop<M: Materializer>(ty: &Ty, meter: &M) -> Result<(), M::Error> {
    bootstrap::materialize::prepare_ty_drop(ty, meter)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverUse {
    Any,
    Read,
    Inout,
}

impl ReceiverUse {
    pub(crate) fn accepts(self, inout: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Read => !inout,
            Self::Inout => inout,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiverViability {
    Mismatch,
    MissingBound,
    Viable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverCandidateScope {
    Direct,
    Dot,
}

/// Interpreter dispatch tag: one per builtin implementation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Builtin {
    ListNew,
    MapNew,
    SetNew,
    DequeNew,
    Print,
    Panic,
    Sqrt,
    AbsInt,
    AbsFloat,
    MinInt,
    MinFloat,
    MaxInt,
    MaxFloat,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    /// `T(x)` and its `checked_` partner: a conversion into `to` from the
    /// argument's domain, which traps or answers `None` when `to` cannot hold
    /// the value ([ADR-0134]).
    Convert {
        to: Target,
        checked: bool,
    },
    /// One integer operation of an overflow family, at the argument's domain.
    Integer(Family, IntOp),
    /// The bits of a raw float, its inverse, and its IEEE total-order key.
    ToBits,
    FromBits,
    TotalKey,
    /// The set bits of an integer of any width, as an `Int`.
    CountOnes,
    CheckedAddFloat,
    CheckedSubFloat,
    CheckedMulFloat,
    CheckedDivFloat,
    CheckedRemFloat,
    CheckedSqrt,
    ListPush,
    ListPop,
    ListLen,
    ListContains,
    ListSwap,
    ListSort,
    ListGet,
    ListJoin,
    ListConcat,
    ListIndexOf,
    ListInsertionPoint,
    ListSorted,
    ListMin,
    ListMax,
    MapLen,
    MapContainsKey,
    MapRemove,
    MapKeys,
    MapValues,
    MapFirst,
    SetAdd,
    SetRemove,
    SetLen,
    SetContains,
    SetUnion,
    SetIntersect,
    SetDifference,
    DequePushFront,
    DequePushBack,
    DequePopFront,
    DequePopBack,
    DequeFront,
    DequeBack,
    DequeLen,
    HeapNew,
    HeapPush,
    HeapPop,
    HeapPeek,
    HeapLen,
    StrLen,
    StrByteCount,
    StrSlice,
    StrByteSlice,
    StrChars,
    StrLines,
    StrSplit,
    StrTrim,
    StrContains,
    StrStartsWith,
    StrEndsWith,
    StrReplace,
    StrToUpper,
    StrToLower,
    StrParseInt,
    StrParseFloat,
    BytesNew,
    BytesLen,
    BytesGet,
    BytesPush,
    BytesConcat,
    ListToBytes,
    /// A number encoded at an offset in one byte order ([ADR-0134]).
    BytesNumber(crate::bytes::Operation, Target, crate::bytes::Endian),
    StrEncodeUtf8,
    BytesDecodeUtf8,
    StrCodePoint,
    IntCharacter,
    StrRepeat,
    StrIsAsciiDigit,
    StrIsAsciiAlpha,
    StrIsAsciiAlphanumeric,
    StrIsAsciiSpace,
    OptUnwrap,
    OptUnwrapOr,
    OptIsSome,
    OptIsNone,
    ResUnwrap,
    ResUnwrapOr,
    ResIsOk,
    ResIsErr,
    FsReadText,
    FsWriteText,
    FsReadBytes,
    FsWriteBytes,
    FsExists,
    FsListDir,
    EnvArgs,
    EnvVar,
    IoReadLine,
    IoEprint,
    TimeNowMs,
    TimeSleepMs,
    RandomInt,
    RandomFloat,
    Exit,
    TaskJoin,
    ChanNew,
    ChanSend,
    ChanReceive,
    ChanClose,
}

pub fn mode_prefix(inout: bool, read: bool) -> &'static str {
    if inout {
        "inout "
    } else if read {
        "read "
    } else {
        ""
    }
}

/// The queries whose receiver may hold a resource read it in place.
pub(crate) fn builtin_first_read(kind: Builtin) -> bool {
    use Builtin::*;
    matches!(
        kind,
        ListLen
            | DequeLen
            | MapLen
            | MapContainsKey
            | MapKeys
            | OptIsSome
            | OptIsNone
            | ResIsOk
            | ResIsErr
    )
}

pub(crate) fn builtin_first_inout(kind: Builtin) -> bool {
    use Builtin::*;
    match kind {
        ListPush
        | ListPop
        | ListSwap
        | ListSort
        | MapRemove
        | SetAdd
        | SetRemove
        | DequePushFront
        | DequePushBack
        | DequePopFront
        | DequePopBack
        | HeapPush
        | HeapPop
        | BytesPush
        | BytesNumber(crate::bytes::Operation::Write | crate::bytes::Operation::Push, ..) => true,
        ListNew
        | MapNew
        | SetNew
        | DequeNew
        | Print
        | Panic
        | Sqrt
        | AbsInt
        | AbsFloat
        | MinInt
        | MinFloat
        | MaxInt
        | MaxFloat
        | BitAnd
        | BitOr
        | BitXor
        | BitNot
        | Shl
        | Shr
        | Convert { .. }
        | Integer(..)
        | ToBits
        | FromBits
        | TotalKey
        | CountOnes
        | CheckedAddFloat
        | CheckedSubFloat
        | CheckedMulFloat
        | CheckedDivFloat
        | CheckedRemFloat
        | CheckedSqrt
        | ListLen
        | ListContains
        | ListGet
        | ListJoin
        | ListConcat
        | ListIndexOf
        | ListInsertionPoint
        | ListSorted
        | ListMin
        | ListMax
        | MapLen
        | MapContainsKey
        | MapKeys
        | MapValues
        | MapFirst
        | SetLen
        | SetContains
        | SetUnion
        | SetIntersect
        | SetDifference
        | DequeFront
        | DequeBack
        | DequeLen
        | HeapNew
        | HeapPeek
        | HeapLen
        | StrLen
        | StrByteCount
        | StrSlice
        | StrByteSlice
        | StrChars
        | StrCodePoint
        | IntCharacter
        | StrRepeat
        | StrIsAsciiDigit
        | StrIsAsciiAlpha
        | StrIsAsciiAlphanumeric
        | StrIsAsciiSpace
        | StrLines
        | StrSplit
        | StrTrim
        | StrContains
        | StrStartsWith
        | StrEndsWith
        | StrReplace
        | StrToUpper
        | StrToLower
        | StrParseInt
        | StrParseFloat
        | BytesNew
        | BytesLen
        | BytesGet
        | BytesConcat
        | ListToBytes
        | BytesNumber(crate::bytes::Operation::Read, ..)
        | StrEncodeUtf8
        | BytesDecodeUtf8
        | OptUnwrap
        | OptUnwrapOr
        | OptIsSome
        | OptIsNone
        | ResUnwrap
        | ResUnwrapOr
        | ResIsOk
        | ResIsErr
        | FsReadText
        | FsWriteText
        | FsReadBytes
        | FsWriteBytes
        | FsExists
        | FsListDir
        | EnvArgs
        | EnvVar
        | IoReadLine
        | IoEprint
        | TimeNowMs
        | TimeSleepMs
        | RandomInt
        | RandomFloat
        | Exit
        | TaskJoin
        | ChanNew
        | ChanSend
        | ChanReceive
        | ChanClose => false,
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct BuiltinBehavior {
    pub state: bool,
    pub suspend: bool,
    pub nondeterministic: bool,
    pub terminate: bool,
    pub nonportable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeterminismRequirement {
    Allowed,
    OneDriverOwner,
    OneChannelSender,
    OneChannelReceiver,
    Forbidden,
}

#[derive(Clone, Copy)]
struct BuiltinMetadata {
    behavior: BuiltinBehavior,
    determinism: DeterminismRequirement,
    crosses_driver: bool,
    effects: &'static [&'static str],
    bounds: &'static [(u32, Trait)],
    cleanup_params: &'static [u32],
    normal_cleanup_params: &'static [u32],
}

fn builtin_metadata(kind: Builtin) -> BuiltinMetadata {
    use Builtin as B;
    use DeterminismRequirement as D;

    let pure = |bounds| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params: &[],
        normal_cleanup_params: &[],
    };
    let pure_cleanup = |bounds, cleanup_params| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: cleanup_params,
    };
    let pure_panic_cleanup = |bounds, cleanup_params| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: &[],
    };
    let driver = |effects, behavior, determinism| BuiltinMetadata {
        behavior,
        determinism,
        crosses_driver: true,
        effects,
        bounds: &[],
        cleanup_params: &[],
        normal_cleanup_params: &[],
    };
    let state = BuiltinBehavior {
        state: true,
        ..BuiltinBehavior::default()
    };
    let state_suspend = BuiltinBehavior {
        state: true,
        suspend: true,
        ..BuiltinBehavior::default()
    };
    let state_nonportable = BuiltinBehavior {
        state: true,
        nonportable: true,
        ..BuiltinBehavior::default()
    };

    match kind {
        B::Print => driver(&["io"], state, D::OneDriverOwner),
        B::FsReadText | B::FsReadBytes | B::FsExists | B::FsListDir => {
            driver(&["fs.read"], state_nonportable, D::OneDriverOwner)
        }
        B::FsWriteText | B::FsWriteBytes => {
            driver(&["fs.write"], state_nonportable, D::OneDriverOwner)
        }
        B::EnvArgs | B::EnvVar => driver(&["env"], state_nonportable, D::OneDriverOwner),
        B::IoReadLine => driver(&["io"], state_suspend, D::OneDriverOwner),
        B::IoEprint => driver(&["io"], state, D::OneDriverOwner),
        B::TimeNowMs => driver(&["time"], state, D::Forbidden),
        B::TimeSleepMs => driver(&["time"], state_suspend, D::Forbidden),
        B::RandomInt | B::RandomFloat => driver(
            &["random"],
            BuiltinBehavior {
                state: true,
                nondeterministic: true,
                ..BuiltinBehavior::default()
            },
            D::Forbidden,
        ),
        B::Exit => driver(
            &["proc"],
            BuiltinBehavior {
                terminate: true,
                ..BuiltinBehavior::default()
            },
            D::Forbidden,
        ),
        B::TaskJoin => BuiltinMetadata {
            behavior: BuiltinBehavior {
                suspend: true,
                ..BuiltinBehavior::default()
            },
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[0],
            normal_cleanup_params: &[0],
        },
        B::ChanNew => BuiltinMetadata {
            behavior: state,
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[(0, Trait::Transfer)],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanSend => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[0],
            normal_cleanup_params: &[0],
        },
        B::ChanReceive => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelReceiver,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[0],
            normal_cleanup_params: &[0],
        },
        B::ChanClose => BuiltinMetadata {
            behavior: state,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ListSort => pure(&[(0, Trait::Ord)]),
        B::HeapPeek => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::HeapNew | B::HeapPush | B::HeapPop => pure(&[(0, Trait::Ord)]),
        B::ListGet | B::DequeFront | B::DequeBack => pure(&[(0, Trait::Copy)]),
        B::ListMin | B::ListMax => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::ListSorted | B::ListInsertionPoint => pure(&[(0, Trait::Ord)]),
        B::ListContains | B::ListIndexOf => pure(&[(0, Trait::Eq)]),
        B::MapNew | B::MapRemove => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::MapLen | B::MapContainsKey | B::MapKeys => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::MapValues | B::MapFirst => pure(&[(0, Trait::Hash), (0, Trait::Copy), (1, Trait::Copy)]),
        B::SetNew
        | B::SetAdd
        | B::SetRemove
        | B::SetLen
        | B::SetContains
        | B::SetUnion
        | B::SetIntersect
        | B::SetDifference => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::ListNew
        | B::DequeNew
        | B::Panic
        | B::Sqrt
        | B::AbsInt
        | B::AbsFloat
        | B::MinInt
        | B::MinFloat
        | B::MaxInt
        | B::MaxFloat
        | B::BitAnd
        | B::BitOr
        | B::BitXor
        | B::BitNot
        | B::Shl
        | B::Shr
        | B::Convert { .. }
        | B::Integer(..)
        | B::ToBits
        | B::FromBits
        | B::TotalKey
        | B::CountOnes
        | B::CheckedAddFloat
        | B::CheckedSubFloat
        | B::CheckedMulFloat
        | B::CheckedDivFloat
        | B::CheckedRemFloat
        | B::CheckedSqrt
        | B::ListPush
        | B::ListPop
        | B::ListSwap
        | B::ListJoin
        | B::ListConcat
        | B::StrRepeat
        | B::StrIsAsciiDigit
        | B::StrIsAsciiAlpha
        | B::StrIsAsciiAlphanumeric
        | B::StrIsAsciiSpace
        | B::DequePushFront
        | B::DequePushBack
        | B::DequePopFront
        | B::DequePopBack
        | B::StrLen
        | B::StrByteCount
        | B::StrSlice
        | B::StrByteSlice
        | B::StrChars
        | B::StrLines
        | B::StrSplit
        | B::StrTrim
        | B::StrContains
        | B::StrStartsWith
        | B::StrEndsWith
        | B::StrReplace
        | B::StrToUpper
        | B::StrToLower
        | B::StrParseInt
        | B::StrParseFloat
        | B::StrCodePoint
        | B::IntCharacter
        | B::BytesNew
        | B::BytesLen
        | B::BytesGet
        | B::BytesPush
        | B::BytesConcat
        | B::ListToBytes
        | B::BytesNumber(..)
        | B::StrEncodeUtf8
        | B::BytesDecodeUtf8
        | B::OptUnwrap => pure(&[]),
        B::ListLen | B::DequeLen | B::OptIsSome | B::OptIsNone | B::ResIsOk | B::ResIsErr => {
            pure(&[])
        }
        B::HeapLen | B::OptUnwrapOr => pure_cleanup(&[], &[0]),
        B::ResUnwrap => pure_panic_cleanup(&[], &[1]),
        B::ResUnwrapOr => pure_cleanup(&[], &[0, 1]),
    }
}

pub fn builtin_behavior(kind: Builtin) -> BuiltinBehavior {
    builtin_metadata(kind).behavior
}

pub fn builtin_determinism(kind: Builtin) -> DeterminismRequirement {
    builtin_metadata(kind).determinism
}

pub fn builtin_crosses_driver(kind: Builtin) -> bool {
    builtin_metadata(kind).crosses_driver
}

/// The primitive effects a builtin performs. Standard modules own these names.
pub fn builtin_effects(kind: Builtin) -> &'static [&'static str] {
    builtin_metadata(kind).effects
}

pub fn builtin_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).cleanup_params
}

/// A call through a function value passes a `read` argument by value, so that
/// call cleans what the argument may hold.
pub fn builtin_value_cleanup_params(kind: Builtin) -> &'static [u32] {
    use Builtin as B;
    match kind {
        B::ListLen | B::DequeLen | B::OptIsSome | B::OptIsNone => &[0],
        B::MapLen | B::MapContainsKey | B::MapKeys => &[1],
        B::ResIsOk | B::ResIsErr => &[0, 1],
        _ => builtin_cleanup_params(kind),
    }
}

pub fn builtin_normal_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).normal_cleanup_params
}

/// Bounds a builtin's type parameters carry: `sort` needs an order, `contains`
/// needs equality. Everything else is what every type supports.
pub fn builtin_bounds(kind: Builtin) -> &'static [(u32, Trait)] {
    builtin_metadata(kind).bounds
}

/// Every effect the standard library declares, so that a program that imports
/// nothing still sees a complete effect forest.
pub const STD_EFFECTS: &[&str] = &["env", "fs.read", "fs.write", "io", "proc", "random", "time"];

/// `std`, then one entry per std module. User modules are numbered after these.
pub const STD_MODULES: usize = 6;

/// The compiler-owned enums, which lead `World::enums`. Program enums are
/// numbered after these.
pub const PRELUDE_ENUMS: usize = 5;

pub const RESERVED_TYPE_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "Int128",
    "Uint8",
    "Uint16",
    "Uint32",
    "Uint64",
    "Uint128",
    "Byte",
    "Float32",
    "Float64",
    "Bool",
    "String",
    "Bytes",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Utf8Error",
    "Desc",
    "Task",
    "Channel",
    "Range",
    "Caps",
    "Never",
];

pub const PRELUDE_TYPE_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "Int128",
    "Uint8",
    "Uint16",
    "Uint32",
    "Uint64",
    "Uint128",
    "Byte",
    "Float32",
    "Float64",
    "Bool",
    "String",
    "Bytes",
    "Range",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Utf8Error",
    "Desc",
    "Task",
    "Channel",
    "Caps",
];

impl TypeNames for World {
    fn struct_name(&self, id: StructId) -> &str {
        &self.structs[id.0 as usize].name
    }

    fn enum_name(&self, id: EnumId) -> &str {
        &self.enums[id.0 as usize].name
    }

    fn effect_path(&self, id: effects::EffectId) -> &str {
        self.effects.path(id)
    }
}

impl TypeNames for std::sync::Arc<World> {
    fn struct_name(&self, id: StructId) -> &str {
        self.as_ref().struct_name(id)
    }

    fn enum_name(&self, id: EnumId) -> &str {
        self.as_ref().enum_name(id)
    }

    fn effect_path(&self, id: effects::EffectId) -> &str {
        self.as_ref().effect_path(id)
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// Whether a call's parameter is `read`: the caller keeps the argument.
    pub fn param_is_read(&self, target: &crate::check::CallTarget, param: usize) -> bool {
        use crate::check::CallTarget as T;
        match target {
            T::Fn(id) => self.fn_info(*id).params.get(param).is_some_and(|p| p.read),
            T::Builtin(id) => param == 0 && self.builtin(*id).first_read,
            T::Requirement {
                interface,
                requirement,
                ..
            } => self.interface_info(*interface).requirements[*requirement as usize]
                .params
                .get(param)
                .is_some_and(|p| p.read),
            T::StructCtor(_) | T::StructUpdate(_) | T::Variant(..) | T::Value => false,
        }
    }

    /// Whether this type is a resource: linear, non-copyable, must be
    /// consumed ([crate::check::linear]).
    pub fn is_resource(&self, ty: &Ty) -> bool {
        self.resource_of(ty).is_some()
    }

    /// The resource this type *is*, if it is one.
    pub fn resource_of(&self, ty: &Ty) -> Option<StructId> {
        match ty {
            Ty::Struct(id, _) if self.struct_info(*id).is_resource => Some(*id),
            _ => None,
        }
    }

    /// Whether `id` is a resource's own `close`, which retires its argument.
    pub(crate) fn is_own_close(&self, id: FnId) -> bool {
        self.fn_info(id).params.first().is_some_and(|param| {
            !param.inout
                && !param.read
                && self
                    .resource_of(&param.ty)
                    .is_some_and(|owner| self.struct_info(owner).close == Some(id))
        })
    }

    pub fn is_linear(&self, from: ModuleId, ty: &Ty, bounds: &[TraitSet]) -> bool {
        !traits::holds_from_ordinary(self, from, ty, Trait::Copy, bounds)
    }

    pub(crate) fn trait_table_entries(&self) -> usize {
        self.trait_tables.entries()
    }

    pub(in crate::check) fn trait_tables(&self) -> &traits::TableCache {
        &self.trait_tables
    }

    pub(crate) fn is_linear_in(
        &self,
        budget: &dyn Budget,
        from: ModuleId,
        ty: &Ty,
        bounds: &[TraitSet],
    ) -> Result<bool, CompilerError> {
        Ok(!traits::holds_from_in(
            budget,
            self,
            from,
            ty,
            Trait::Copy,
            bounds,
        )?)
    }

    pub fn struct_info(&self, id: StructId) -> &StructInfo {
        &self.structs[id.0 as usize]
    }

    pub fn enum_info(&self, id: EnumId) -> &EnumInfo {
        &self.enums[id.0 as usize]
    }

    pub fn struct_value_type(&self, id: StructId, args: &[Ty]) -> Ty {
        let info = self.struct_info(id);
        let fields = info
            .fields
            .iter()
            .map(|(_, ty)| ty.instantiate(args))
            .collect();
        Ty::Fn(fields, Box::new(Ty::Struct(id, args.to_vec())), Row::free())
    }

    pub fn variant_value_type(&self, id: EnumId, variant: u32, args: &[Ty]) -> Ty {
        let info = self.enum_info(id);
        let result = Ty::Enum(id, args.to_vec());
        let payload: Vec<_> = info.variants[variant as usize]
            .1
            .iter()
            .map(|ty| ty.instantiate(args))
            .collect();
        if payload.is_empty() {
            result
        } else {
            Ty::Fn(payload, Box::new(result), Row::free())
        }
    }

    pub fn fn_info(&self, id: FnId) -> &FnInfo {
        &self.fns[id.0 as usize]
    }

    pub fn fn_id(&self, module: ModuleId, site: ast::ItemId) -> FnId {
        self.fn_sites[&(module, site)]
    }

    pub fn const_info(&self, id: ConstId) -> &ConstInfo {
        &self.consts[id.0 as usize]
    }

    pub fn builtin(&self, id: BuiltinId) -> &BuiltinSig {
        &self.builtins[id.0 as usize]
    }

    pub fn module(&self, id: ModuleId) -> &ModuleInfo {
        &self.modules[id.0 as usize]
    }

    /// Searches only the compiler-owned block: this answers on every
    /// `Name.member`. `fs.Error` is in that block but belongs to `fs`.
    pub fn prelude_enum(&self, name: &str) -> Option<EnumId> {
        self.enums[..PRELUDE_ENUMS]
            .iter()
            .position(|info| info.module == ModuleId(0) && info.name == name)
            .map(|index| EnumId(index as u32))
    }

    /// The compiler-owned structs a type name means in every module.
    pub fn prelude_struct(&self, name: &str) -> Option<StructId> {
        match name {
            "Range" => Some(self.range),
            "Caps" => Some(self.caps),
            "Utf8Error" => Some(self.utf8_error),
            _ => None,
        }
    }

    pub fn field_type_qualifier(&self, module: ModuleId, name: &str) -> Option<TypeDef> {
        let module = self.module(module);
        if let Some(def) = module.types.get(name) {
            return Some(*def);
        }
        if module.values.contains_key(name) || module.imports.contains_key(name) {
            return None;
        }
        self.prelude_enum(name).map(TypeDef::Enum)
    }

    pub fn field_type_qualifier_for_member(
        &self,
        module: ModuleId,
        type_name: &str,
        member: &str,
    ) -> Option<TypeDef> {
        let def = self.field_type_qualifier(module, type_name)?;
        let TypeDef::Enum(id) = def else {
            return None;
        };
        if self.enum_info(id).variant(member).is_some() {
            return Some(def);
        }
        self.bare_variants(module, type_name)
            .is_empty()
            .then_some(def)
    }

    pub fn builtin_param_bounds(&self, id: BuiltinId) -> Vec<TraitSet> {
        let sig = self.builtin(id);
        let mut out = vec![TraitSet::new(); sig.generics as usize];
        for &(index, wanted) in builtin_bounds(sig.kind) {
            if let Some(slot) = out.get_mut(index as usize) {
                slot.extend(traits::close([wanted]));
            }
        }
        out
    }

    pub fn bare_variants(&self, module: ModuleId, name: &str) -> Vec<(EnumId, u32)> {
        let mut found = self.modules[module.0 as usize]
            .variants
            .get(name)
            .cloned()
            .unwrap_or_default();
        // An enum imported by name is in scope the way a local one is
        // ([ADR-0093]); its own module's variants are already above.
        for def in self.modules[module.0 as usize].types.values() {
            let TypeDef::Enum(id) = def else { continue };
            let info = self.enum_info(*id);
            if info.module == module || info.is_opaque {
                continue;
            }
            if let Some(index) = info.variants.iter().position(|(n, _)| n == name) {
                found.push((*id, index as u32));
            }
        }
        if let Some(ValueDef::Variant(enm, variant)) = self.prelude_values.get(name) {
            let info = self.enum_info(*enm);
            if !info.is_opaque || info.module == module {
                found.push((*enm, *variant));
            }
        }
        found.sort_by(|(left_enum, left_variant), (right_enum, right_variant)| {
            self.enum_info(*left_enum)
                .name
                .cmp(&self.enum_info(*right_enum).name)
                .then_with(|| left_variant.cmp(right_variant))
        });
        found.dedup();
        found
    }

    pub fn option_of(&self, ty: Ty) -> Ty {
        Ty::Enum(self.option, vec![ty])
    }

    pub fn result_of(&self, ok: Ty, err: Ty) -> Ty {
        Ty::Enum(self.result, vec![ok, err])
    }

    /// Lowers signatures (pass 3): field types, variant payloads, fn params and returns.
    /// Every resource needs a `close(r: T)` in the module that declares it:
    /// it is what a `return`, a failing `try`, or a `break` abandons the value
    /// to, and there is no sensible default for a thing the world holds once.
    ///
    /// One name is one function per module, so `close` also means one resource
    /// per module. That is a real restriction, and the diagnostic says so
    /// rather than suggesting a definition the language would reject.
    pub fn resolve_resource_cleanups(&mut self, diagnostics: &mut [Vec<Diagnostic>]) {
        for (slot, diagnostics) in diagnostics.iter_mut().enumerate() {
            let module_id = ModuleId((slot + STD_MODULES) as u32);
            ordinary(self.resolve_resource_cleanups_with(&Ordinary, module_id, diagnostics, &()));
        }
    }

    pub(crate) fn resolve_resource_cleanups_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.resolve_resource_cleanups_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn resolve_resource_cleanups_with<M: Policy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let assignments = with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            let mut assignments = bootstrap::materialize::vector(meter)?;
            let mut assignment_capacity = 0;
            for (index, info) in self.structs.iter().enumerate() {
                meter.work(1)?;
                if !info.is_resource || info.module != module_id {
                    continue;
                }
                let id = StructId(index as u32);
                meter.work(6)?;
                let candidates = self
                    .module(module_id)
                    .values
                    .get("close")
                    .map(|def| def.fns())
                    .unwrap_or_default();
                let mut named = None;
                for &fn_id in candidates {
                    meter.work(1)?;
                    let close = self.fn_info(fn_id);
                    if close.params.len() == 1
                        && !close.params[0].inout
                        && !close.params[0].read
                        && matches!(close.params[0].ty, Ty::Struct(got, _) if got == id)
                    {
                        named = Some(fn_id);
                        break;
                    }
                }
                let assignment = bootstrap::materialize::record(meter, || Ok((index, named)))?;
                meter.grow(&mut assignments, &mut assignment_capacity, 1)?;
                assignments.push(assignment);
                if let Some(close) = named {
                    if !self.fn_info(close).witnesses.is_empty() {
                        meter.staged_diagnostic(
                            staged,
                            "bounded-close",
                            self.fn_info(close).span,
                            format_args!(
                                "this `close` for `{}` has an interface bound, and cleanup runs it where no call chooses a conformance: a resource's `close` takes no interface bound",
                                info.name
                            ),
                        )?;
                    }
                    if info.is_pub && !self.fn_info(close).is_pub {
                        meter.staged_diagnostic_with_fixit(
                            staged,
                            "resource-close-private",
                            self.fn_info(close).span,
                            format_args!("`{}` is `pub`, so its `close` has to be too", info.name),
                            format_args!(
                                "another module can hold this resource, and needs a way to end it"
                            ),
                            Applicability::MaybeIncorrect,
                        )?;
                    }
                    continue;
                }
                if candidates.is_empty() {
                    meter.staged_diagnostic_with_fixit(
                        staged,
                        "resource-without-close",
                        info.span,
                        format_args!(
                            "`{}` is a resource, so this module needs a `close`",
                            info.name
                        ),
                        format_args!(
                            "write `fn close(r: {})`: a `return` or a failing `try` abandons the value to it",
                            info.name
                        ),
                        Applicability::MaybeIncorrect,
                    )?;
                } else {
                    meter.staged_diagnostic_with_fixit(
                        staged,
                        "resource-without-close",
                        info.span,
                        format_args!("no `close` in this module takes a `{}`", info.name),
                        format_args!(
                            "write `fn close(r: {})`: one parameter, by value; a name carries one `close` per resource",
                            info.name
                        ),
                        Applicability::MaybeIncorrect,
                    )?;
                }
            }
            meter.poll()?;
            Ok(assignments)
        })?;
        for (index, close) in assignments {
            self.structs[index].close = close;
        }
        Ok(())
    }

    /// An ordinary opaque type publicly promises `Copy` without exposing its
    /// representation. Make that promise true where the representation is
    /// known instead of letting opacity hide a linear component.
    pub fn validate_opaque_copy_contracts(&self, diagnostics: &mut [Vec<Diagnostic>]) {
        for (slot, diagnostics) in diagnostics.iter_mut().enumerate() {
            let module_id = ModuleId((slot + STD_MODULES) as u32);
            ordinary(self.validate_opaque_copy_contracts_with(
                &Ordinary,
                module_id,
                diagnostics,
                &(),
            ));
        }
    }

    pub(crate) fn validate_opaque_copy_contracts_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.validate_opaque_copy_contracts_with(
            &Controlled(budget),
            module_id,
            diagnostics,
            storage,
        )
    }

    fn validate_opaque_copy_contracts_with<M: Policy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            for (index, info) in self.structs.iter().enumerate() {
                meter.work(1)?;
                if info.module != module_id || !info.is_pub || !info.is_opaque || info.is_resource {
                    continue;
                }
                let ty =
                    generic_nominal_type(meter, info.generics, StructId(index as u32), Ty::Struct)?;
                let holds = meter.holds_trait(self, module_id, &ty, Trait::Copy, &info.bounds)?;
                if !holds {
                    meter.staged_diagnostic_with_fixit(
                        staged,
                        "opaque-copy-contract",
                        info.name_span,
                        format_args!(
                            "ordinary opaque type `{}` promises `Copy`, but its hidden representation is not copyable",
                            info.name
                        ),
                        format_args!(
                            "represent linear state with an `opaque resource` and public operations"
                        ),
                        Applicability::MaybeIncorrect,
                    )?;
                }
            }
            for (index, info) in self.enums.iter().enumerate() {
                meter.work(1)?;
                if info.module != module_id || !info.is_pub || !info.is_opaque {
                    continue;
                }
                let ty =
                    generic_nominal_type(meter, info.generics, EnumId(index as u32), Ty::Enum)?;
                let holds = meter.holds_trait(self, module_id, &ty, Trait::Copy, &info.bounds)?;
                if !holds {
                    meter.staged_diagnostic_with_fixit(
                        staged,
                        "opaque-copy-contract",
                        info.name_span,
                        format_args!(
                            "ordinary opaque type `{}` promises `Copy`, but its hidden representation is not copyable",
                            info.name
                        ),
                        format_args!(
                            "represent linear state with an `opaque resource` and public operations"
                        ),
                        Applicability::MaybeIncorrect,
                    )?;
                }
            }
            meter.poll()
        })
    }

    /// A `pub` item may not name a private type in its signature.
    pub fn check_public_signatures(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        ordinary(self.check_public_signatures_with(&Ordinary, module_id, diagnostics, &()));
    }

    pub(crate) fn check_public_signatures_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.check_public_signatures_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn check_public_signatures_with<M: Policy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let module = self.module(module_id);
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            for def in module.values.values() {
                meter.work(1)?;
                match def {
                    ValueDef::Fns(ids) => {
                        for &id in ids {
                            meter.work(1)?;
                            let info = self.fn_info(id);
                            if !info.is_pub {
                                continue;
                            }
                            let what = public_surface_text(
                                meter,
                                "the signature of `pub fn ",
                                &info.name,
                            )?;
                            for param in &info.params {
                                meter.work(1)?;
                                self.report_private_types_with(
                                    meter, staged, module_id, &param.ty, param.span, &what,
                                )?;
                            }
                            self.report_private_types_with(
                                meter, staged, module_id, &info.ret, info.span, &what,
                            )?;
                        }
                    }
                    ValueDef::Const(id) => {
                        let info = self.const_info(*id);
                        if let (true, Some(ty)) = (info.is_pub, info.annotation.as_ref()) {
                            let what =
                                public_surface_text(meter, "the type of `pub let ", &info.name)?;
                            self.report_private_types_with(
                                meter, staged, module_id, ty, info.span, &what,
                            )?;
                        }
                    }
                    _ => {}
                }
            }
            for id in module.interfaces.values() {
                meter.work(1)?;
                let info = self.interface_info(*id);
                if info.module != module_id || !info.is_pub {
                    continue;
                }
                let what =
                    public_surface_text(meter, "the requirements of `pub interface ", &info.name)?;
                for requirement in &info.requirements {
                    meter.work(1)?;
                    for param in &requirement.params {
                        meter.work(1)?;
                        self.report_private_types_with(
                            meter, staged, module_id, &param.ty, param.span, &what,
                        )?;
                    }
                    self.report_private_types_with(
                        meter,
                        staged,
                        module_id,
                        &requirement.ret,
                        requirement.span,
                        &what,
                    )?;
                }
            }
            for def in module.types.values() {
                meter.work(1)?;
                match *def {
                    TypeDef::Struct(id) => {
                        let info = self.struct_info(id);
                        if !info.is_pub || info.is_opaque {
                            continue;
                        }
                        let what =
                            public_surface_text(meter, "the fields of `pub struct ", &info.name)?;
                        for (_, ty) in &info.fields {
                            meter.work(1)?;
                            self.report_private_types_with(
                                meter, staged, module_id, ty, info.span, &what,
                            )?;
                        }
                    }
                    TypeDef::Enum(id) => {
                        let info = self.enum_info(id);
                        if !info.is_pub || info.is_opaque {
                            continue;
                        }
                        let what =
                            public_surface_text(meter, "the payloads of `pub enum ", &info.name)?;
                        for (_, payload) in &info.variants {
                            meter.work(1)?;
                            for ty in payload {
                                meter.work(1)?;
                                self.report_private_types_with(
                                    meter, staged, module_id, ty, info.span, &what,
                                )?;
                            }
                        }
                    }
                }
            }
            meter.poll()
        })
    }

    #[cfg(test)]
    fn private_types_in(&self, module_id: ModuleId, ty: &Ty, out: &mut Vec<String>) {
        out.extend(ordinary(
            self.private_types_in_with(&Ordinary, module_id, ty),
        ));
    }

    fn report_private_types_with<M: Policy>(
        &self,
        meter: &M,
        diagnostics: &mut M::DiagnosticStaging,
        module_id: ModuleId,
        ty: &Ty,
        span: Span,
        what: &str,
    ) -> Result<(), M::Error> {
        for name in self.private_types_in_with(meter, module_id, ty)? {
            meter.staged_diagnostic(
                diagnostics,
                "private-in-public",
                span,
                format_args!(
                    "`{name}` is private to this module, so it cannot appear in {what}: \
                     mark `{name}` `pub`, or keep this out of the module's surface"
                ),
            )?;
        }
        Ok(())
    }

    fn private_types_in_with<M: Producer>(
        &self,
        meter: &M,
        module_id: ModuleId,
        ty: &Ty,
    ) -> Result<Vec<String>, M::Error> {
        let mut out: Vec<String> = bootstrap::materialize::vector(meter)?;
        let mut out_capacity = 0;
        let mut pending = bootstrap::materialize::vector(meter)?;
        let mut pending_capacity = 0;
        meter.grow(&mut pending, &mut pending_capacity, 1)?;
        pending.push(ty);
        while !pending.is_empty() {
            meter.work(1)?;
            meter.poll()?;
            let ty = pending.pop().expect("a pending public signature type");
            let info = match ty {
                Ty::Struct(id, _) => {
                    let info = self.struct_info(*id);
                    Some((info.module, info.is_pub, &info.name))
                }
                Ty::Enum(id, _) => {
                    let info = self.enum_info(*id);
                    Some((info.module, info.is_pub, &info.name))
                }
                _ => None,
            };
            if let Some((module, is_pub, name)) = info
                && module == module_id
                && !is_pub
            {
                let mut present = false;
                for found in &out {
                    if meter.text_eq(found, name)? {
                        present = true;
                        break;
                    }
                }
                if !present {
                    let name = bootstrap::materialize::text_record(meter, name)?;
                    meter.grow(&mut out, &mut out_capacity, 1)?;
                    out.push(name);
                }
            }
            for child in ty.children().rev() {
                meter.work(1)?;
                meter.grow(&mut pending, &mut pending_capacity, 1)?;
                pending.push(child);
            }
        }
        meter.poll()?;
        Ok(out)
    }

    pub fn check_overloads(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        ordinary(self.check_overloads_with(&Ordinary, module_id, diagnostics, &()));
    }

    pub(crate) fn check_overloads_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.check_overloads_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn check_overloads_with<M: Policy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            for def in self.module(module_id).values.values() {
                meter.work(1)?;
                let set = def.fns();
                if set.len() < 2 {
                    continue;
                }
                for (at, later) in set.iter().enumerate().skip(1) {
                    meter.work(1)?;
                    for earlier in &set[..at] {
                        meter.work(1)?;
                        let (a, b) = (&self.fns[earlier.0 as usize], &self.fns[later.0 as usize]);
                        // Two functions one block names alike are reported as a
                        // duplicate implementation of their requirement.
                        if a.conformance.is_some() && a.conformance == b.conformance {
                            continue;
                        }
                        let clash = match (a.params.first(), b.params.first()) {
                            (Some(x), Some(y)) => overlaps_with(meter, &x.ty, &y.ty)?,
                            _ => true,
                        };
                        if !clash {
                            continue;
                        }
                        let why = if a.params.is_empty() || b.params.is_empty() {
                            joined_text(
                                meter,
                                &[
                                    "`",
                                    &b.name,
                                    "` is already defined, and takes no parameters",
                                ],
                            )?
                        } else {
                            joined_text(
                                meter,
                                &[
                                    "`",
                                    &b.name,
                                    "` already takes a first parameter this one could also match",
                                ],
                            )?
                        };
                        let other = match (a.params.first(), b.params.first()) {
                            (Some(x), Some(y)) => {
                                let mine = meter.type_text(
                                    &x.ty,
                                    &crate::check::types::WithParams {
                                        names: self,
                                        params: &a.generic_names,
                                    },
                                )?;
                                let theirs = meter.type_text(
                                    &y.ty,
                                    &crate::check::types::WithParams {
                                        names: self,
                                        params: &b.generic_names,
                                    },
                                )?;
                                if meter.text_eq(&mine, &theirs)? {
                                    joined_text(meter, &["this one takes ", &mine, " too"])?
                                } else {
                                    joined_text(
                                        meter,
                                        &[
                                            "this one takes ",
                                            &mine,
                                            ", which ",
                                            &theirs,
                                            " also matches",
                                        ],
                                    )?
                                }
                            }
                            _ => bootstrap::materialize::text(
                                meter,
                                "this one: a name carries several functions only when a first parameter tells them apart",
                            )?,
                        };
                        meter.staged_diagnostic_with_fixit_and_label(
                            staged,
                            "duplicate-name",
                            b.name_span,
                            format_args!("{why}"),
                            format_args!(
                                "two functions share a name only when no single argument fits both"
                            ),
                            Applicability::MaybeIncorrect,
                            a.name_span,
                            format_args!("{other}"),
                        )?;
                    }
                }
            }
            meter.poll()
        })
    }

    /// Publishes the prelude module's public functions, so they are in scope
    /// everywhere without an import: the same standing as `Some` or `print`.
    /// The row a set of effects gives a function type: its canonical form.
    pub(crate) fn declared_row_in(
        &self,
        budget: &dyn Budget,
        effects: &EffectSet,
    ) -> Result<EffectRow, CompilerError> {
        let canonical = self.effects.canonical_in(budget, effects)?;
        budget.work(canonical.iter().len() as u64)?;
        budget.nodes(1)?;
        let ids: Vec<effects::EffectId> = canonical.iter().collect();
        let row = EffectRow::of(&ids);
        canonical.retire_in(budget)?;
        Ok(row)
    }

    /// Whether a row admits `effect`: some member of it covers the effect.
    pub(crate) fn row_admits_in(
        &self,
        budget: &dyn Budget,
        row: &EffectRow,
        effect: effects::EffectId,
    ) -> Result<bool, CompilerError> {
        for &allowed in row.effects() {
            if self.effects.covers_with_budget(budget, allowed, effect)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The row of a builtin used as a value: the effects it carries.
    pub(crate) fn builtin_row_in(
        &self,
        budget: &dyn Budget,
        kind: Builtin,
    ) -> Result<EffectRow, CompilerError> {
        let mut set = EffectSet::new_in(budget)?;
        for path in builtin_effects(kind) {
            budget.work(1)?;
            if let Some(effect) = self.effects.lookup_with_budget(budget, path)? {
                set.insert_in(budget, effect)?;
            }
        }
        let row = self.declared_row_in(budget, &set);
        set.retire_in(budget)?;
        row
    }

    pub fn is_prelude(&self, module: ModuleId) -> bool {
        self.prelude_module == Some(module)
    }

    /// Whether the compiler supplied `module` from its standard sources: the
    /// prelude or `std.json`. Tools report on what the program wrote.
    pub fn is_standard_module(&self, module: ModuleId) -> bool {
        self.is_prelude(module) || self.json_module == Some(module)
    }

    pub fn publish_prelude(&mut self, module_id: ModuleId) {
        ordinary(self.publish_prelude_with(&Ordinary, module_id));
    }

    pub(crate) fn publish_prelude_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
    ) -> Result<(), CompilerError> {
        self.publish_prelude_with(&Controlled(budget), module_id)
    }

    fn publish_prelude_with<M: Producer>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
    ) -> Result<(), M::Error> {
        let mut published = bootstrap::materialize::vector(meter)?;
        let mut capacity = 0;
        for (name, def) in &self.module(module_id).values {
            meter.work(1)?;
            let ValueDef::Fns(set) = def else { continue };
            if !set.iter().any(|id| self.fn_info(*id).is_pub) {
                continue;
            }
            meter.grow(&mut published, &mut capacity, 1)?;
            published.push(bootstrap::materialize::record(meter, || {
                Ok((
                    bootstrap::materialize::text(meter, name)?,
                    set.copy_for(meter)?,
                ))
            })?);
        }
        self.publish_prelude_entries_with(meter, published)?;
        meter.poll()?;
        self.prelude_module = Some(module_id);
        Ok(())
    }

    fn publish_prelude_entries_with<M: Producer>(
        &mut self,
        meter: &M,
        mut published: Vec<(String, FunctionSet)>,
    ) -> Result<(), M::Error> {
        let mut key_bytes = 0;
        for (name, _) in &published {
            meter.work(1)?;
            key_bytes = meter.add(key_bytes, name.len())?;
        }
        meter.sort(published.len(), key_bytes)?;
        meter.poll()?;
        published.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        meter.poll()?;
        meter.work(1)?;
        for (name, set) in published {
            meter.work(2)?;
            self.storage
                .prelude_fns
                .insert(meter, &mut self.prelude_fns, &name, || Ok(set))?;
        }
        meter.poll()
    }

    pub(crate) fn lower_signatures(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<Vec<SignatureTypeCheck>, CompilerError> {
        let meter = Controlled(budget);
        let (plan, prepared_trait_tables) =
            with_diagnostic_batch(&meter, diagnostics, storage, |staged| {
                let plan = self.prepare_signature_plan(&meter, module_id, module, staged)?;
                let prepared_trait_tables = self.prepare_unsettle_trait_tables_with(&meter)?;
                Ok((plan, prepared_trait_tables))
            })?;
        self.commit_unsettle_trait_tables(prepared_trait_tables);
        Ok(self.commit_signature_plan(module_id, plan))
    }

    fn prepare_signature_plan(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<SignaturePlan, CompilerError> {
        let mut checks = bootstrap::materialize::vector(meter)?;
        let mut check_capacity = 0;
        let mut bare_variants = bootstrap::materialize::vector(meter)?;
        let mut bare_capacity = 0;
        let mut structs = bootstrap::materialize::vector(meter)?;
        let mut structs_capacity = 0;
        let mut enums = bootstrap::materialize::vector(meter)?;
        let mut enums_capacity = 0;
        let mut interfaces = bootstrap::materialize::vector(meter)?;
        let mut interfaces_capacity = 0;
        let mut conformances: Vec<ConformanceUpdate> = bootstrap::materialize::vector(meter)?;
        let mut conformances_capacity = 0;
        let mut functions = bootstrap::materialize::vector(meter)?;
        let mut functions_capacity = 0;
        let mut consts = bootstrap::materialize::vector(meter)?;
        let mut consts_capacity = 0;
        for (index, item) in module.written_items().iter().enumerate() {
            meter.work(1)?;
            match item {
                ast::Item::Struct(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].types.get(&key) {
                        Some(TypeDef::Struct(id)) => Some(*id),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    if self.structs[id.0 as usize].span != def.span {
                        continue;
                    }
                    let info = &self.structs[id.0 as usize];
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &info.generic_names,
                        bounds: &info.bounds,
                    };
                    let refused = self.interface_bounds(
                        meter,
                        scope,
                        0,
                        &def.generics,
                        false,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.work(1)?;
                    drop(refused);
                    let mut fields = bootstrap::materialize::vector(meter)?;
                    let mut capacity = 0;
                    for field in &def.fields {
                        meter.work(1)?;
                        if fields.iter().any(|(name, _)| name == &field.name.text) {
                            diagnostics.error(
                                meter,
                                "duplicate-field",
                                field.name.span,
                                format_args!("field `{}` appears twice", field.name.text),
                            )?;
                            continue;
                        }
                        let ty = self.lower_signature_type(
                            meter,
                            scope,
                            field.ty,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?;
                        let value = bootstrap::materialize::record(meter, || {
                            Ok((bootstrap::materialize::text(meter, &field.name.text)?, ty))
                        })?;
                        meter.grow(&mut fields, &mut capacity, 1)?;
                        fields.push(value);
                    }
                    let update = bootstrap::materialize::record(meter, || Ok((id, fields)))?;
                    meter.grow(&mut structs, &mut structs_capacity, 1)?;
                    structs.push(update);
                }
                ast::Item::Enum(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].types.get(&key) {
                        Some(TypeDef::Enum(id)) => Some(*id),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    if self.enums[id.0 as usize].span != def.span {
                        continue;
                    }
                    let info = &self.enums[id.0 as usize];
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &info.generic_names,
                        bounds: &info.bounds,
                    };
                    let refused = self.interface_bounds(
                        meter,
                        scope,
                        0,
                        &def.generics,
                        false,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.work(1)?;
                    drop(refused);
                    let mut variants = bootstrap::materialize::vector(meter)?;
                    let mut capacity = 0;
                    let mut labels: Vec<Vec<String>> = bootstrap::materialize::vector(meter)?;
                    let mut labels_capacity = 0;
                    let labeled = def
                        .variants
                        .iter()
                        .any(|variant| !variant.labels.is_empty());
                    for variant in &def.variants {
                        meter.work(1)?;
                        if variants
                            .iter()
                            .any(|(name, _): &(String, Vec<Ty>)| name == &variant.name.text)
                        {
                            diagnostics.error(
                                meter,
                                "duplicate-variant",
                                variant.name.span,
                                format_args!("variant `{}` appears twice", variant.name.text),
                            )?;
                            continue;
                        }
                        let mut payload = bootstrap::materialize::vector(meter)?;
                        let mut payload_capacity = 0;
                        for ty in &variant.payload {
                            let ty = self.lower_signature_type(
                                meter,
                                scope,
                                *ty,
                                diagnostics,
                                &mut checks,
                                &mut check_capacity,
                            )?;
                            meter.grow(&mut payload, &mut payload_capacity, 1)?;
                            payload.push(ty);
                        }
                        if labeled {
                            let mut names: Vec<String> = bootstrap::materialize::vector(meter)?;
                            let mut names_capacity = 0;
                            for label in &variant.labels {
                                meter.work(1)?;
                                if names.iter().any(|name| name == &label.text) {
                                    diagnostics.error(
                                        meter,
                                        "duplicate-field",
                                        label.span,
                                        format_args!("field `{}` appears twice", label.text),
                                    )?;
                                    continue;
                                }
                                let name = bootstrap::materialize::text(meter, &label.text)?;
                                meter.grow(&mut names, &mut names_capacity, 1)?;
                                names.push(name);
                            }
                            if names.len() != payload.len() {
                                names.clear();
                            }
                            meter.grow(&mut labels, &mut labels_capacity, 1)?;
                            labels.push(names);
                        }
                        let index = meter.index(variants.len())?;
                        let value = bootstrap::materialize::record(meter, || {
                            Ok((
                                bootstrap::materialize::text(meter, &variant.name.text)?,
                                payload,
                            ))
                        })?;
                        meter.grow(&mut variants, &mut capacity, 1)?;
                        variants.push(value);
                        let bare = bootstrap::materialize::record(meter, || {
                            Ok((
                                bootstrap::materialize::text(meter, &variant.name.text)?,
                                id,
                                index,
                            ))
                        })?;
                        meter.grow(&mut bare_variants, &mut bare_capacity, 1)?;
                        bare_variants.push(bare);
                    }
                    let update =
                        bootstrap::materialize::record(meter, || Ok((id, variants, labels)))?;
                    meter.grow(&mut enums, &mut enums_capacity, 1)?;
                    enums.push(update);
                }
                ast::Item::Fn(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].values.get(&key) {
                        Some(ValueDef::Fns(set)) => set
                            .iter()
                            .copied()
                            .find(|id| self.fns[id.0 as usize].body == def.body),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    // `std.json`'s conformance functions are not module values.
                    let id = match id {
                        None if def.conformance.is_some()
                            && self.json_module == Some(module_id) =>
                        {
                            meter.work(1)?;
                            self.fn_sites.get(&(module_id, def.site)).copied()
                        }
                        id => id,
                    };
                    let Some(id) = id else { continue };
                    let info = &self.fns[id.0 as usize];
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &info.generic_names,
                        bounds: &info.bounds,
                    };
                    let leading = info.generics - meter.index(def.generics.len())?;
                    let own = self.interface_bounds(
                        meter,
                        scope,
                        leading,
                        &def.generics,
                        true,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    let mut declared_in = None;
                    if let Some(conformance) = info.conformance {
                        for (position, update) in conformances.iter().enumerate() {
                            meter.work(1)?;
                            if update.id == conformance {
                                declared_in = Some(position);
                                break;
                            }
                        }
                    }
                    let witnesses = match declared_in {
                        Some(position) => {
                            self.match_implementation(
                                meter,
                                &mut conformances[position],
                                id,
                                def,
                                diagnostics,
                            )?;
                            self.leading_witnesses(meter, &conformances[position].witnesses, own)?
                        }
                        None => own,
                    };
                    let nonescaping = super::escape::nonescaping_params_in(meter.0, module, def)?;
                    let mut params = bootstrap::materialize::vector(meter)?;
                    let mut param_capacity = 0;
                    for (index, param) in def.params.iter().enumerate() {
                        meter.work(1)?;
                        let ty = self.lower_parameter_type(
                            meter,
                            scope,
                            param.ty,
                            param.inout,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?;
                        let pattern = module.pat(param.pattern);
                        let label = match &pattern.kind {
                            ast::PatKind::Path {
                                segments,
                                args: None,
                            } if segments.len() == 1 => {
                                Some(bootstrap::materialize::text(meter, &segments[0].text)?)
                            }
                            _ => None,
                        };
                        let value = bootstrap::materialize::record(meter, || {
                            Ok(ParamSig {
                                label,
                                pattern: param.pattern,
                                inout: param.inout,
                                read: param.read,
                                ty,
                                default: param.default,
                                span: pattern.span,
                                nonescaping: nonescaping.as_ref()[index],
                            })
                        })?;
                        meter.grow(&mut params, &mut param_capacity, 1)?;
                        params.push(value);
                    }
                    nonescaping.retire_in(meter.0)?;
                    let ret = match def.ret {
                        Some(ty) => self.lower_signature_type(
                            meter,
                            scope,
                            ty,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?,
                        None => bootstrap::materialize::tuple(
                            meter,
                            bootstrap::materialize::vector(meter)?,
                        )?,
                    };
                    let declared_effects =
                        self.resolve_uses_with(meter, module_id, def.uses.as_ref(), diagnostics)?;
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
                    let update = bootstrap::materialize::record(meter, || {
                        Ok(FunctionSignatureUpdate {
                            id,
                            witnesses,
                            params,
                            ret,
                            declared_effects,
                            effect_params,
                        })
                    })?;
                    meter.grow(&mut functions, &mut functions_capacity, 1)?;
                    functions.push(update);
                }
                ast::Item::Const(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].values.get(&key) {
                        Some(ValueDef::Const(id)) => Some(*id),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    if self.consts[id.0 as usize].value != def.value {
                        continue;
                    }
                    let annotation = match def.ty {
                        Some(ty) => Some(self.lower_signature_type(
                            meter,
                            TypeLoweringScope {
                                module_id,
                                module,
                                generics: &[],
                                bounds: &[],
                            },
                            ty,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?),
                        None => None,
                    };
                    let update = bootstrap::materialize::record(meter, || Ok((id, annotation)))?;
                    meter.grow(&mut consts, &mut consts_capacity, 1)?;
                    consts.push(update);
                }
                ast::Item::Interface(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = self.modules[module_id.0 as usize]
                        .interfaces
                        .get(&key)
                        .copied();
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    let info = self.interface_info(id);
                    if info.module != module_id || info.span != def.span {
                        continue;
                    }
                    let update = self.interface_signatures(
                        meter,
                        module_id,
                        module,
                        id,
                        def,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.grow(&mut interfaces, &mut interfaces_capacity, 1)?;
                    interfaces.push(update);
                }
                ast::Item::Conform(def) => {
                    let item = meter.index(index)?;
                    let mut found = None;
                    for (position, info) in self.conformances.iter().enumerate() {
                        meter.work(1)?;
                        if info.module == module_id && info.item == item {
                            found = Some(ConformanceId(meter.index(position)?));
                            break;
                        }
                    }
                    let Some(id) = found else {
                        continue;
                    };
                    let update = self.conformance_header(
                        meter,
                        module_id,
                        module,
                        id,
                        def,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.grow(&mut conformances, &mut conformances_capacity, 1)?;
                    conformances.push(update);
                }
                ast::Item::Import(_) | ast::Item::Effect(_) | ast::Item::Test(_) => {}
            }
        }
        for update in &conformances {
            self.report_missing_implementations(meter, update, diagnostics)?;
        }
        let (variants, variant_storage) = build_bare_variants(meter, bare_variants)?;
        for (id, _) in &structs {
            prepare_field_vector_drop(&self.structs[id.0 as usize].fields, meter)?;
        }
        for (id, _, _) in &enums {
            let info = &self.enums[id.0 as usize];
            prepare_variant_vector_drop(&info.variants, meter)?;
            for labels in &info.labels {
                prepare_texts_drop(labels, meter)?;
            }
        }
        for update in &functions {
            let info = &self.fns[update.id.0 as usize];
            meter.work(1)?;
            for witness in &info.witnesses {
                witness.prepare_drop(meter)?;
            }
            prepare_param_vector_drop(&info.params, meter)?;
            prepare_ty_drop(&info.ret, meter)?;
            info.declared_effects.prepare_drop(meter)?;
            meter.work(1)?;
            meter.work(info.effect_params.len())?;
        }
        for update in &interfaces {
            for requirement in &self.interface_info(update.id).requirements {
                prepare_param_vector_drop(&requirement.params, meter)?;
                prepare_ty_drop(&requirement.ret, meter)?;
                requirement.declared_effects.prepare_drop(meter)?;
                meter.work(1)?;
                meter.work(requirement.effect_params.len())?;
            }
        }
        for update in &conformances {
            let info = self.conformance_info(update.id);
            meter.work(1)?;
            for witness in &info.witnesses {
                witness.prepare_drop(meter)?;
            }
            prepare_ty_vector_drop(&info.args, meter)?;
            meter.work(1)?;
            meter.work(info.implementations.len())?;
        }
        for (id, _) in &consts {
            if let Some(old) = &self.consts[id.0 as usize].annotation {
                prepare_ty_drop(old, meter)?;
            }
        }
        let module_info = &self.modules[module_id.0 as usize];
        module_info
            .storage
            .variants
            .prepare_drop(meter, &module_info.variants)?;
        meter.poll()?;
        bootstrap::materialize::record(meter, || {
            Ok(SignaturePlan {
                structs,
                enums,
                interfaces,
                conformances,
                functions,
                consts,
                variants,
                variant_storage,
                checks,
            })
        })
    }

    fn commit_signature_plan(
        &mut self,
        module_id: ModuleId,
        plan: SignaturePlan,
    ) -> Vec<SignatureTypeCheck> {
        let SignaturePlan {
            structs,
            enums,
            interfaces,
            conformances,
            functions,
            consts,
            mut variants,
            mut variant_storage,
            checks,
        } = plan;
        for (id, fields) in structs {
            self.structs[id.0 as usize].fields = fields;
        }
        for (id, variants, labels) in enums {
            let info = &mut self.enums[id.0 as usize];
            info.variants = variants;
            info.labels = labels;
        }
        for update in interfaces {
            let info = &mut self.interfaces[update.id.0 as usize];
            for (requirement, signature) in info.requirements.iter_mut().zip(update.requirements) {
                requirement.params = signature.params;
                requirement.ret = signature.ret;
                requirement.declared_effects = signature.declared_effects;
                requirement.effect_params = signature.effect_params;
            }
        }
        for update in conformances {
            let info = &mut self.conformances[update.id.0 as usize];
            info.head = update.head;
            info.interface = update.interface;
            info.args = update.args;
            info.witnesses = update.witnesses;
            info.implementations = update.implementations;
        }
        for update in functions {
            let info = &mut self.fns[update.id.0 as usize];
            info.witnesses = update.witnesses;
            info.params = update.params;
            info.ret = update.ret;
            info.declared_effects = update.declared_effects;
            info.effect_params = update.effect_params;
        }
        for (id, annotation) in consts {
            self.consts[id.0 as usize].annotation = annotation;
        }
        let info = &mut self.modules[module_id.0 as usize];
        std::mem::swap(&mut info.variants, &mut variants);
        std::mem::swap(&mut info.storage.variants, &mut variant_storage);
        checks
    }

    pub(crate) fn validate_signature_types_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        let meter = Controlled(budget);
        with_diagnostic_batch(&meter, diagnostics, storage, |staged| {
            self.validate_signature_types_with(&meter, module_id, checks, staged)
        })
    }

    fn validate_signature_types_with<M: Producer, D: TypeLoweringDiagnostics<M>>(
        &self,
        meter: &M,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut D,
    ) -> Result<(), M::Error> {
        prepare_signature_checks_drop(&checks, meter)?;
        meter.poll()?;
        for check in &checks {
            meter.work(1)?;
            match check {
                SignatureTypeCheck::MapKey {
                    key,
                    bounds,
                    names,
                    span,
                } => diagnostics.require_hashable(
                    meter,
                    self,
                    HashableRequirement {
                        from: module_id,
                        ty: key,
                        bounds,
                        names,
                        span: *span,
                        position: HashablePosition::MapKey,
                    },
                )?,
                SignatureTypeCheck::SetElement {
                    element,
                    bounds,
                    names,
                    span,
                } => diagnostics.require_hashable(
                    meter,
                    self,
                    HashableRequirement {
                        from: module_id,
                        ty: element,
                        bounds,
                        names,
                        span: *span,
                        position: HashablePosition::SetElement,
                    },
                )?,
                SignatureTypeCheck::Bound {
                    arg,
                    wanted,
                    outer,
                    owner,
                    span,
                } => diagnostics.require_bound(
                    meter,
                    self,
                    BoundRequirement {
                        scope: TypeBoundScope {
                            module_id,
                            bounds: outer,
                        },
                        arg,
                        wanted: *wanted,
                        owner,
                        span: *span,
                    },
                )?,
            }
        }
        meter.poll()
    }

    /// A map key must hash; ADR-0024 excludes `Float` and anything holding one.
    pub fn require_hashable_key(
        &self,
        from: ModuleId,
        key: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from_ordinary(self, from, key, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from_ordinary(self, from, key, missing, bounds)
            .unwrap_or_else(|| key.clone());
        // A type parameter is an index in the IR and a name in the source; the
        // author has to be able to recognise the one being complained about.
        let named = crate::check::types::WithParams {
            names: self,
            params: names,
        };
        let shown = display(key, &named);
        let blamed = display(&culprit, &named);
        let detail = if matches!(culprit, Ty::Param(_)) {
            format!("`{blamed}` needs a `{}` bound", missing.name())
        } else if matches!(culprit, Ty::Float) {
            "`Float` is deliberately not hashable; choose an Int or String key".to_string()
        } else {
            format!("`{blamed}` has no hash")
        };
        diagnostics.push(Diagnostic::error(
            "map-key-type",
            span,
            format!("`{shown}` cannot be a map key: {detail}"),
        ));
    }

    pub fn require_hashable_set_element(
        &self,
        from: ModuleId,
        element: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from_ordinary(self, from, element, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from_ordinary(self, from, element, missing, bounds)
            .unwrap_or_else(|| element.clone());
        let named = crate::check::types::WithParams {
            names: self,
            params: names,
        };
        let shown = display(element, &named);
        let blamed = display(&culprit, &named);
        let detail = if matches!(culprit, Ty::Param(_)) {
            format!("`{blamed}` needs a `{}` bound", missing.name())
        } else if matches!(culprit, Ty::Float) {
            "`Float` is deliberately not hashable; choose an Int or String element".to_string()
        } else {
            format!("`{blamed}` has no hash")
        };
        diagnostics.push(Diagnostic::error(
            "set-element-type",
            span,
            format!("`{shown}` cannot be a set element; {detail}"),
        ));
    }

    pub(in crate::check) fn require_hashable_key_in(
        &self,
        budget: &dyn Budget,
        from: ModuleId,
        key: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        self.require_hashable_in(
            budget,
            HashableRequirement {
                from,
                ty: key,
                bounds,
                names,
                span,
                position: HashablePosition::MapKey,
            },
        )
    }

    pub(in crate::check) fn require_hashable_set_element_in(
        &self,
        budget: &dyn Budget,
        from: ModuleId,
        element: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        self.require_hashable_in(
            budget,
            HashableRequirement {
                from,
                ty: element,
                bounds,
                names,
                span,
                position: HashablePosition::SetElement,
            },
        )
    }

    fn require_hashable_in(
        &self,
        budget: &dyn Budget,
        requirement: HashableRequirement<'_>,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        let HashableRequirement {
            from,
            ty,
            bounds,
            names,
            span,
            position,
        } = requirement;
        let missing = if !traits::holds_from_in(budget, self, from, ty, Trait::Hash, bounds)? {
            Some(Trait::Hash)
        } else if !traits::holds_from_in(budget, self, from, ty, Trait::Copy, bounds)? {
            Some(Trait::Copy)
        } else {
            None
        };
        let Some(missing) = missing else {
            return Ok(None);
        };
        let culprit = match traits::blame_from_in(budget, self, from, ty, missing, bounds)? {
            Some(culprit) => culprit,
            None => ty.copy_in(budget)?,
        };
        let named = WithParams {
            names: self,
            params: names,
        };
        with_display_in(ty, &named, budget, |shown| {
            with_display_in(&culprit, &named, budget, |blamed| {
                position
                    .diagnostic(budget, span, shown, blamed, &culprit, missing)
                    .map(Some)
            })
        })
    }

    /// Resolves a written `uses` clause against the declared effect forest.
    fn resolve_uses_with<M: Producer, D: TypeLoweringDiagnostics<M>>(
        &self,
        meter: &M,
        module_id: ModuleId,
        clause: Option<&ast::UsesClause>,
        diagnostics: &mut D,
    ) -> Result<EffectSet, M::Error> {
        let mut set = EffectSet::new_for(meter)?;
        let Some(clause) = clause else { return Ok(set) };
        for path in &clause.effects {
            meter.work(1)?;
            let mut segments = bootstrap::materialize::vector(meter)?;
            let mut capacity = 0;
            meter.grow(&mut segments, &mut capacity, path.segments.len())?;
            for segment in &path.segments {
                segments.push(bootstrap::materialize::text_record(meter, &segment.text)?);
            }
            let text = dotted_text(meter, &segments)?;
            match self.resolve_effect_with(meter, module_id, &segments)? {
                Some(id) if !self.effects.visible_for(meter, id, module_id)? => {
                    let owner = self
                        .effects
                        .owner(id)
                        .map(|m| self.module(m).name.as_str())
                        .unwrap_or_default();
                    let declared_path = self.effects.path(id);
                    diagnostics.error(
                        meter,
                        "private-effect",
                        path.span,
                        format_args!(
                            "effect `{text}` is private to module `{owner}`: mark it \
                             `pub effect {declared_path}` there to use it here"
                        ),
                    )?;
                }
                Some(id) => {
                    set.insert_for(meter, id)?;
                }
                None => diagnostics.error(
                    meter,
                    "unknown-effect",
                    path.span,
                    format_args!(
                        "no effect `{text}` is declared: an effect is declared by the module \
                         that owns its primitives, with `effect {text}`"
                    ),
                )?,
            }
        }
        meter.poll()?;
        Ok(set)
    }

    pub fn resolve_effect(
        &self,
        module: ModuleId,
        segments: &[String],
    ) -> Option<effects::EffectId> {
        ordinary(self.resolve_effect_with(&Ordinary, module, segments))
    }

    fn resolve_effect_with<M: Producer>(
        &self,
        meter: &M,
        module: ModuleId,
        segments: &[String],
    ) -> Result<Option<effects::EffectId>, M::Error> {
        let text = dotted_text(meter, segments)?;
        if let Some(local) = self.effects.lookup_for(meter, Some(module), &text)? {
            return Ok(Some(local));
        }
        if let Some((binding, rest)) = segments.split_first()
            && !rest.is_empty()
        {
            meter.work(meter.add(binding.len(), 1)?)?;
            if let Some(target) = self.module(module).imports.get(binding) {
                let rest = dotted_text(meter, rest)?;
                if target.0 < STD_MODULES as u32 {
                    let std_path = joined_text(meter, &[&self.module(*target).name, ".", &rest])?;
                    if let Some(effect) = self.effects.lookup_for(meter, None, &std_path)? {
                        return Ok(Some(effect));
                    }
                } else if let Some(effect) = self.effects.lookup_for(meter, Some(*target), &rest)? {
                    return Ok(Some(effect));
                }
            }
        }
        self.effects.lookup_for(meter, None, &text)
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::check) fn lower_rejected_signature(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        leading_names: &[String],
        leading_bounds: &[TraitSet],
        leading_witnesses: &[BoundWitness],
        function: &ast::RejectedFunction,
    ) -> Result<(RejectedSignature, Transferred<Vec<Diagnostic>>), CompilerError> {
        use crate::check::transaction::copy::BeforeImage;
        use crate::compiler_control::materialize::{RetirementPermit, text_eq};

        let meter = Controlled(budget);
        let mut diagnostics = TransferredVec::new(budget)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let signature = owner.try_create(|| {
            let mut names = bootstrap::materialize::vector(&meter)?;
            let mut name_capacity = 0;
            for name in leading_names {
                meter.work(1)?;
                let name = bootstrap::materialize::text_record(&meter, name)?;
                meter.grow(&mut names, &mut name_capacity, 1)?;
                names.push(name);
            }
            for generic in &function.generics {
                meter.work(1)?;
                for name in names.iter_mut().take(leading_names.len()) {
                    if text_eq(budget, name, &generic.name.text)? {
                        meter.work(1)?;
                        name.clear();
                    }
                }
                let name = bootstrap::materialize::text_record(&meter, &generic.name.text)?;
                meter.grow(&mut names, &mut name_capacity, 1)?;
                names.push(name);
            }
            let bounds = declarations::resolve_bounds_after_with(
                &meter,
                module,
                leading_bounds,
                &function.generics,
            )?;
            let scope = TypeLoweringScope {
                module_id,
                module,
                generics: &names,
                bounds: &bounds,
            };
            let mut checks = bootstrap::materialize::vector(&meter)?;
            let mut check_capacity = 0;
            let mut witnesses = bootstrap::materialize::vector(&meter)?;
            let mut witness_capacity = 0;
            for witness in leading_witnesses {
                meter.work(1)?;
                let witness = witness.copy_in(budget)?;
                meter.grow(&mut witnesses, &mut witness_capacity, 1)?;
                witnesses.push(witness);
            }
            let own = self.interface_bounds(
                &meter,
                scope,
                meter.index(leading_names.len())?,
                &function.generics,
                true,
                &mut diagnostics,
                &mut checks,
                &mut check_capacity,
            )?;
            for witness in own {
                meter.work(1)?;
                meter.grow(&mut witnesses, &mut witness_capacity, 1)?;
                witnesses.push(witness);
            }
            let mut params = bootstrap::materialize::vector(&meter)?;
            let mut param_capacity = 0;
            for param in &function.params {
                meter.work(1)?;
                let ty = self.lower_parameter_type(
                    &meter,
                    scope,
                    param.ty,
                    param.inout,
                    &mut diagnostics,
                    &mut checks,
                    &mut check_capacity,
                )?;
                meter.grow(&mut params, &mut param_capacity, 1)?;
                params.push(ty);
            }
            let ret = match function.ret {
                Some(ty) => self.lower_signature_type(
                    &meter,
                    scope,
                    ty,
                    &mut diagnostics,
                    &mut checks,
                    &mut check_capacity,
                )?,
                None => {
                    bootstrap::materialize::tuple(&meter, bootstrap::materialize::vector(&meter)?)?
                }
            };
            let uses = self.resolve_uses_with(
                &meter,
                module_id,
                function.uses.as_ref(),
                &mut diagnostics,
            )?;
            uses.retire_in(budget)?;
            self.validate_signature_types_with(&meter, module_id, checks, &mut diagnostics)?;
            meter.nodes(1)?;
            meter.poll()?;
            Ok::<_, CompilerError>(RejectedSignature {
                names,
                bounds,
                witnesses,
                params,
                ret,
            })
        })?;
        Ok((signature.into_inner(), diagnostics.finish()))
    }

    /// TypeRef to Ty within a module and a generic scope; `bare_row` is the
    /// row of a function type written without one.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::check) fn lower_type(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        generics: &[String],
        bounds: &[TraitSet],
        ty: ast::TypeId,
        bare_row: &mut dyn FnMut() -> Result<Row, CompilerError>,
    ) -> Result<(Ty, Transferred<Vec<Diagnostic>>), CompilerError> {
        let meter = Controlled(budget);
        let mut diagnostics = TransferredVec::new(budget)?;
        let lowered = self.lower_type_with(
            &meter,
            TypeLoweringScope {
                module_id,
                module,
                generics,
                bounds,
            },
            ty,
            &mut diagnostics,
            &mut TypeCheckMode::Immediate,
            bare_row,
        );
        match lowered {
            Ok(lowered) => {
                budget.poll()?;
                Ok((lowered, diagnostics.finish()))
            }
            Err(error) => {
                let stopped = budget.poll();
                drop(diagnostics);
                stopped?;
                Err(error)
            }
        }
    }

    fn lower_signature_type<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut D,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<Ty, M::Error> {
        self.lower_type_with(
            meter,
            scope,
            ty,
            diagnostics,
            &mut TypeCheckMode::Deferred {
                checks,
                capacity: check_capacity,
            },
            &mut || Ok(Row::free()),
        )
    }

    /// A declared parameter's type: a bare function type at its top
    /// forwards whatever the argument does. An `inout` parameter's is a
    /// place the caller keeps, so its row is fixed like any stored one.
    #[allow(clippy::too_many_arguments)]
    fn lower_parameter_type<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        inout: bool,
        diagnostics: &mut D,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<Ty, M::Error> {
        let mut lowered =
            self.lower_signature_type(meter, scope, ty, diagnostics, checks, check_capacity)?;
        meter.work(1)?;
        if let (false, ast::TypeRefKind::Fn { uses: None, .. }, Ty::Fn(_, _, row)) =
            (inout, &scope.module.ty(ty).kind, &mut lowered)
        {
            *row = Row::Forwarded;
        }
        Ok(lowered)
    }

    fn lower_path_type_with<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        path: LoweredTypePath<'_>,
        diagnostics: &mut D,
        checks: &mut TypeCheckMode<'_>,
    ) -> Result<Ty, M::Error> {
        let LoweredTypePath {
            segments,
            args,
            span,
        } = path;
        let TypeLoweringScope {
            module_id,
            generics,
            bounds,
            ..
        } = scope;
        match segments {
            [single] => {
                let name = single.text.as_str();
                if let Some(index) = generics.iter().position(|generic| generic == name) {
                    if !args.is_empty() {
                        diagnostics.error(
                            meter,
                            "type-arity",
                            span,
                            format_args!("type parameter `{name}` takes no arguments"),
                        )?;
                    }
                    prepare_ty_vector_drop(&args, meter)?;
                    return bootstrap::materialize::leaf(meter, || Ty::Param(index as u32));
                }
                let leaf = match name {
                    "Float" => Some(Ty::Float),
                    "Bool" => Some(Ty::Bool),
                    "String" => Some(Ty::Str),
                    "Bytes" => Some(Ty::Bytes),
                    _ => IntKind::named(name)
                        .map(Ty::integer)
                        .or_else(|| FloatKind::named(name).map(Ty::Raw)),
                };
                if let Some(ty) = leaf {
                    prepare_ty_vector_drop(&args, meter)?;
                    return bootstrap::materialize::leaf(meter, || ty);
                }
                match name {
                    "Range" | "Caps" | "Utf8Error" => {
                        if !type_arity(meter, args.len(), 0, name, span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        let id = match name {
                            "Range" => self.range,
                            "Caps" => self.caps,
                            _ => self.utf8_error,
                        };
                        return bootstrap::materialize::nominal(meter, id, args, Ty::Struct);
                    }
                    "List" | "Set" | "Deque" | "Heap" | "Task" | "Channel" => {
                        if !type_arity(meter, args.len(), 1, name, span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        meter.work(1)?;
                        let value = args.into_iter().next().expect("one type argument");
                        let wanted = match name {
                            "Heap" => Some(Trait::Ord),
                            "Task" | "Channel" => Some(Trait::Transfer),
                            _ => None,
                        };
                        if let Some(wanted) = wanted {
                            match checks {
                                TypeCheckMode::Immediate => diagnostics.require_bound(
                                    meter,
                                    self,
                                    BoundRequirement {
                                        scope: TypeBoundScope { module_id, bounds },
                                        arg: &value,
                                        wanted,
                                        owner: name,
                                        span,
                                    },
                                )?,
                                TypeCheckMode::Deferred { checks, capacity } => {
                                    push_bound_check(
                                        meter,
                                        checks,
                                        capacity,
                                        BoundRequirement {
                                            scope: TypeBoundScope { module_id, bounds },
                                            arg: &value,
                                            wanted,
                                            owner: name,
                                            span,
                                        },
                                    )?;
                                }
                            }
                        } else if name == "Set" {
                            match checks {
                                TypeCheckMode::Immediate => diagnostics.require_hashable(
                                    meter,
                                    self,
                                    HashableRequirement {
                                        from: module_id,
                                        ty: &value,
                                        bounds,
                                        names: generics,
                                        span,
                                        position: HashablePosition::SetElement,
                                    },
                                )?,
                                TypeCheckMode::Deferred { checks, capacity } => {
                                    push_set_check(
                                        meter, checks, capacity, &value, bounds, generics, span,
                                    )?;
                                }
                            }
                        }
                        let make = match name {
                            "List" => Ty::List,
                            "Set" => Ty::Set,
                            "Deque" => Ty::Deque,
                            "Heap" => Ty::Heap,
                            "Task" => Ty::Task,
                            "Channel" => Ty::Chan,
                            _ => unreachable!(),
                        };
                        return bootstrap::materialize::unary(meter, value, make);
                    }
                    "Map" => {
                        if !type_arity(meter, args.len(), 2, "Map", span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        meter.work(1)?;
                        let mut values = args.into_iter();
                        let key = values.next().expect("a map key");
                        let value = values.next().expect("a map value");
                        match checks {
                            TypeCheckMode::Immediate => diagnostics.require_hashable(
                                meter,
                                self,
                                HashableRequirement {
                                    from: module_id,
                                    ty: &key,
                                    bounds,
                                    names: generics,
                                    span,
                                    position: HashablePosition::MapKey,
                                },
                            )?,
                            TypeCheckMode::Deferred { checks, capacity } => {
                                push_map_check(
                                    meter, checks, capacity, &key, bounds, generics, span,
                                )?;
                            }
                        }
                        return bootstrap::materialize::map(meter, key, value);
                    }
                    "Option" | "Result" | "Desc" | "ParseError" => {
                        let expected = match name {
                            "Option" | "Desc" => 1,
                            "Result" => 2,
                            "ParseError" => 0,
                            _ => unreachable!(),
                        };
                        if !type_arity(meter, args.len(), expected, name, span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        let id = match name {
                            "Option" => self.option,
                            "Result" => self.result,
                            "Desc" => self.desc,
                            "ParseError" => self.parse_error,
                            _ => unreachable!(),
                        };
                        return bootstrap::materialize::nominal(meter, id, args, Ty::Enum);
                    }
                    _ => {}
                }
                match self.module(module_id).types.get(name) {
                    Some(def) => self.check_def_arity_with(
                        meter,
                        TypeBoundScope { module_id, bounds },
                        TypeApplication {
                            def: *def,
                            args,
                            span,
                        },
                        diagnostics,
                        checks,
                    ),
                    None => {
                        meter.work(meter.add(1, name.len())?)?;
                        if self.module(module_id).marked_imports.contains(name) {
                            return invalid_type(meter, args);
                        }
                        meter.work(meter.add(1, name.len())?)?;
                        let interface = self.module(module_id).interfaces.contains_key(name)
                            || self.prelude_module.is_some_and(|prelude| {
                                self.module(prelude)
                                    .interfaces
                                    .get(name)
                                    .is_some_and(|id| self.interface_info(*id).is_pub)
                            });
                        if interface {
                            diagnostics.error(
                                meter,
                                "interface-as-type",
                                span,
                                format_args!(
                                    "`{name}` is an interface, not a type: a value of any conforming type is taken through a bounded type parameter, as in `fn show<T: {name}>(value: T)`"
                                ),
                            )?;
                        } else {
                            diagnostics.error(
                                meter,
                                "unknown-type",
                                span,
                                format_args!("cannot find type `{name}`"),
                            )?;
                        }
                        invalid_type(meter, args)
                    }
                }
            }
            [alias, type_name] => {
                let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
                    meter.work(meter.add(1, alias.text.len())?)?;
                    if self.module(module_id).marked_imports.contains(&alias.text) {
                        return invalid_type(meter, args);
                    }
                    diagnostics.error(
                        meter,
                        "unknown-module",
                        span,
                        format_args!("`{}` is not an imported module", alias.text),
                    )?;
                    return invalid_type(meter, args);
                };
                match self.declared_type(target, &type_name.text) {
                    Some(def) => {
                        let visible = match def {
                            TypeDef::Struct(id) => self.struct_info(id).is_pub,
                            TypeDef::Enum(id) => self.enum_info(id).is_pub,
                        };
                        if !visible {
                            diagnostics.error(
                                meter,
                                "private-item",
                                span,
                                format_args!(
                                    "`{}.{}` is private: mark it `pub` to use it here",
                                    alias.text, type_name.text
                                ),
                            )?;
                        }
                        self.check_def_arity_with(
                            meter,
                            TypeBoundScope { module_id, bounds },
                            TypeApplication { def, args, span },
                            diagnostics,
                            checks,
                        )
                    }
                    None => {
                        meter.work(meter.add(1, type_name.text.len())?)?;
                        if self
                            .module(target)
                            .interfaces
                            .get(&type_name.text)
                            .is_some_and(|id| self.interface_info(*id).module == target)
                        {
                            diagnostics.error(
                                meter,
                                "interface-as-type",
                                span,
                                format_args!(
                                    "`{}.{}` is an interface, not a type: a value of any conforming type is taken through a bounded type parameter",
                                    alias.text, type_name.text
                                ),
                            )?;
                        } else {
                            diagnostics.error(
                                meter,
                                "unknown-type",
                                span,
                                format_args!(
                                    "no type `{}` in module `{}`",
                                    type_name.text, alias.text
                                ),
                            )?;
                        }
                        invalid_type(meter, args)
                    }
                }
            }
            _ => {
                diagnostics.error(
                    meter,
                    "unknown-type",
                    span,
                    format_args!("types are `Name` or `module.Name`"),
                )?;
                invalid_type(meter, args)
            }
        }
    }

    fn check_def_arity_with<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeBoundScope<'_>,
        application: TypeApplication,
        diagnostics: &mut D,
        checks: &mut TypeCheckMode<'_>,
    ) -> Result<Ty, M::Error> {
        let TypeApplication { def, args, span } = application;
        let (expected, name, bounds) = match def {
            TypeDef::Struct(id) => {
                let info = self.struct_info(id);
                (info.generics as usize, info.name.as_str(), &info.bounds)
            }
            TypeDef::Enum(id) => {
                let info = self.enum_info(id);
                (info.generics as usize, info.name.as_str(), &info.bounds)
            }
        };
        for (arg, wanted) in args.iter().zip(bounds) {
            for &trait_ in wanted {
                match checks {
                    TypeCheckMode::Immediate => diagnostics.require_bound(
                        meter,
                        self,
                        BoundRequirement {
                            scope,
                            arg,
                            wanted: trait_,
                            owner: name,
                            span,
                        },
                    )?,
                    TypeCheckMode::Deferred { checks, capacity } => {
                        push_bound_check(
                            meter,
                            checks,
                            capacity,
                            BoundRequirement {
                                scope,
                                arg,
                                wanted: trait_,
                                owner: name,
                                span,
                            },
                        )?;
                    }
                }
            }
        }
        if args.len() != expected {
            diagnostics.error(
                meter,
                "type-arity",
                span,
                format_args!(
                    "`{name}` takes {expected} type argument{}, found {}",
                    if expected == 1 { "" } else { "s" },
                    args.len()
                ),
            )?;
            return invalid_type(meter, args);
        }
        match def {
            TypeDef::Struct(id) => bootstrap::materialize::nominal(meter, id, args, Ty::Struct),
            TypeDef::Enum(id) => bootstrap::materialize::nominal(meter, id, args, Ty::Enum),
        }
    }

    fn require_type_bound(
        &self,
        requirement: BoundRequirement<'_>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let BoundRequirement {
            scope,
            arg,
            wanted,
            owner,
            span,
        } = requirement;
        if traits::holds_from_ordinary(self, scope.module_id, arg, wanted, scope.bounds) {
            return;
        }
        let shown = display(arg, self);
        diagnostics.push(Diagnostic::error(
            "missing-bound",
            span,
            format!(
                "`{shown}` must {} here: `{owner}` needs it, but it does not",
                wanted.requirement()
            ),
        ));
    }

    fn require_type_bound_in(
        &self,
        budget: &dyn Budget,
        requirement: BoundRequirement<'_>,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        let BoundRequirement {
            scope,
            arg,
            wanted,
            owner,
            span,
        } = requirement;
        if traits::holds_from_in(budget, self, scope.module_id, arg, wanted, scope.bounds)? {
            return Ok(None);
        }
        with_display_in(arg, self, budget, |shown| {
            retire::diagnostic(
                budget,
                Severity::Error,
                "missing-bound",
                span,
                format_args!(
                    "`{shown}` must {} here: `{owner}` needs it, but it does not",
                    wanted.requirement()
                ),
            )
            .map(Some)
        })
    }
}

fn generic_nominal_type<M: Producer, Id: Copy>(
    meter: &M,
    generics: u32,
    id: Id,
    make: impl FnOnce(Id, Vec<Ty>) -> Ty,
) -> Result<Ty, M::Error> {
    let mut args = bootstrap::materialize::vector(meter)?;
    let mut capacity = 0;
    meter.grow(&mut args, &mut capacity, generics as usize)?;
    for index in 0..generics {
        args.push(bootstrap::materialize::leaf(meter, || Ty::Param(index))?);
    }
    bootstrap::materialize::nominal(meter, id, args, make)
}

fn joined_text<M: Producer>(meter: &M, parts: &[&str]) -> Result<String, M::Error> {
    let mut text = bootstrap::materialize::text(meter, "")?;
    let mut capacity = 0;
    for part in parts {
        meter.work(1)?;
        meter.append(&mut text, &mut capacity, part)?;
    }
    Ok(text)
}

fn dotted_text<M: Producer>(meter: &M, segments: &[String]) -> Result<String, M::Error> {
    let mut text = bootstrap::materialize::text(meter, "")?;
    let mut capacity = 0;
    for (index, segment) in segments.iter().enumerate() {
        meter.work(1)?;
        if index != 0 {
            meter.append(&mut text, &mut capacity, ".")?;
        }
        meter.append(&mut text, &mut capacity, segment)?;
    }
    Ok(text)
}

fn public_surface_text<M: Producer>(
    meter: &M,
    prefix: &str,
    name: &str,
) -> Result<String, M::Error> {
    joined_text(meter, &[prefix, name, "`"])
}

fn invalid_type<M: Producer>(meter: &M, args: Vec<Ty>) -> Result<Ty, M::Error> {
    prepare_ty_vector_drop(&args, meter)?;
    drop(args);
    bootstrap::materialize::leaf(meter, || Ty::Error)
}

fn type_arity<M: Producer, D: TypeLoweringDiagnostics<M>>(
    meter: &M,
    actual: usize,
    expected: usize,
    name: &str,
    span: Span,
    diagnostics: &mut D,
) -> Result<bool, M::Error> {
    if actual == expected {
        return Ok(true);
    }
    diagnostics.error(
        meter,
        "type-arity",
        span,
        format_args!(
            "`{name}` takes {expected} type argument{}, found {actual}",
            if expected == 1 { "" } else { "s" },
        ),
    )?;
    Ok(false)
}

fn prepare_field_vector_drop<M: Materializer>(
    values: &[(String, Ty)],
    meter: &M,
) -> Result<(), M::Error> {
    meter.work(1)?;
    for (_, ty) in values {
        meter.work(2)?;
        prepare_ty_drop(ty, meter)?;
    }
    Ok(())
}

fn prepare_variant_vector_drop<M: Materializer>(
    values: &[(String, Vec<Ty>)],
    meter: &M,
) -> Result<(), M::Error> {
    meter.work(1)?;
    for (_, payload) in values {
        meter.work(3)?;
        for ty in payload {
            prepare_ty_drop(ty, meter)?;
        }
    }
    Ok(())
}

fn prepare_param_vector_drop<M: Materializer>(
    values: &[ParamSig],
    meter: &M,
) -> Result<(), M::Error> {
    meter.work(1)?;
    for value in values {
        value.prepare_drop(meter)?;
    }
    Ok(())
}

fn build_bare_variants<M: Producer>(
    meter: &M,
    mut entries: Vec<BareVariantEntry>,
) -> Result<PreparedBareVariants, M::Error> {
    let mut key_bytes = 0;
    for (name, _, _) in &entries {
        key_bytes = meter.add(key_bytes, name.len())?;
    }
    meter.sort(entries.len(), key_bytes)?;
    entries.sort_unstable_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.0.cmp(&right.1.0))
            .then_with(|| left.2.cmp(&right.2))
    });
    let mut output = bootstrap::materialize::dictionary(meter)?;
    let mut storage = MapStorage::default();
    let mut start = 0;
    while start < entries.len() {
        let mut end = start + 1;
        while end < entries.len() && entries[end].0 == entries[start].0 {
            end += 1;
        }
        let mut values = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut values, &mut 0, end - start)?;
        for (_, id, index) in &entries[start..end] {
            values.push(bootstrap::materialize::record(meter, || Ok((*id, *index)))?);
        }
        storage.insert(meter, &mut output, &entries[start].0, || Ok(values))?;
        start = end;
    }
    meter.work(1)?;
    for _ in &entries {
        meter.work(2)?;
    }
    meter.poll()?;
    drop(entries);
    Ok((output, storage))
}

fn prepare_ty_vector_drop<M: Materializer>(values: &[Ty], meter: &M) -> Result<(), M::Error> {
    meter.work(1)?;
    for value in values {
        prepare_ty_drop(value, meter)?;
    }
    Ok(())
}

fn prepare_signature_checks_drop<M: Materializer>(
    checks: &[SignatureTypeCheck],
    meter: &M,
) -> Result<(), M::Error> {
    meter.work(1)?;
    for check in checks {
        meter.work(1)?;
        match check {
            SignatureTypeCheck::MapKey {
                key, bounds, names, ..
            } => {
                prepare_ty_drop(key, meter)?;
                prepare_bounds_drop(bounds, meter)?;
                prepare_texts_drop(names, meter)?;
            }
            SignatureTypeCheck::SetElement {
                element,
                bounds,
                names,
                ..
            } => {
                prepare_ty_drop(element, meter)?;
                prepare_bounds_drop(bounds, meter)?;
                prepare_texts_drop(names, meter)?;
            }
            SignatureTypeCheck::Bound {
                arg, outer, owner, ..
            } => {
                prepare_ty_drop(arg, meter)?;
                prepare_bounds_drop(outer, meter)?;
                let _ = owner;
                meter.work(1)?;
            }
        }
    }
    Ok(())
}

fn copy_ty_for_world<M: bootstrap::materialize::BootstrapProducer>(
    ty: &Ty,
    meter: &M,
) -> Result<Ty, M::Error> {
    use bootstrap::materialize::{function, leaf, map, nominal, tuple, unary};

    match ty {
        Ty::Int => leaf(meter, || Ty::Int),
        Ty::Float => leaf(meter, || Ty::Float),
        Ty::Fixed(kind) => leaf(meter, || Ty::Fixed(*kind)),
        Ty::Raw(kind) => leaf(meter, || Ty::Raw(*kind)),
        Ty::Bool => leaf(meter, || Ty::Bool),
        Ty::Str => leaf(meter, || Ty::Str),
        Ty::Bytes => leaf(meter, || Ty::Bytes),
        Ty::Never => leaf(meter, || Ty::Never),
        Ty::Error => leaf(meter, || Ty::Error),
        Ty::Param(index) => leaf(meter, || Ty::Param(*index)),
        Ty::Var(index) => leaf(meter, || Ty::Var(*index)),
        Ty::Tuple(values) => tuple(meter, copy_ty_vector(values, meter)?),
        Ty::List(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::List),
        Ty::Map(key, value) => map(
            meter,
            copy_ty_for_world(key, meter)?,
            copy_ty_for_world(value, meter)?,
        ),
        Ty::Set(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Set),
        Ty::Deque(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Deque),
        Ty::Heap(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Heap),
        Ty::Fn(params, ret, row) => function(
            meter,
            copy_ty_vector(params, meter)?,
            copy_ty_for_world(ret, meter)?,
            row.clone(),
        ),
        Ty::Task(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Task),
        Ty::Chan(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Chan),
        Ty::Struct(id, args) => nominal(meter, *id, copy_ty_vector(args, meter)?, Ty::Struct),
        Ty::Enum(id, args) => nominal(meter, *id, copy_ty_vector(args, meter)?, Ty::Enum),
    }
}

fn copy_ty_vector<M: bootstrap::materialize::BootstrapProducer>(
    values: &[Ty],
    meter: &M,
) -> Result<Vec<Ty>, M::Error> {
    let mut output = bootstrap::materialize::vector(meter)?;
    meter.grow(&mut output, &mut 0, values.len())?;
    for value in values {
        output.push(copy_ty_for_world(value, meter)?);
    }
    Ok(output)
}

fn copy_bounds_for_world<M: Producer>(
    values: &[TraitSet],
    meter: &M,
) -> Result<Vec<TraitSet>, M::Error> {
    let mut output = bootstrap::materialize::vector(meter)?;
    meter.grow(&mut output, &mut 0, values.len())?;
    for value in values {
        output.push(value.copy_with(meter)?);
    }
    Ok(output)
}

fn copy_names_for_world<M: Producer>(
    values: &[String],
    meter: &M,
) -> Result<Vec<String>, M::Error> {
    let mut output = bootstrap::materialize::vector(meter)?;
    meter.grow(&mut output, &mut 0, values.len())?;
    for value in values {
        output.push(bootstrap::materialize::text_record(meter, value)?);
    }
    Ok(output)
}

fn push_signature_check<M: Producer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    check: SignatureTypeCheck,
) -> Result<(), M::Error> {
    meter.grow(checks, capacity, 1)?;
    checks.push(check);
    Ok(())
}

fn push_map_check<M: bootstrap::materialize::BootstrapProducer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    key: &Ty,
    bounds: &[TraitSet],
    names: &[String],
    span: Span,
) -> Result<(), M::Error> {
    let check = bootstrap::materialize::record(meter, || {
        Ok(SignatureTypeCheck::MapKey {
            key: copy_ty_for_world(key, meter)?,
            bounds: copy_bounds_for_world(bounds, meter)?,
            names: copy_names_for_world(names, meter)?,
            span,
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

fn push_set_check<M: bootstrap::materialize::BootstrapProducer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    element: &Ty,
    bounds: &[TraitSet],
    names: &[String],
    span: Span,
) -> Result<(), M::Error> {
    let check = bootstrap::materialize::record(meter, || {
        Ok(SignatureTypeCheck::SetElement {
            element: copy_ty_for_world(element, meter)?,
            bounds: copy_bounds_for_world(bounds, meter)?,
            names: copy_names_for_world(names, meter)?,
            span,
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

fn push_bound_check<M: bootstrap::materialize::BootstrapProducer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    requirement: BoundRequirement<'_>,
) -> Result<(), M::Error> {
    let BoundRequirement {
        scope,
        arg,
        wanted,
        owner,
        span,
    } = requirement;
    let check = bootstrap::materialize::record(meter, || {
        Ok(SignatureTypeCheck::Bound {
            arg: copy_ty_for_world(arg, meter)?,
            wanted,
            outer: copy_bounds_for_world(scope.bounds, meter)?,
            owner: bootstrap::materialize::text(meter, owner)?,
            span,
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

fn is_std_builtin(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::FsReadText
            | Builtin::FsWriteText
            | Builtin::FsReadBytes
            | Builtin::FsWriteBytes
            | Builtin::FsExists
            | Builtin::FsListDir
            | Builtin::EnvArgs
            | Builtin::IoReadLine
            | Builtin::IoEprint
    )
}

/// Whether a key is one [key_of] invented, rather than one somebody wrote.
pub fn is_anonymous(key: &str) -> bool {
    key.starts_with('\0')
}
