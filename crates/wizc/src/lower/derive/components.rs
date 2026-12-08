//! The wrappers of every `component` declaration, as tree nodes: the instance and each resource are linear, and each call is one primitive ([ADR-0196], [ADR-0229]).

use crate::ast::{
    ForeignCall, ForeignDef, ForeignKind, ForeignMember, Item, MemberKind, Module, Param, TypeId,
    TypeRefKind,
};
use crate::compiler_control::CompilerError;
use crate::diagnostics::Diagnostic;
use crate::foreign::contract::{Spliced, param_name};
use crate::foreign::declaration;
use crate::syntax::word::Word;
use wizir::foreign::declaration::{Declaration, Wit};
use wizir::ids::ExprId;

use super::tree::{Function, Tree};

pub(super) fn build(
    tree: &mut Tree<'_, '_, '_, '_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), CompilerError> {
    let mut declarations = Vec::new();
    for (item, def) in tree.module().items.iter().enumerate() {
        tree.meter().work(1)?;
        let Item::Foreign(def) = def else {
            continue;
        };
        if def.kind != ForeignKind::Component {
            continue;
        }
        let module = tree.module();
        let (Some(words), Some(declaration)) =
            (Spliced::read(def, module), declaration::read(def, module))
        else {
            continue;
        };
        if let Some(finding) = misplaced_self(def, &declaration) {
            diagnostics.push(finding);
            continue;
        }
        let item = u32::try_from(item).map_err(|_| tree.meter().overflow_error())?;
        declarations.push((item, def.clone(), words));
    }
    for (item, def, words) in declarations {
        let start = tree.start_wrapper()?;
        component(tree, (&def, &words), item)?;
        tree.finish_wrapper(start, item)?;
    }
    Ok(())
}

fn misplaced_self(def: &ForeignDef, declaration: &Declaration) -> Option<Diagnostic> {
    for (resource, declared) in def
        .members
        .iter()
        .filter(|member| member.kind == MemberKind::Resource)
        .zip(&declaration.resources)
    {
        for (method, function) in resource.methods.iter().zip(&declared.methods) {
            if function.params.first() != Some(&Wit::Borrow(resource.name.text.clone())) {
                return Some(Diagnostic::error(
                    "unsupported-boundary",
                    method.span,
                    format!(
                        "`{}.{}` has a shape the boundary cannot reach (reason `shape`): a resource method takes the resource as `read {}` first",
                        resource.name.text, method.name.text, resource.name.text
                    ),
                ));
            }
        }
    }
    None
}

fn component(
    tree: &mut Tree<'_, '_, '_, '_>,
    (def, words): (&ForeignDef, &Spliced),
    item: u32,
) -> Result<(), CompilerError> {
    let public = def.public;
    let instance = words.instance.as_str();
    tree.place(def.name.span);
    let int = tree.path_type(&["Int"], Vec::new())?;
    tree.structure(
        words.kind.as_str(),
        vec![("tag", int)],
        (public, false, false),
    )?;
    let zero = tree.int(0)?;
    let tag = tree.labeled("tag", zero)?;
    let value = tree.call_path(&[words.kind.as_str()], vec![tag])?;
    tree.constant(words.name.as_str(), value, public)?;
    let int = tree.path_type(&["Int"], Vec::new())?;
    tree.structure(instance, vec![("id", int)], (public, public, true))?;
    // The instance is the declaration's own slot, one past its members.
    let own = u32::try_from(def.members.len()).map_err(|_| tree.meter().overflow_error())?;
    instantiate(tree, (def, words), (item, own))?;
    tree.place(def.name.span);
    let id = tree.bind("id")?;
    let instance_type = tree.path_type(&[instance], Vec::new())?;
    let param = tree.param("instance", instance_type, (false, false))?;
    let operands = vec![tree.int(item.into())?, tree.int(0)?, tree.local(&id)?];
    let reach = ForeignCall {
        item,
        member: own,
        method: None,
    };
    let call = tree.primitive("component_close", operands, Some(reach))?;
    let bound = tree.binder(&id)?;
    let pattern = tree.constructor_pat(&[instance], vec![(Some("id"), bound)])?;
    let scrutinee = tree.local("instance")?;
    let matched = tree.matching(scrutinee, vec![Tree::arm(pattern, call)])?;
    let body = tree.block(Vec::new(), Some(matched))?;
    let name = tree.name("close")?;
    tree.function(Function {
        name,
        params: vec![param],
        return_type: None,
        uses: None,
        body,
        public,
        conformance: None,
    })?;
    for (at, (member, spliced)) in def.members.iter().zip(&words.members).enumerate() {
        let index = u32::try_from(at).map_err(|_| tree.meter().overflow_error())?;
        match member.kind {
            MemberKind::Resource => {
                resource(
                    tree,
                    member,
                    (&spliced.name, spliced.methods.as_slice()),
                    (item, index),
                    public,
                )?;
            }
            MemberKind::Fn => {
                let reach = ForeignCall {
                    item,
                    member: index,
                    method: None,
                };
                Wrapped {
                    member,
                    name: &spliced.name,
                    public,
                    instance: Some(instance),
                    slot: (item, index, 0),
                    reach,
                }
                .build(tree)?;
            }
            MemberKind::Import => {}
        }
    }
    Ok(())
}

