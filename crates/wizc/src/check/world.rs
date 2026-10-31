mod bootstrap;
mod builtins;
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
mod signatures;
mod storage;
#[cfg(test)]
mod tests;
mod type_lowering;
mod visibility;

use crate::numeric::{FloatKind, IntKind};
pub use builtins::{
    Builtin, BuiltinBehavior, DeterminismRequirement, PRELUDE_ENUMS, PRELUDE_TYPE_NAMES,
    RESERVED_TYPE_NAMES, STD_EFFECTS, STD_MODULES, builtin_behavior, builtin_bounds,
    builtin_cleanup_params, builtin_crosses_driver, builtin_determinism, builtin_effects,
    builtin_normal_cleanup_params, builtin_value_cleanup_params,
};
pub(crate) use builtins::{builtin_first_inout, builtin_first_read};
pub(crate) use conformances::{BoundScope, Entailment};
pub use conformances::{
    BoundWitness, ConformanceInfo, Evidence, Head, InterfaceInfo, RequirementInfo, RequirementNames,
};
pub use declarations::key_of;
pub use functions::FunctionSet;
use overlap::overlaps_with;
use policy::{Policy, with_diagnostic_batch};
pub(crate) use receiver::{UfcsCandidates, UfcsSelection};
use resources::ResourceShapes;
use storage::{ModuleStorage, WorldStorage};

use std::collections::{HashMap, HashSet};

use crate::ast;
use crate::check::infer::TableStorage;

use crate::check::effects::{self, EffectSet, Effects};
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire::{self, Transferred, TransferredVec};
use crate::check::types::materialize::{Controlled, Materializer, Producer};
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

pub fn mode_prefix(inout: bool, read: bool) -> &'static str {
    if inout {
        "inout "
    } else if read {
        "read "
    } else {
        ""
    }
}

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

fn prepare_ty_vector_drop<M: Materializer>(values: &[Ty], meter: &M) -> Result<(), M::Error> {
    meter.work(1)?;
    for value in values {
        prepare_ty_drop(value, meter)?;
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

/// Whether a key is one [key_of] invented, rather than one somebody wrote.
pub fn is_anonymous(key: &str) -> bool {
    key.starts_with('\0')
}
