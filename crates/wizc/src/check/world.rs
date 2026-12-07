mod bootstrap;
mod builtins;
mod capabilities;
mod conformances;
mod declarations;
mod derived;
mod effect_resolution;
mod functions;
mod imports;
mod language;
mod materialize;
mod overlap;
mod policy;
mod receiver;
mod register;
mod resources;
mod shapes;
mod signatures;
mod storage;
mod type_lowering;
mod visibility;

pub use builtins::{PRELUDE_ENUMS, PRELUDE_TYPE_NAMES, RESERVED_TYPE_NAMES};
pub use capabilities::{CAPABILITIES, Capability, Sealed, capability, holds_authority};
pub(super) use conformances::{BoundScope, Entailment};
pub use conformances::{
    BoundWitness, ConformanceInfo, Evidence, Head, InterfaceInfo, RequirementInfo, RequirementNames,
};
pub use declarations::key_of;
pub use functions::FunctionSet;
pub(crate) use language::compiler_owned;
pub use language::{FunctionEntry, FunctionRow, functions};
pub(super) use receiver::{UfcsCandidates, UfcsSelection};
pub(super) use shapes::Reach;
pub(super) use type_lowering::TypeLoweringScope;
pub use wizir::builtin::{Builtin, CapOp};
pub use wizir::ids::Close;
pub use wizir::language::{AMBIENT, BuiltinBehavior, STD_EFFECTS, carriable_effects};
pub use wizir::prelude::{
    CHILD, CLOCK, COMMAND, CONSOLE, DELEGATED, DENIAL, DIR, ENFORCER, FILE, HOST, IDENTITY,
    LISTENER, LIVENESS, METADATA, NET_ERROR, PIPE, PROCESS_ERROR, REVOKER, RUNNER, SECRET,
    SECRETS_SOURCE, SOCKET, SOURCE, STATUS, STD_MODULE_NAMES, STD_MODULES, STDIO, VARS,
};

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::ast;
use crate::check::CallTarget;
use crate::check::effects::{self, EffectSet, Effects};
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire;
use crate::check::types::materialize::{Materializer, Producer};
use crate::check::types::{
    BuiltinId, ConformanceId, ConstId, EffectRow, EnumId, FnId, InterfaceId, ModuleId, PrepaidTy,
    Row, StructId, Ty, TypeNames, with_display_in,
};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_next};
use crate::span::Span;

use materialize::prepare_ty_drop;
use shapes::{Shapes, UnboundedShapes};
use storage::{MapStorage, ModuleStorage, SetStorage, SiteStorage, WorldStorage};

