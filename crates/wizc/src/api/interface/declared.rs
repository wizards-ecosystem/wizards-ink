use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

use crate::RootDatabase;
use crate::ast;
use crate::check::effects::EffectId;
use crate::check::traits::TraitSet;
use crate::check::types::{ConformanceId, Row, Ty, TypeNames, display};
use crate::check::world::{BoundWitness, EnumInfo, Head, StructInfo, World};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Severity;
use crate::docgen::{self, Entry, Origin, Visibility};
use crate::fmt::FormatError;
use crate::project::ModuleData;
use wizexec::sha256::sha256_hex;
use wizir::ids::{FnId, ItemId, ModuleId};
use wizir::language::std_modules;
use wizir::span::Span;

use super::super::authority_transition::nominal_authorities;
use super::{
    DefHash, InterfaceError, NominalAuthority, ProgramView, RetireWithRequest, SCHEME, Session,
};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub(super) struct Nominal {
    module: String,
    name: String,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Calls {
    Forwarded,
    Open,
    Uses(Vec<Nominal>),
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Shape {
    Atom(Ty),
    Of(&'static str, Vec<Self>),
    Fn(Vec<Self>, Box<Self>, Calls),
    Named(Nominal, Vec<Self>),
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Param {
    label: Option<String>,
    inout: bool,
    read: bool,
    transfer: bool,
    ty: Shape,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Requirement {
    name: String,
    params: Vec<Param>,
    returned: Shape,
    ceiling: Vec<Nominal>,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Variant {
    name: String,
    labels: Vec<String>,
    external_labels: Vec<String>,
    payload: Vec<Shape>,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Body {
    Hidden,
    Fn { params: Vec<Param>, returned: Shape },
    Fields(Vec<(String, String, Shape)>),
    Variants(Vec<Variant>),
    Requirements(Vec<Requirement>),
    Value(Shape),
}

#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct Bound {
    traits: Vec<&'static str>,
    interfaces: Vec<(Nominal, Vec<Shape>)>,
}

impl Bound {
    pub(super) fn within(&self, other: &Self) -> bool {
        self.traits.iter().all(|name| other.traits.contains(name))
            && self
                .interfaces
                .iter()
                .all(|interface| other.interfaces.contains(interface))
    }
}

pub(super) struct Declared {
    pub module: String,
    pub kind: &'static str,
    pub name: String,
    identity: String,
    pub public: bool,
    pub signature: String,
    pub body: Body,
    pub bounds: Vec<Bound>,
    pub defaults: Vec<Option<String>>,
    pub uses: Option<Vec<String>>,
    pub ceiling: Option<Vec<NominalAuthority>>,
    pub fip: Option<bool>,
    pub inferred: Vec<String>,
    pub ground: Vec<NominalAuthority>,
    pub unknown: bool,
    pub forwards: bool,
    pub resolved: Vec<usize>,
    pub hash: DefHash,
    pub function: Option<FnId>,
}

pub(super) type Key<'declared> = (&'declared str, &'static str, &'declared str);

impl Declared {
    pub(super) fn key(&self) -> Key<'_> {
        (&self.module, self.kind, &self.identity)
    }

    pub(super) fn receiver(&self) -> Option<&Shape> {
        match &self.body {
            Body::Fn { params, .. } => params.first().map(|param| &param.ty),
            _ => None,
        }
    }

    pub(super) fn retire(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        self.ceiling.retire_with_request(request)?;
        self.ground.retire_with_request(request)?;
        Ok(())
    }
}

pub(super) fn retire_all(
    request: &CompilerRequest,
    declared: Vec<Declared>,
) -> Result<(), CompilerError> {
    for declaration in declared {
        declaration.retire(request)?;
    }
    Ok(())
}

pub(super) fn body_text(body: &Body) -> String {
    let mut out = String::new();
    body.encode(&mut out);
    out
}

impl Body {
    fn encode(&self, out: &mut String) {
        let params = |out: &mut String, params: &[Param]| {
            out.push('(');
            for (index, param) in params.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                if let Some(label) = &param.label {
                    let _ = write!(out, "{label}: ");
                }
                if param.inout {
                    out.push_str("inout ");
                }
                if param.read {
                    out.push_str("read ");
                }
                if param.transfer {
                    out.push_str("transfer ");
                }
                param.ty.encode(&[], out);
            }
            out.push(')');
        };
        match self {
            Self::Hidden => {}
            Self::Fn {
                params: list,
                returned,
            } => {
                params(out, list);
                out.push_str(" -> ");
                returned.encode(&[], out);
            }
            Self::Fields(fields) => {
                for (name, external, ty) in fields {
                    let _ = write!(out, "{name}: ");
                    ty.encode(&[], out);
                    if external != name {
                        let _ = write!(out, " as {external:?}");
                    }
                    out.push_str("; ");
                }
            }
            Self::Variants(variants) => {
                for variant in variants {
                    let _ = write!(out, "{}", variant.name);
                    if !variant.payload.is_empty() {
                        out.push('(');
                        for (index, ty) in variant.payload.iter().enumerate() {
                            if let Some(label) = variant.labels.get(index) {
                                let _ = write!(out, "{label}: ");
                            }
                            ty.encode(&[], out);
                            if let Some(external) = variant.external_labels.get(index)
                                && variant.labels.get(index) != Some(external)
                            {
                                let _ = write!(out, " as {external:?}");
                            }
                            out.push_str(", ");
                        }
                        out.push(')');
                    }
                    out.push_str("; ");
                }
            }
            Self::Requirements(requirements) => {
                for requirement in requirements {
                    let _ = write!(out, "fn {}", requirement.name);
                    params(out, &requirement.params);
                    out.push_str(" -> ");
                    requirement.returned.encode(&[], out);
                    for effect in &requirement.ceiling {
                        let _ = write!(out, " uses {}.{}", effect.module, effect.name);
                    }
                    out.push_str("; ");
                }
            }
            Self::Value(ty) => ty.encode(&[], out),
        }
    }
}

struct Unnamed;

#[expect(
    clippy::unnecessary_literal_bound,
    reason = "the trait lends a name from its owner, and a leaf type has none"
)]
impl TypeNames for Unnamed {
    fn struct_name(&self, _: wizir::ids::StructId) -> &str {
        ""
    }

    fn enum_name(&self, _: wizir::ids::EnumId) -> &str {
        ""
    }

    fn effect_path(&self, _: EffectId) -> &str {
        ""
    }
}

impl Shape {
    fn encode(&self, names: &[String], out: &mut String) {
        let list = |out: &mut String, items: &[Self]| {
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                item.encode(names, out);
            }
        };
        match self {
            Self::Atom(Ty::Param(index)) => match names.get(*index as usize) {
                Some(name) => out.push_str(name),
                None => {
                    let _ = write!(out, "_{index}");
                }
            },
            Self::Atom(ty) => out.push_str(&display(ty, &Unnamed)),
            Self::Of("tuple", items) => {
                out.push('(');
                list(out, items);
                out.push(')');
            }
            Self::Of(tag, items) => {
                let _ = write!(out, "{tag}<");
                list(out, items);
                out.push('>');
            }
            Self::Fn(params, returned, calls) => {
                out.push_str("fn(");
                list(out, params);
                out.push_str(") -> ");
                returned.encode(names, out);
                match calls {
                    Calls::Forwarded => out.push_str(" uses *"),
                    Calls::Open => out.push_str(" uses ?"),
                    Calls::Uses(effects) => {
                        for effect in effects {
                            let _ = write!(out, " uses {}.{}", effect.module, effect.name);
                        }
                    }
                }
            }
            Self::Named(nominal, args) => {
                let _ = write!(out, "{}.{}", nominal.module, nominal.name);
                if !args.is_empty() {
                    out.push('<');
                    list(out, args);
                    out.push('>');
                }
            }
        }
    }
}