fn instantiate(
    tree: &mut Tree<'_, '_, '_, '_>,
    (def, words): (&ForeignDef, &Spliced),
    (item, own): (u32, u32),
) -> Result<(), CompilerError> {
    let public = def.public;
    let imports: Vec<(&ForeignMember, &str, &str)> = def
        .members
        .iter()
        .zip(&words.members)
        .filter(|(member, _)| member.kind == MemberKind::Import)
        .map(|(member, spliced)| (member, spliced.name.as_str(), spliced.holder.as_str()))
        .collect();
    for (import, _, holder) in &imports {
        tree.place(import.name.span);
        let params: Vec<TypeId> = import.params.iter().map(|param| param.ty).collect();
        let callable = tree.function_type(&params, import.return_type, import.uses.as_ref())?;
        tree.structure(holder, vec![("call", callable)], (public, false, false))?;
    }
    tree.place(def.name.span);
    let id = tree.bind("id")?;
    let kind = tree.path_type(&[words.kind.as_str()], Vec::new())?;
    let mut params = vec![tree.param("_component", kind, (false, false))?];
    let mut operands = vec![tree.int(item.into())?];
    for (import, name, holder) in &imports {
        let types: Vec<TypeId> = import.params.iter().map(|param| param.ty).collect();
        let callable = tree.function_type(&types, import.return_type, import.uses.as_ref())?;
        params.push(tree.param(name, callable, (false, false))?);
        let value = tree.local(name)?;
        let call = tree.labeled("call", value)?;
        operands.push(tree.call_path(&[*holder], vec![call])?);
    }
    let reach = ForeignCall {
        item,
        member: own,
        method: None,
    };
    let call = tree.primitive("component_instantiate", operands, Some(reach))?;
    let target = tree.binder(&id)?;
    let int = tree.path_type(&["Int"], Vec::new())?;
    let bound = tree.let_(target, Some(int), call);
    let value = tree.local(&id)?;
    let field = tree.labeled("id", value)?;
    let made = tree.call_path(&[words.instance.as_str()], vec![field])?;
    let body = tree.block(vec![bound], Some(made))?;
    let return_type = tree.path_type(&[words.instance.as_str()], Vec::new())?;
    let name = tree.name("instantiate")?;
    tree.function(Function {
        name,
        params,
        return_type: Some(return_type),
        uses: None,
        body,
        public,
        conformance: None,
    })
}

fn resource(
    tree: &mut Tree<'_, '_, '_, '_>,
    member: &ForeignMember,
    (name, methods): (&Word, &[Word]),
    (item, index): (u32, u32),
    public: bool,
) -> Result<(), CompilerError> {
    let name = name.as_str();
    tree.place(member.name.span);
    let int = tree.path_type(&["Int"], Vec::new())?;
    tree.structure(name, vec![("handle", int)], (public, public, true))?;
    let handle = tree.bind("handle")?;
    let owner_type = tree.path_type(&[name], Vec::new())?;
    let param = tree.param("owner", owner_type, (false, false))?;
    let slot = index
        .checked_add(1)
        .ok_or_else(|| tree.meter().overflow_error())?;
    let operands = vec![
        tree.int(item.into())?,
        tree.int(slot.into())?,
        tree.local(&handle)?,
    ];
    let reach = ForeignCall {
        item,
        member: index,
        method: None,
    };
    let call = tree.primitive("component_close", operands, Some(reach))?;
    let bound = tree.binder(&handle)?;
    let pattern = tree.constructor_pat(&[name], vec![(Some("handle"), bound)])?;
    let scrutinee = tree.local("owner")?;
    let matched = tree.matching(scrutinee, vec![Tree::arm(pattern, call)])?;
    let body = tree.block(Vec::new(), Some(matched))?;
    let close = tree.name("close")?;
    tree.function(Function {
        name: close,
        params: vec![param],
        return_type: None,
        uses: None,
        body,
        public,
        conformance: None,
    })?;
    for (method_index, (method, method_name)) in member.methods.iter().zip(methods).enumerate() {
        let method_at = u32::try_from(method_index).map_err(|_| tree.meter().overflow_error())?;
        let slot_method = method_at
            .checked_add(1)
            .ok_or_else(|| tree.meter().overflow_error())?;
        Wrapped {
            member: method,
            name: method_name,
            public,
            instance: None,
            slot: (item, index, slot_method),
            reach: ForeignCall {
                item,
                member: index,
                method: Some(method_at),
            },
        }
        .build(tree)?;
    }
    Ok(())
}

struct Wrapped<'wrapped> {
    member: &'wrapped ForeignMember,
    name: &'wrapped Word,
    public: bool,
    instance: Option<&'wrapped str>,
    /// The declaration, the member, and the method from 1 or 0 for a function.
    slot: (u32, u32, u32),
    reach: ForeignCall,
}