pub(super) struct RejectedSignature {
    pub names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub witnesses: Vec<BoundWitness>,
    pub params: Vec<Ty>,
    pub return_type: Ty,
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
                &self.return_type,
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
    pub builtins: &'static [FunctionEntry],
    pub prelude_values: HashMap<String, ValueDef>,
    /// What the prelude module itself defines, beside the builtins in `prelude_values`.
    pub prelude_fns: HashMap<String, FunctionSet>,
    /// The prelude's own module, which tools leave out of what a program wrote.
    pub prelude_module: Option<ModuleId>,
    /// Each of `standard::MODULES` the program imports, in that order.
    pub standard_modules: [Option<ModuleId>; crate::standard::MODULE_COUNT],
    /// `std.json`, when the program imports it: derived codecs conform through it.
    pub json_module: Option<ModuleId>,
    /// The prelude's `Stride`, `Restart` and `reversed(Range)`, which the compiler itself reads; found where the prelude is published.
    pub stride: Option<StructId>,
    pub restart: Option<StructId>,
    pub range_reversal: Option<FnId>,
    /// The prelude's graph domains ([ADR-0206]), which the compiler constructs, indexes and iterates.
    pub domains: Option<Domains>,
    /// The packages the program's modules belong to; `None` for modules that carry no package graph.
    pub packages: Option<std::sync::Arc<crate::package::Packages>>,
    pub range: StructId,
    pub caps: StructId,
    pub utf8_error: StructId,
    pub fault: StructId,
    pub option: EnumId,
    pub result: EnumId,
    pub parse_error: EnumId,
    pub fs_error: EnumId,
    pub desc: EnumId,
    pub fault_kind: EnumId,
    resource_shapes: Shapes,
    capability_shapes: Shapes,
    function_shapes: Shapes,
    unbounded_shapes: UnboundedShapes,
    trait_tables: traits::TableCache,
    storage: WorldStorage,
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
        SiteStorage::prepare_drop(meter, &self.fn_sites)?;
        meter.work(1)?;
        for info in &self.consts {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for _ in &self.tests {
            TestInfo::prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.interfaces {
            info.prepare_drop(meter)?;
        }
        meter.work(1)?;
        for info in &self.conformances {
            info.prepare_drop(meter)?;
        }
        MapStorage::prepare_drop(meter, &self.prelude_values)?;
        MapStorage::prepare_drop(meter, &self.prelude_fns)?;
        self.resource_shapes.prepare_drop(meter)?;
        self.capability_shapes.prepare_drop(meter)?;
        self.function_shapes.prepare_drop(meter)?;
        self.unbounded_shapes.prepare_drop(meter)?;
        self.trait_tables.prepare_drop(meter)?;
        WorldStorage::prepare_drop(meter)?;
        Ok(())
    }

    /// Whether a call's parameter is `read`: the caller keeps the argument.
    pub fn param_is_read(&self, target: &CallTarget, param: usize) -> bool {
        match target {
            CallTarget::Fn(id) => self
                .fn_info(*id)
                .params
                .get(param)
                .is_some_and(|param| param.read),
            CallTarget::Builtin(id) => param == 0 && self.builtin(*id).written.first_read,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => self.interface_info(*interface).requirements[*requirement as usize]
                .params
                .get(param)
                .is_some_and(|param| param.read),
            CallTarget::StructCtor(_)
            | CallTarget::StructUpdate(_)
            | CallTarget::Variant(..)
            | CallTarget::Value => false,
        }
    }

    pub fn is_resource(&self, ty: &Ty) -> bool {
        self.resource_of(ty).is_some()
    }

    pub fn resource_of(&self, ty: &Ty) -> Option<StructId> {
        match ty {
            Ty::Struct(id, _) if self.struct_info(*id).resource => Some(*id),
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
                    .is_some_and(|owner| self.struct_info(owner).close == Some(Close::Fn(id)))
        })
    }

    pub fn is_linear(&self, from: ModuleId, ty: &Ty, bounds: &[TraitSet]) -> bool {
        !traits::holds_from_ordinary(self, from, ty, Trait::Copy, bounds)
    }

    pub(crate) fn trait_table_entries(&self) -> usize {
        self.trait_tables.entries()
    }

    pub(super) fn trait_tables(&self) -> &traits::TableCache {
        &self.trait_tables
    }

    /// Whether a non-linear value of `ty` can reach a channel, so its release is observable ([ADR-0209]).
    pub fn cleanup_hold(&self, ty: &Ty) -> CleanupHold {
        let mut seen = HashSet::new();
        self.hold_in(ty, &mut seen)
    }