struct Shaped {
    public: bool,
    signature: Option<String>,
    body: Body,
    bounds: Vec<Bound>,
    defaults: Vec<Option<String>>,
}

/// Interned across both revisions of one comparison. The ids never leave it.
#[derive(Default)]
pub(super) struct Targets {
    names: HashMap<Nominal, usize>,
    functions: HashMap<usize, FnId>,
}

impl Targets {
    pub(super) fn function_names(&self) -> HashMap<usize, (&str, &str, FnId)> {
        self.names
            .iter()
            .filter_map(|(name, id)| {
                let function_id = *self.functions.get(id)?;
                let (function, _) = name.name.split_once('(')?;
                Some((*id, (name.module.as_str(), function, function_id)))
            })
            .collect()
    }

    fn intern(&mut self, meter: &dyn Budget, name: Nominal) -> Result<usize, CompilerError> {
        let bytes = name.module.len() as u64 + name.name.len() as u64;
        meter.lookup(bytes)?;
        let next = self.names.len();
        match self.names.entry(name) {
            std::collections::hash_map::Entry::Occupied(entry) => Ok(*entry.get()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                meter.nodes(1)?;
                meter.storage(bytes)?;
                entry.insert(next);
                Ok(next)
            }
        }
    }
}

struct Reader<'session> {
    session: &'session Session,
    request: &'session CompilerRequest,
    world: &'session World,
    view: ProgramView<'session>,
    database: RootDatabase,
    function_targets: HashMap<u32, usize>,
    foreign_hashes: HashMap<Span, DefHash>,
}