impl Wrapped<'_> {
    fn build(&self, tree: &mut Tree<'_, '_, '_, '_>) -> Result<(), CompilerError> {
        tree.place(self.member.name.span);
        let mut params = Vec::new();
        if let Some(instance) = self.instance {
            let ty = tree.path_type(&[instance], Vec::new())?;
            params.push(tree.param("instance", ty, (false, true))?);
        }
        let mut arguments = Vec::new();
        for param in &self.member.params {
            tree.meter().work(1)?;
            let written = param_name(tree.module(), param).map(|name| name.text.clone());
            let name = match written {
                Some(name) => name,
                None => tree.bind("argument")?,
            };
            let ty = tree.copy_type(param.ty, false)?;
            params.push(tree.param(&name, ty, (false, param.read))?);
            arguments.push(name);
        }
        let skip = usize::from(self.instance.is_none());
        let mut consumed = Vec::new();
        for (param, argument) in self.member.params.iter().zip(&arguments).skip(skip) {
            if resource_path(tree.module(), param).is_some() && !param.read {
                consumed.push((param, argument.clone(), tree.bind("handle")?));
            }
        }
        let returned = self
            .member
            .return_type
            .and_then(|ty| declared_resource(tree.module(), ty));
        let result = match returned {
            Some(_) => tree.bind("handle")?,
            None => tree.bind("result")?,
        };
        let operands = self.operands(tree, &arguments, &consumed)?;
        let call = tree.primitive("component_call", operands, Some(self.reach))?;
        let target = tree.binder(&result)?;
        let (bound_type, tail) = if let Some(path) = &returned {
            let int = tree.path_type(&["Int"], Vec::new())?;
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            let value = tree.local(&result)?;
            let handle = tree.labeled("handle", value)?;
            (int, tree.call_path(&path, vec![handle])?)
        } else {
            let ty = match self.member.return_type {
                Some(ty) => tree.copy_type(ty, false)?,
                None => tree.tuple_type(Vec::new())?,
            };
            (ty, tree.local(&result)?)
        };
        let bound = tree.let_(target, Some(bound_type), call);
        let mut body = tree.block(vec![bound], Some(tail))?;
        for (param, argument, handle) in consumed.iter().rev() {
            let Some(path) = resource_path(tree.module(), param) else {
                continue;
            };
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            let bound = tree.binder(handle)?;
            let pattern = tree.constructor_pat(&path, vec![(Some("handle"), bound)])?;
            let scrutinee = tree.local(argument)?;
            let matched = tree.matching(scrutinee, vec![Tree::arm(pattern, body)])?;
            body = tree.block(Vec::new(), Some(matched))?;
        }
        let return_type = self
            .member
            .return_type
            .map(|ty| tree.copy_type(ty, false))
            .transpose()?;
        let name = tree.name(self.name.as_str())?;
        tree.function(Function {
            name,
            params,
            return_type,
            uses: None,
            body,
            public: self.public,
            conformance: None,
        })
    }

    /// The slot, the instance's id or the resource's handle, then each argument: a consumed
    /// resource as the handle taken from it, a lent one as its handle.
    fn operands(
        &self,
        tree: &mut Tree<'_, '_, '_, '_>,
        arguments: &[String],
        consumed: &[(&Param, String, String)],
    ) -> Result<Vec<ExprId>, CompilerError> {
        let (item, at, method) = self.slot;
        let mut operands = vec![tree.int(item.into())?, tree.int(at.into())?];
        if self.instance.is_some() {
            operands.push(tree.int(0)?);
            let instance = tree.local("instance")?;
            operands.push(tree.field(instance, "id")?);
        } else if let Some(first) = arguments.first() {
            operands.push(tree.int(method.into())?);
            let first = tree.local(first)?;
            operands.push(tree.field(first, "handle")?);
        }
        let skip = usize::from(self.instance.is_none());
        for (param, argument) in self.member.params.iter().zip(arguments).skip(skip) {
            let operand = match consumed.iter().find(|(_, name, _)| name == argument) {
                Some((_, _, bound)) => tree.local(bound)?,
                None if resource_path(tree.module(), param).is_some() => {
                    let value = tree.local(argument)?;
                    tree.field(value, "handle")?
                }
                None => tree.local(argument)?,
            };
            operands.push(operand);
        }
        Ok(operands)
    }
}

/// The path of a parameter's type when it names one of the module's component resources.
fn resource_path(module: &Module, param: &Param) -> Option<Vec<String>> {
    declared_resource(module, param.ty)
}

fn declared_resource(module: &Module, ty: TypeId) -> Option<Vec<String>> {
    match &module.ty(ty).kind {
        TypeRefKind::Path { segments, args }
            if args.is_empty()
                && segments
                    .last()
                    .is_some_and(|last| is_declared_resource(module, &last.text)) =>
        {
            Some(
                segments
                    .iter()
                    .map(|segment| segment.text.clone())
                    .collect(),
            )
        }
        _ => None,
    }
}

fn is_declared_resource(module: &Module, name: &str) -> bool {
    module.items.iter().any(|item| {
        matches!(item, Item::Foreign(def)
            if def.kind == ForeignKind::Component
                && def.members.iter().any(|member| member.kind == MemberKind::Resource && member.name.text == name))
    })
}