    fn hold_all<'ty>(
        &self,
        parts: impl IntoIterator<Item = &'ty Ty>,
        seen: &mut HashSet<(bool, u32)>,
    ) -> CleanupHold {
        parts.into_iter().fold(CleanupHold::None, |held, part| {
            held.max(self.hold_in(part, seen))
        })
    }

    fn hold_in(&self, ty: &Ty, seen: &mut HashSet<(bool, u32)>) -> CleanupHold {
        match ty {
            Ty::Chan(_) => CleanupHold::Lexical,
            Ty::Fn(..) | Ty::Param(_) | Ty::Var(_) => CleanupHold::Tested,
            Ty::Tuple(items) => self.hold_all(items, seen),
            Ty::List(item) | Ty::Set(item) | Ty::Deque(item) | Ty::Heap(item) => {
                self.hold_in(item, seen)
            }
            Ty::Map(key, value) => self.hold_in(key, seen).max(self.hold_in(value, seen)),
            Ty::Struct(id, args) => {
                let held = self.hold_all(args, seen);
                if !seen.insert((true, id.0)) {
                    return held;
                }
                let fields: Vec<Ty> = self
                    .struct_info(*id)
                    .fields
                    .iter()
                    .map(|(_, field)| field.instantiate(args))
                    .collect();
                held.max(self.hold_all(&fields, seen))
            }
            Ty::Enum(id, args) => {
                let held = self.hold_all(args, seen);
                if !seen.insert((false, id.0)) {
                    return held;
                }
                let payloads: Vec<Ty> = self
                    .enum_info(*id)
                    .variants
                    .iter()
                    .flat_map(|(_, payload)| payload.iter().map(|part| part.instantiate(args)))
                    .collect();
                held.max(self.hold_all(&payloads, seen))
            }
            Ty::Task(_)
            | Ty::Int
            | Ty::Float
            | Ty::Fixed(_)
            | Ty::Raw(_)
            | Ty::Bool
            | Ty::Str
            | Ty::Bytes
            | Ty::Never
            | Ty::Error => CleanupHold::None,
        }
    }

    pub(super) fn is_linear_in(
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

    pub fn builtin(&self, id: BuiltinId) -> &'static FunctionRow {
        self.builtins[id.0 as usize].row()
    }

    pub fn module(&self, id: ModuleId) -> &ModuleInfo {
        &self.modules[id.0 as usize]
    }

    /// Searches only the compiler-owned block, because this answers on every `Name.member`.
    /// `fs.Error` is in that block but belongs to `fs`.
    pub fn prelude_enum(&self, name: &str) -> Option<EnumId> {
        self.enums[..PRELUDE_ENUMS]
            .iter()
            .position(|info| info.module == ModuleId(0) && info.name == name)
            .map(|index| EnumId(index as u32))
    }

    /// The compiler-owned structs a type name means in every module.
    pub fn prelude_struct(&self, name: &str) -> Option<StructId> {
        match capabilities::standard_nominal(name) {
            Some(TypeDef::Struct(id)) => Some(id),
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

    pub(in crate::check) fn builtin_param_bounds_in(
        &self,
        id: BuiltinId,
        budget: &dyn Budget,
    ) -> Result<Vec<TraitSet>, CompilerError> {
        budget.work(1)?;
        let info = self.builtin(id);
        budget.work(1)?;
        budget.nodes(1)?;
        let mut param_bounds = RetirementPermit::new(budget, 1)?
            .create(Vec::new)
            .into_inner();
        let mut capacity = 0;
        for _ in 0..info.generics {
            budget.work(1)?;
            let bounds = TraitSet::new_in(budget)?;
            reserve_next(budget, &mut param_bounds, &mut capacity)?;
            budget.work(1)?;
            param_bounds.push(bounds);
        }
        budget.work(1)?;
        for &(index, wanted) in &info.bounds {
            budget.work(2)?;
            if let Some(slot) = param_bounds.get_mut(index as usize) {
                let closed = traits::close_in(budget, &[wanted])?;
                let copied = (|| {
                    for value in &closed {
                        budget.work(1)?;
                        slot.insert_in(budget, *value)?;
                    }
                    Ok(())
                })();
                retire::finish(budget, closed, copied)?;
            }
        }
        budget.poll()?;
        Ok(param_bounds)
    }

    pub fn bare_variants(&self, module: ModuleId, name: &str) -> Vec<(EnumId, u32)> {
        if self.is_prelude_builtin(name) {
            return Vec::new();
        }
        let mut found = self.modules[module.0 as usize]
            .variants
            .get(name)
            .cloned()
            .unwrap_or_default();
        // An enum imported by name is in scope the way a local one is ([ADR-0093]).
        for def in self.modules[module.0 as usize].types.values() {
            let TypeDef::Enum(id) = def else { continue };
            let info = self.enum_info(*id);
            if info.module == module || info.opaque {
                continue;
            }
            if let Some(index) = info
                .variants
                .iter()
                .position(|(variant, _)| variant == name)
            {
                found.push((*id, index as u32));
            }
        }
        if let Some(ValueDef::Variant(enumeration, variant)) = self.prelude_values.get(name) {
            let info = self.enum_info(*enumeration);
            if !info.opaque || info.module == module {
                found.push((*enumeration, *variant));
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

    /// A built-in conversion or constructor such as `Int` or `List`, which no variant may take ([ADR-0221]).
    pub fn is_prelude_builtin(&self, name: &str) -> bool {
        matches!(self.prelude_values.get(name), Some(ValueDef::Builtins(set)) if !set.is_empty())
    }

    pub fn option_of(&self, ty: Ty) -> Ty {
        Ty::Enum(self.option, vec![ty])
    }

    pub fn result_of(&self, ok: Ty, err: Ty) -> Ty {
        Ty::Enum(self.result, vec![ok, err])
    }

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
    pub(super) fn row_admits_in(
        &self,
        budget: &dyn Budget,
        row: &EffectRow,
        effect: effects::EffectId,
    ) -> Result<bool, CompilerError> {
        for &allowed in row.effects() {
            if self.effects.covers_in(budget, allowed, effect)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn builtin_row_in(
        &self,
        budget: &dyn Budget,
        builtin: &FunctionRow,
    ) -> Result<EffectRow, CompilerError> {
        let mut set = EffectSet::new_in(budget)?;
        for path in &builtin.written.effects {
            budget.work(1)?;
            if let Some(effect) = self.effects.lookup_in(budget, path)? {
                set.insert_in(budget, effect)?;
            }
        }
        let row = self.declared_row_in(budget, &set);
        set.retire_in(budget)?;
        row
    }

    pub fn public_prelude_type(&self, name: &str) -> Option<TypeDef> {
        self.prelude_module
            .and_then(|prelude| self.declared_type(prelude, name))
            .filter(|def| self.type_is_pub(*def))
    }

    pub fn is_range_reversal(&self, id: FnId) -> bool {
        self.range_reversal == Some(id)
    }

    pub fn stride(&self) -> Option<StructId> {
        self.stride
    }

    /// The module the program loaded for a standard source, if it imports it.
    pub(crate) fn standard_module(
        &self,
        source: &'static crate::standard::StandardSource,
    ) -> Option<ModuleId> {
        let at = crate::standard::MODULES
            .iter()
            .position(|known| std::ptr::eq(*known, source))?;
        self.standard_modules[at]
    }

    pub fn is_prelude(&self, module: ModuleId) -> bool {
        self.prelude_module == Some(module)
    }

    /// Whether the compiler supplied `module` from its standard sources: the prelude or a standard module written in Wizzy.
    pub fn is_standard_module(&self, module: ModuleId) -> bool {
        self.is_prelude(module) || self.standard_modules.contains(&Some(module))
    }

    fn prepare_unsettle_trait_tables_with<M: Producer>(
        &mut self,
        meter: &M,
    ) -> Result<PreparedTraitTableUnsettle, M::Error> {
        if !self.trait_tables.is_settled() {
            meter.poll()?;
            return Ok(PreparedTraitTableUnsettle(None));
        }
        let trait_tables = traits::TableCache::unsettled(meter)?;
        self.trait_tables.prepare_drop(meter)?;
        meter.poll()?;
        Ok(PreparedTraitTableUnsettle(Some(trait_tables)))
    }

    fn commit_unsettle_trait_tables(&mut self, prepared: PreparedTraitTableUnsettle) {
        if let Some(trait_tables) = prepared.0 {
            self.trait_tables = trait_tables;
        }
    }
}

impl fmt::Debug for World {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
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
            .field("standard_modules", &self.standard_modules)
            .field("json_module", &self.json_module)
            .field("range", &self.range)
            .field("caps", &self.caps)
            .field("utf8_error", &self.utf8_error)
            .field("fault", &self.fault)
            .field("option", &self.option)
            .field("result", &self.result)
            .field("parse_error", &self.parse_error)
            .field("fs_error", &self.fs_error)
            .field("desc", &self.desc)
            .field("fault_kind", &self.fault_kind)
            .field("resource_shapes", &self.resource_shapes)
            .field("capability_shapes", &self.capability_shapes)
            .field("function_shapes", &self.function_shapes)
            .finish_non_exhaustive()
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

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

pub struct ModuleInfo {
    pub name: String,
    pub types: HashMap<String, TypeDef>,
    pub values: HashMap<String, ValueDef>,
    pub variants: HashMap<String, Vec<(EnumId, u32)>>,
    pub imports: HashMap<String, ModuleId>,
    /// Names an unresolved import would have bound, kept out of `imports` and `types` ([ADR-0119]).
    pub marked_imports: HashSet<String>,
    /// Interfaces declared here or imported by name, which never sit in `types`.
    pub interfaces: HashMap<String, InterfaceId>,
    storage: ModuleStorage,
}

impl ModuleInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        MapStorage::prepare_drop(meter, &self.types)?;
        MapStorage::prepare_drop(meter, &self.values)?;
        MapStorage::prepare_drop(meter, &self.variants)?;
        MapStorage::prepare_drop(meter, &self.imports)?;
        SetStorage::prepare_drop(meter, &self.marked_imports)?;
        MapStorage::prepare_drop(meter, &self.interfaces)?;
        ModuleStorage::prepare_drop(meter)
    }
}

impl fmt::Debug for ModuleInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModuleInfo")
            .field("name", &self.name)
            .field("types", &self.types)
            .field("values", &self.values)
            .field("variants", &self.variants)
            .field("imports", &self.imports)
            .field("marked_imports", &self.marked_imports)
            .field("interfaces", &self.interfaces)
            .finish_non_exhaustive()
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
    /// type ([ADR-0037] §2).
    Fns(FunctionSet),
    Const(ConstId),
    Builtins(Vec<BuiltinId>),
    Variant(EnumId, u32),
}

impl ValueDef {
    /// The function this name means, when it means exactly one.
    pub fn sole_fn(&self) -> Option<FnId> {
        match self {
            Self::Fns(set) if set.len() == 1 => Some(set[0]),
            _ => None,
        }
    }

    pub fn fns(&self) -> &[FnId] {
        match self {
            Self::Fns(set) => set,
            _ => &[],
        }
    }
}

/// How a non-linear value's release is ordered: `Lexical` holds it to its block's end, `Tested`
/// holds it there only when it reaches a channel at run time, `None` releases it whenever.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum CleanupHold {
    None,
    Tested,
    Lexical,
}

/// The prelude's `Handle`, `Link`, `Arena` and `Graph`, with the parts of their representation the
/// compiler reaches: `a[h]` is the slot `values[s]` once `slot_of` has found `s` in the domain's
/// `tag` and `marks`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Domains {
    pub handle: StructId,
    pub link: StructId,
    pub arena: StructId,
    pub graph: StructId,
    pub arena_new: FnId,
    pub graph_new: FnId,
    pub slot_of: FnId,
    pub link_slot_of: FnId,
    pub entries: FnId,
    pub tag: u32,
    pub marks: u32,
    pub values: u32,
    pub nodes: u32,
    pub links: u32,
}

impl Domains {
    pub fn constructor(&self, id: StructId) -> Option<FnId> {
        if id == self.arena {
            Some(self.arena_new)
        } else if id == self.graph {
            Some(self.graph_new)
        } else {
            None
        }
    }

    pub fn constructs(&self, id: FnId) -> bool {
        id == self.arena_new || id == self.graph_new
    }
}

#[derive(Debug)]
pub struct StructInfo {
    pub module: ModuleId,
    pub name: String,
    pub name_span: Span,
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    /// One entry per type parameter: its traits, closed under implication.
    pub bounds: Vec<TraitSet>,
    pub fields: Vec<(String, Ty)>,
    pub public: bool,
    pub opaque: bool,
    pub resource: bool,
    /// A component's instance or resource, which stays on the task that created it ([ADR-0196]).
    pub task_bound: bool,
    /// Built by the compiler for a foreign declaration rather than written ([ADR-0229]).
    pub generated: bool,
    pub sealed: Sealed,
    /// The `close` a resource is abandoned to when a path leaves without consuming it.
    pub close: Option<Close>,
    pub span: Span,
}

impl StructInfo {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        prepare_field_vector_drop(&self.fields, meter)
    }
}

#[derive(Debug)]
pub struct EnumInfo {
    pub module: ModuleId,
    pub name: String,
    pub name_span: Span,
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub variants: Vec<(String, Vec<Ty>)>,
    /// Each variant's payload labels, in variant order; empty when no variant is labeled.
    pub labels: Vec<Vec<String>>,
    pub public: bool,
    pub opaque: bool,
    pub span: Span,
}

impl EnumInfo {
    pub fn variant(&self, name: &str) -> Option<u32> {
        self.variants
            .iter()
            .position(|(variant, _)| variant == name)
            .map(|index| index as u32)
    }

    pub fn variant_labels(&self, variant: u32) -> &[String] {
        self.labels.get(variant as usize).map_or(&[], Vec::as_slice)
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        prepare_texts_drop(&self.generic_names, meter)?;
        prepare_bounds_drop(&self.bounds, meter)?;
        prepare_variant_vector_drop(&self.variants, meter)?;
        for labels in &self.labels {
            prepare_texts_drop(labels, meter)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct FnInfo {
    pub module: ModuleId,
    pub site: ast::ItemId,
    pub name: String,
    pub name_span: Span,
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    /// Its interface bounds in order, each a dictionary it takes; an implementation's begin with its conformance's.
    pub witnesses: Vec<BoundWitness>,
    /// The conformance whose `conform` block declares it.
    pub conformance: Option<ConformanceId>,
    pub params: Vec<ParamSig>,
    pub return_type: Ty,
    /// What the `uses` clause claims, resolved.
    pub declared_effects: EffectSet,
    pub uses_span: Option<Span>,
    /// Where a machine-written `uses` clause is inserted or replaced from.
    pub signature_end: u32,
    /// Parameters of function type: bare `fn` in parameter position is effect-polymorphic.
    pub effect_params: Vec<u32>,
    pub body: ast::ExprId,
    pub public: bool,
    pub span: Span,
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
        prepare_param_vector_drop(&self.params, meter)?;
        prepare_ty_drop(&self.return_type, meter)?;
        self.declared_effects.prepare_drop(meter)?;
        meter.work(1)?;
        meter.work(self.effect_params.len())
    }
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
    /// Only a `fn`-typed parameter is ever asked ([escape](super::escape)).
    pub nonescaping: bool,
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

#[derive(Debug)]
pub struct ConstInfo {
    pub module: ModuleId,
    pub name: String,
    pub name_span: Span,
    pub docs: String,
    pub annotation: Option<Ty>,
    pub value: ast::ExprId,
    pub public: bool,
    pub span: Span,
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

#[derive(Debug)]
pub struct TestInfo {
    pub module: ModuleId,
    pub name: String,
    pub body: ast::ExprId,
    pub span: Span,
}

impl TestInfo {
    fn prepare_drop<M: Materializer>(meter: &M) -> Result<(), M::Error> {
        meter.work(2)
    }
}

#[derive(Debug)]
pub(super) enum SignatureTypeCheck {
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
        names: Vec<String>,
        owner: String,
        span: Span,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReceiverUse {
    Any,
    Read,
    Inout,
}

impl ReceiverUse {
    pub(super) fn accepts(self, inout: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Read => !inout,
            Self::Inout => inout,
        }
    }
}

struct PreparedTraitTableUnsettle(Option<traits::TableCache>);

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

pub fn mode_prefix(inout: bool, read: bool) -> &'static str {
    if inout {
        "inout "
    } else if read {
        "read "
    } else {
        ""
    }
}

/// Whether a key is one [`key_of`] invented, rather than one somebody wrote.
pub fn is_anonymous(key: &str) -> bool {
    key.starts_with('\0')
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

fn joined_text<M: Producer>(meter: &M, parts: &[&str]) -> Result<String, M::Error> {
    let mut text = materialize::text(meter, "")?;
    let mut capacity = 0;
    for part in parts {
        meter.work(1)?;
        meter.append(&mut text, &mut capacity, part)?;
    }
    Ok(text)
}

fn dotted_text<M: Producer>(meter: &M, segments: &[String]) -> Result<String, M::Error> {
    let mut text = materialize::text(meter, "")?;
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

fn prepare_ty_vector_drop<M: Materializer>(values: &[Ty], meter: &M) -> Result<(), M::Error> {
    meter.work(1)?;
    for value in values {
        prepare_ty_drop(value, meter)?;
    }
    Ok(())
}

fn copy_ty_for_world<M: materialize::WorldProducer>(ty: &Ty, meter: &M) -> Result<Ty, M::Error> {
    use materialize::{function, leaf, map, nominal, tuple, unary};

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
        Ty::Fn(params, return_type, row) => function(
            meter,
            copy_ty_vector(params, meter)?,
            copy_ty_for_world(return_type, meter)?,
            row.clone(),
        ),
        Ty::Task(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Task),
        Ty::Chan(value) => unary(meter, copy_ty_for_world(value, meter)?, Ty::Chan),
        Ty::Struct(id, args) => nominal(meter, *id, copy_ty_vector(args, meter)?, Ty::Struct),
        Ty::Enum(id, args) => nominal(meter, *id, copy_ty_vector(args, meter)?, Ty::Enum),
    }
}

fn copy_ty_vector<M: materialize::WorldProducer>(
    values: &[Ty],
    meter: &M,
) -> Result<Vec<Ty>, M::Error> {
    let mut types = materialize::vector(meter)?;
    meter.grow(&mut types, &mut 0, values.len())?;
    for value in values {
        types.push(copy_ty_for_world(value, meter)?);
    }
    Ok(types)
}

fn copy_bounds_for_world<M: Producer>(
    values: &[TraitSet],
    meter: &M,
) -> Result<Vec<TraitSet>, M::Error> {
    let mut bounds = materialize::vector(meter)?;
    meter.grow(&mut bounds, &mut 0, values.len())?;
    for value in values {
        bounds.push(value.copy_with(meter)?);
    }
    Ok(bounds)
}

fn copy_names_for_world<M: Producer>(
    values: &[String],
    meter: &M,
) -> Result<Vec<String>, M::Error> {
    let mut names = materialize::vector(meter)?;
    meter.grow(&mut names, &mut 0, values.len())?;
    for value in values {
        names.push(materialize::text_record(meter, value)?);
    }
    Ok(names)
}