pub(super) fn read(
    session: &Session,
    request: &CompilerRequest,
    side: &'static str,
    mut targets: Option<&mut Targets>,
) -> Result<Vec<Declared>, InterfaceError> {
    let found = session.diagnostics_with_request(request)?;
    let errors = found
        .iter()
        .filter(|entry| entry.diagnostic.severity == Severity::Error)
        .count();
    found.retire_with_request(request)?;
    if errors != 0 {
        return Err(InterfaceError::Invalid { side, errors });
    }
    let world = &session.checked.world;
    let meter = request.control();
    meter.work(
        (world.structs.len()
            + world.enums.len()
            + world.interfaces.len()
            + world.fns.len()
            + world.consts.len()
            + world.conformances.len()) as u64
            + 1,
    )?;
    request.poll()?;
    let mut reader = Reader {
        session,
        request,
        world,
        view: ProgramView::new(&session.modules, &session.checked),
        database: RootDatabase::default(),
        function_targets: HashMap::new(),
        foreign_hashes: HashMap::new(),
    };
    let mut documented: HashMap<String, Vec<Entry>> =
        docgen::collect(session, Visibility::IncludingPrivate)
            .into_iter()
            .map(|module| (module.name, module.items))
            .collect();
    request.poll()?;
    let mut conformances: HashMap<usize, Vec<ConformanceId>> = HashMap::new();
    for (position, info) in world.conformances.iter().enumerate() {
        let Some(index) = (info.module.0 as usize).checked_sub(std_modules()) else {
            continue;
        };
        conformances
            .entry(index)
            .or_default()
            .push(ConformanceId(position as u32));
    }
    let mut functions: HashMap<ModuleId, Vec<u32>> = HashMap::new();
    if targets.is_some() {
        for (position, info) in world.fns.iter().enumerate() {
            functions
                .entry(info.module)
                .or_default()
                .push(position as u32);
        }
    }
    let mut declared = Vec::new();
    for (index, data) in session.modules.iter().enumerate() {
        request.poll()?;
        reader.foreign_hashes.clear();
        let id = ModuleId((index + std_modules()) as u32);
        if world.is_standard_module(id) {
            continue;
        }
        let module_functions = functions.get(&id).map_or(&[][..], Vec::as_slice);
        let mut resolved = match targets.as_deref_mut() {
            Some(names) => reader.resolved_by_function(id, module_functions, names)?,
            None => HashMap::new(),
        };
        for entry in documented.remove(&data.name).unwrap_or_default() {
            let resolved = match entry.origin {
                Origin::Fn(function) => resolved.remove(&function.0).unwrap_or_default(),
                _ => Vec::new(),
            };
            declared.push(reader.entry(data, entry, resolved)?);
        }
        for item in data.ast().written_items() {
            if let ast::Item::Effect(effect) = item {
                declared.push(reader.effect(data, effect)?);
            }
        }
        for &conformance in conformances.get(&index).into_iter().flatten() {
            declared.extend(reader.conformance(data, conformance)?);
        }
    }
    Ok(declared)
}

impl Reader<'_> {
    fn nominal(&self, module: ModuleId, name: &str) -> Nominal {
        Nominal {
            module: self.world.module(module).name.clone(),
            name: name.to_string(),
        }
    }

    fn effect_identity(&self, id: EffectId) -> Nominal {
        let effects = &self.world.effects;
        let module = effects
            .declaration_owner(id)
            .map_or("std", |(module, _)| self.world.module(module).name.as_str());
        Nominal {
            module: module.to_string(),
            name: effects.path(id).to_string(),
        }
    }

    fn shape(&self, ty: &Ty) -> Shape {
        let all = |items: &[Ty]| items.iter().map(|item| self.shape(item)).collect();
        let one = |tag, item: &Ty| Shape::Of(tag, vec![self.shape(item)]);
        match ty {
            Ty::Tuple(items) => Shape::Of("tuple", all(items)),
            Ty::List(item) => one("List", item),
            Ty::Set(item) => one("Set", item),
            Ty::Deque(item) => one("Deque", item),
            Ty::Heap(item) => one("Heap", item),
            Ty::Task(item) => one("Task", item),
            Ty::Chan(item) => one("Chan", item),
            Ty::Map(key, value) => Shape::Of("Map", vec![self.shape(key), self.shape(value)]),
            Ty::Fn(params, returned, row) => Shape::Fn(
                all(params),
                Box::new(self.shape(returned)),
                match row {
                    Row::Forwarded => Calls::Forwarded,
                    Row::Var(_) => Calls::Open,
                    Row::Uses(row) => {
                        let mut effects: Vec<Nominal> = row
                            .effects()
                            .iter()
                            .map(|&id| self.effect_identity(id))
                            .collect();
                        effects.sort_unstable();
                        Calls::Uses(effects)
                    }
                },
            ),
            Ty::Struct(id, args) => {
                let info = self.world.struct_info(*id);
                Shape::Named(self.nominal(info.module, &info.name), all(args))
            }
            Ty::Enum(id, args) => {
                let info = self.world.enum_info(*id);
                Shape::Named(self.nominal(info.module, &info.name), all(args))
            }
            leaf => Shape::Atom(leaf.clone()),
        }
    }

    fn params(&self, params: &[crate::check::world::ParamSig]) -> Vec<Param> {
        params
            .iter()
            .map(|param| Param {
                label: param.label.clone(),
                inout: param.inout,
                read: param.read,
                transfer: param.transfer,
                ty: self.shape(&param.ty),
            })
            .collect()
    }

    fn ceiling(&self, set: &crate::check::effects::EffectSet) -> Vec<Nominal> {
        let mut effects: Vec<Nominal> = self
            .world
            .effects
            .canonical(set)
            .iter()
            .map(|id| self.effect_identity(id))
            .collect();
        effects.sort_unstable();
        effects
    }

    fn bounds(&self, count: u32, bounds: &[TraitSet], witnesses: &[BoundWitness]) -> Vec<Bound> {
        (0..count as usize)
            .map(|index| Bound {
                traits: bounds
                    .get(index)
                    .into_iter()
                    .flatten()
                    .map(|bound| bound.name())
                    .collect(),
                interfaces: witnesses
                    .iter()
                    .filter(|witness| witness.param as usize == index)
                    .map(|witness| {
                        let interface = self.world.interface_info(witness.interface);
                        (
                            self.nominal(interface.module, &interface.name),
                            witness.args.iter().map(|arg| self.shape(arg)).collect(),
                        )
                    })
                    .collect(),
            })
            .collect()
    }

    fn canonical(
        &self,
        data: &ModuleData,
        name: &str,
        text: &str,
    ) -> Result<String, InterfaceError> {
        let formatted = match crate::fmt::format_file_with_request(
            self.request,
            &self.database,
            &data.path,
            text,
            data.level(),
        ) {
            Ok(formatted) => formatted,
            Err(FormatError::Compiler(error)) => return Err(error.into()),
            Err(FormatError::Diagnostics(_)) => {
                return Err(InterfaceError::Unformattable {
                    module: data.name.clone(),
                    name: name.to_string(),
                });
            }
        };
        self.request
            .control()
            .work(formatted.len() as u64 / 64 + 1)?;
        Ok(formatted)
    }

    fn hash(&self, data: &ModuleData, name: &str, span: Span) -> Result<DefHash, InterfaceError> {
        let formatted = self.canonical(data, name, span.text(&data.source))?;
        Ok(DefHash {
            scheme: SCHEME,
            sha256: sha256_hex(formatted.as_bytes()),
        })
    }

    fn fields(&self, data: &ModuleData, info: &StructInfo) -> Result<Body, InterfaceError> {
        let Some(ast::Item::Struct(source)) = info
            .item
            .and_then(|item| data.ast().items.get(item as usize))
        else {
            return Err(CompilerError::Invalidated.into());
        };
        if info.fields.len() != source.fields.len()
            || info
                .fields
                .iter()
                .zip(&source.fields)
                .any(|((name, _), field)| name != &field.name.text)
        {
            return Err(CompilerError::Invalidated.into());
        }
        let fields = info
            .fields
            .iter()
            .zip(&source.fields)
            .map(|((name, ty), written)| {
                (
                    name.clone(),
                    written
                        .external
                        .as_ref()
                        .map_or_else(|| name.clone(), |external| external.text.clone()),
                    self.shape(ty),
                )
            })
            .collect();
        Ok(Body::Fields(fields))
    }

    fn variants(&self, data: &ModuleData, info: &EnumInfo) -> Result<Body, InterfaceError> {
        let Some(ast::Item::Enum(source)) = info
            .item
            .and_then(|item| data.ast().items.get(item as usize))
        else {
            return Err(CompilerError::Invalidated.into());
        };
        if info.variants.len() != source.variants.len()
            || info
                .variants
                .iter()
                .zip(&source.variants)
                .any(|((name, _), variant)| name != &variant.name.text)
            || source.variants.iter().enumerate().any(|(index, variant)| {
                variant.labels.len() != variant.externals.len()
                    || variant.labels.len() != info.variant_labels(index as u32).len()
            })
        {
            return Err(CompilerError::Invalidated.into());
        }
        let variants = info
            .variants
            .iter()
            .enumerate()
            .map(|(index, (name, payload))| Variant {
                name: name.clone(),
                labels: info.variant_labels(index as u32).to_vec(),
                external_labels: source.variants[index]
                    .labels
                    .iter()
                    .zip(&source.variants[index].externals)
                    .map(|(label, external)| external.as_ref().unwrap_or(label).text.clone())
                    .collect(),
                payload: payload.iter().map(|ty| self.shape(ty)).collect(),
            })
            .collect();
        Ok(Body::Variants(variants))
    }

    fn shaped(&self, data: &ModuleData, origin: Origin) -> Result<Shaped, InterfaceError> {
        let world = self.world;
        let plain = |public, body, bounds| Shaped {
            public,
            signature: None,
            body,
            bounds,
            defaults: Vec::new(),
        };
        Ok(match origin {
            Origin::Struct(id) => {
                let info = world.struct_info(id);
                let bounds = self.bounds(info.generics, &info.bounds, &[]);
                if info.opaque {
                    Shaped {
                        signature: Some(self.generics_text(&info.generic_names, &info.bounds)),
                        ..plain(info.public, Body::Hidden, bounds)
                    }
                } else {
                    plain(info.public, self.fields(data, info)?, bounds)
                }
            }
            Origin::Enum(id) => {
                let info = world.enum_info(id);
                let bounds = self.bounds(info.generics, &info.bounds, &[]);
                if info.opaque {
                    Shaped {
                        signature: Some(self.generics_text(&info.generic_names, &info.bounds)),
                        ..plain(info.public, Body::Hidden, bounds)
                    }
                } else {
                    plain(info.public, self.variants(data, info)?, bounds)
                }
            }
            Origin::Interface(id) => {
                let info = world.interface_info(id);
                let requirements = info
                    .requirements
                    .iter()
                    .map(|requirement| Requirement {
                        name: requirement.name.clone(),
                        params: self.params(&requirement.params),
                        returned: self.shape(&requirement.return_type),
                        ceiling: self.ceiling(&requirement.declared_effects),
                    })
                    .collect();
                let bounds = self.bounds(info.generics, &info.bounds, &[]);
                plain(info.public, Body::Requirements(requirements), bounds)
            }
            Origin::Fn(id) => {
                let info = world.fn_info(id);
                let mut defaults = Vec::new();
                for param in &info.params {
                    defaults.push(match param.default {
                        Some(default) => {
                            let text = data.ast().expr(default).span.text(&data.source);
                            Some(self.canonical(
                                data,
                                &format!("{}(default)", info.name),
                                &format!("let default = {text}\n"),
                            )?)
                        }
                        None => None,
                    });
                }
                let body = Body::Fn {
                    params: self.params(&info.params),
                    returned: self.shape(&info.return_type),
                };
                let bounds = self.bounds(info.generics, &info.bounds, &info.witnesses);
                Shaped {
                    defaults,
                    ..plain(info.public, body, bounds)
                }
            }
            Origin::Const(id) => {
                let ty = &self.session.checked.const_tys[id.0 as usize];
                plain(
                    world.const_info(id).public,
                    Body::Value(self.shape(ty)),
                    Vec::new(),
                )
            }
        })
    }

    fn generics_text(&self, names: &[String], bounds: &[TraitSet]) -> String {
        docgen::generics_prefix(self.world, names, bounds, &[], false)
    }

    fn entry(
        &mut self,
        data: &ModuleData,
        entry: Entry,
        resolved: Vec<usize>,
    ) -> Result<Declared, InterfaceError> {
        let Shaped {
            public,
            signature,
            body,
            bounds,
            defaults,
        } = self.shaped(data, entry.origin)?;
        let world = self.world;
        let (ceiling, ground, forwards) = match entry.origin {
            Origin::Fn(id) => {
                let summary = &self.session.checked.effects.fns[id.0 as usize];
                (
                    Some(nominal_authorities(
                        self.request,
                        self.view,
                        &world.fn_info(id).declared_effects,
                    )?),
                    nominal_authorities(self.request, self.view, &summary.ground)?,
                    !summary.params.is_empty(),
                )
            }
            _ => (None, Vec::new(), false),
        };
        let item = match entry.origin {
            Origin::Struct(id) => world.struct_info(id).item,
            Origin::Fn(id) => match world.fn_info(id).site {
                ItemId::Item(item) => Some(item),
                ItemId::Main => None,
            },
            Origin::Const(id) => Some(world.const_info(id).item),
            Origin::Enum(_) | Origin::Interface(_) => None,
        };
        let source = item.and_then(|item| data.ast().wrapped_by(item as usize).map(|def| def.span));
        let hash = if let Some(source) = source {
            if let Some(hash) = self.foreign_hashes.get(&source) {
                hash.clone()
            } else {
                let hash = self.hash(data, &entry.name, source)?;
                self.foreign_hashes.insert(source, hash.clone());
                hash
            }
        } else {
            self.hash(data, &entry.name, entry.span)?
        };
        Ok(Declared {
            module: data.name.clone(),
            kind: entry.kind,
            identity: entry.name.clone(),
            name: entry.name,
            public,
            signature: signature.unwrap_or(entry.signature),
            body,
            bounds,
            defaults,
            uses: matches!(entry.origin, Origin::Fn(_)).then(|| entry.declared.unwrap_or_default()),
            ceiling,
            fip: entry.fip,
            inferred: entry.inferred,
            ground,
            unknown: entry.unknown,
            forwards,
            resolved,
            hash,
            function: match entry.origin {
                Origin::Fn(id) => Some(id),
                _ => None,
            },
        })
    }

    fn effect(
        &self,
        data: &ModuleData,
        effect: &ast::EffectDef,
    ) -> Result<Declared, InterfaceError> {
        let name = effect
            .path
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join(".");
        let hash = self.hash(data, &name, effect.span)?;
        Ok(Declared {
            module: data.name.clone(),
            kind: "effect",
            identity: name.clone(),
            name,
            public: effect.public,
            signature: String::new(),
            body: Body::Hidden,
            bounds: Vec::new(),
            defaults: Vec::new(),
            uses: None,
            ceiling: None,
            fip: None,
            inferred: Vec::new(),
            ground: Vec::new(),
            unknown: false,
            forwards: false,
            resolved: Vec::new(),
            hash,
            function: None,
        })
    }

    fn conformance(
        &self,
        data: &ModuleData,
        conformance: ConformanceId,
    ) -> Result<Option<Declared>, InterfaceError> {
        let world = self.world;
        let info = world.conformance_info(conformance);
        let (Some(interface_id), Some(conforming)) = (info.interface, info.conforming_type())
        else {
            return Ok(None);
        };
        let interface = world.interface_info(interface_id);
        let head = self.shape(&conforming);
        let args: Vec<Shape> = info.args.iter().map(|arg| self.shape(arg)).collect();
        let named = Shape::Named(self.nominal(interface.module, &interface.name), args);
        let encode = |names: &[String]| {
            let mut text = String::new();
            head.encode(names, &mut text);
            text.push_str(" to ");
            named.encode(names, &mut text);
            text
        };
        let public = interface.public
            && match info.head {
                Some(Head::Struct(id)) => world.struct_info(id).public,
                Some(Head::Enum(id)) => world.enum_info(id).public,
                _ => true,
            };
        let span = if info.derived {
            info.span
        } else {
            match &data.ast().items[info.item as usize] {
                ast::Item::Conform(item) => item.span,
                _ => info.span,
            }
        };
        let name = encode(&info.generic_names);
        let hash = self.hash(data, &name, span)?;
        Ok(Some(Declared {
            module: data.name.clone(),
            kind: "conform",
            identity: format!("{}#{}", info.generics, encode(&[])),
            name,
            public,
            signature: docgen::generics_prefix(
                world,
                &info.generic_names,
                &info.bounds,
                &info.witnesses,
                false,
            ),
            body: Body::Hidden,
            bounds: self.bounds(info.generics, &info.bounds, &info.witnesses),
            defaults: Vec::new(),
            uses: None,
            ceiling: None,
            fip: None,
            inferred: Vec::new(),
            ground: Vec::new(),
            unknown: false,
            forwards: false,
            resolved: Vec::new(),
            hash,
            function: None,
        }))
    }

    /// What each of `functions`, the functions of `module`, resolves to in its parameter defaults and body.
    fn resolved_by_function(
        &mut self,
        module: ModuleId,
        functions: &[u32],
        names: &mut Targets,
    ) -> Result<HashMap<u32, Vec<usize>>, CompilerError> {
        let ast = self.session.modules[module.0 as usize - std_modules()].ast();
        let tables = self.session.checked.tables(module);
        let meter = self.request.control();
        let mut owners: HashMap<wizir::ids::ExprId, u32> = HashMap::new();
        for &position in functions {
            let info = &self.world.fns[position as usize];
            let mut pending: Vec<wizir::ids::ExprId> = info
                .params
                .iter()
                .filter_map(|param| param.default)
                .chain([info.body])
                .collect();
            while let Some(expr) = pending.pop() {
                meter.work(1)?;
                owners.insert(expr, position);
                pending.extend(ast.expression_children_in(meter, expr)?);
            }
        }
        meter.nodes((tables.call_resolutions.len() + tables.name_resolutions.len()) as u64)?;
        let owner = |expr: wizir::ids::ExprId| owners.get(&expr).copied();
        let mut found: HashMap<u32, BTreeSet<usize>> = HashMap::new();
        let mut note = |expr: wizir::ids::ExprId, target: Option<usize>| {
            if let (Some(position), Some(target)) = (owner(expr), target) {
                found.entry(position).or_default().insert(target);
            }
        };
        for (&expr, resolution) in &tables.call_resolutions {
            meter.work(1)?;
            note(expr, self.call_target(names, resolution.target)?);
        }
        for (&expr, resolution) in &tables.name_resolutions {
            meter.work(1)?;
            note(expr, self.name_target(names, *resolution)?);
        }
        Ok(found
            .into_iter()
            .map(|(position, targets)| (position, targets.into_iter().collect()))
            .collect())
    }

    fn call_target(
        &mut self,
        names: &mut Targets,
        target: crate::check::CallTarget,
    ) -> Result<Option<usize>, CompilerError> {
        use crate::check::CallTarget as T;
        let world = self.world;
        let identity = match target {
            T::Fn(id) => {
                // A receiver can be much larger than the call. Build and charge its
                // stable identity once per function, shared by all callers in this snapshot.
                if let Some(identity) = self.function_targets.get(&id.0) {
                    return Ok(Some(*identity));
                }
                let meter = self.request.control();
                meter.nodes(1)?;
                let info = world.fn_info(id);
                let mut target = self.nominal(info.module, &info.name);
                target.name.push('(');
                if let Some(receiver) = info.params.first() {
                    meter.nodes(receiver.ty.retirement_work_in(meter)?)?;
                    self.shape(&receiver.ty).encode(&[], &mut target.name);
                }
                target.name.push(')');
                let identity = names.intern(meter, target)?;
                names.functions.insert(identity, id);
                self.function_targets.insert(id.0, identity);
                return Ok(Some(identity));
            }
            T::StructCtor(id) | T::StructUpdate(id) => {
                let info = world.struct_info(id);
                self.nominal(info.module, &info.name)
            }
            T::Variant(id, variant) => {
                let info = world.enum_info(id);
                self.nominal(
                    info.module,
                    &format!("{}.{}", info.name, info.variants[variant as usize].0),
                )
            }
            T::Requirement {
                interface,
                requirement,
                ..
            } => {
                let info = world.interface_info(interface);
                self.nominal(
                    info.module,
                    &format!(
                        "{}.{}",
                        info.name, info.requirements[requirement as usize].name
                    ),
                )
            }
            T::Builtin(_) | T::Value => return Ok(None),
        };
        names.intern(self.request.control(), identity).map(Some)
    }

    fn name_target(
        &mut self,
        names: &mut Targets,
        resolution: crate::check::NameRes,
    ) -> Result<Option<usize>, CompilerError> {
        use crate::check::NameRes as N;
        let world = self.world;
        match resolution {
            N::Fn(id) => self.call_target(names, crate::check::CallTarget::Fn(id)),
            N::Const(id) => {
                let info = world.const_info(id);
                names
                    .intern(
                        self.request.control(),
                        self.nominal(info.module, &info.name),
                    )
                    .map(Some)
            }
            N::StructCtor(id) => self.call_target(names, crate::check::CallTarget::StructCtor(id)),
            N::Variant(id, variant) => {
                self.call_target(names, crate::check::CallTarget::Variant(id, variant))
            }
            N::Local(_) | N::Capture(_) | N::Builtin(_) => Ok(None),
        }
    }
}
