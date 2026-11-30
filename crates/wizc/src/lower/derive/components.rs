//! The wrappers of every `component` declaration, as Wizzy source: the instance and each resource are linear, and each call is one primitive ([ADR-0196]).

use crate::ast::{
    EffectPath, ForeignCall, ForeignDef, ForeignKind, ForeignMember, MemberKind, Module, Param,
    TypeRefKind,
};
use crate::compiler_control::CompilerError;
use crate::diagnostics::Diagnostic;
use crate::foreign::contract::{Spliced, SplicedMember, describe};
use crate::foreign::declaration::{Declaration, Wit};
use crate::syntax::word::Word;

use std::fmt::Write as _;

use super::{Blocks, Writer, fresh, parameter_names};

pub(super) fn source(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Blocks, CompilerError> {
    let mut blocks = Vec::new();
    for (item, def) in module.items.iter().enumerate() {
        writer.meter.work(1)?;
        let crate::ast::Item::Foreign(def) = def else {
            continue;
        };
        if def.kind != ForeignKind::Component {
            continue;
        }
        let (Some(words), Some(declaration)) =
            (Spliced::read(def, module), Declaration::read(def, module))
        else {
            continue;
        };
        if let Some(finding) = misplaced_self(def, &declaration) {
            diagnostics.push(finding);
            continue;
        }
        let from = writer.text.len();
        component(writer, module, (def, &words), item as u32)?;
        blocks.push((from, writer.text.len(), def.name.span));
    }
    Ok(blocks)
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
    writer: &mut Writer<'_, '_>,
    module: &Module,
    (def, words): (&ForeignDef, &Spliced),
    item: u32,
) -> Result<(), CompilerError> {
    let name = &words.name;
    let kind = &words.kind;
    let public = if def.public { "pub " } else { "" };
    let instance = &words.instance;
    writer.format_line(0, format_args!("{public}struct {kind} {{"))?;
    writer.line(1, "tag: Int")?;
    writer.line(0, "}")?;
    writer.format_line(0, format_args!("{public}let {name} = {kind}(tag: 0)"))?;
    let sealed = if def.public { "pub opaque " } else { "" };
    writer.format_line(0, format_args!("{sealed}resource {instance} {{"))?;
    writer.line(1, "id: Int")?;
    writer.line(0, "}")?;
    // The instance is the declaration's own slot, one past its members.
    let own = u32::try_from(def.members.len()).map_err(|_| writer.meter.overflow_error())?;
    instantiate(writer, module, (def, words), (item, own))?;
    writer.format_line(0, format_args!("{public}fn close(instance: {instance}) {{"))?;
    writer.line(1, "match instance {")?;
    let before = writer.format(format_args!("{instance}(id: id) => "))?;
    let call = writer.format(format_args!("component_close(({item}, 0, id))"))?;
    let reach = ForeignCall {
        item,
        member: own,
        method: None,
    };
    writer.call_line(2, &before, &call, reach)?;
    writer.line(1, "}")?;
    writer.line(0, "}")?;
    for (at, (member, spliced)) in def.members.iter().zip(&words.members).enumerate() {
        match member.kind {
            MemberKind::Resource => {
                resource(
                    writer,
                    module,
                    (member, spliced),
                    (item, at),
                    (public, sealed),
                )?;
            }
            MemberKind::Fn => {
                let function = Wrapped {
                    module,
                    member,
                    name: &spliced.name,
                    public,
                    instance: Some(instance),
                    slot: (item, at, 0),
                    reach: ForeignCall {
                        item,
                        member: u32::try_from(at).map_err(|_| writer.meter.overflow_error())?,
                        method: None,
                    },
                };
                function.write(writer)?;
            }
            MemberKind::Import => {}
        }
    }
    Ok(())
}

fn instantiate(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    (def, words): (&ForeignDef, &Spliced),
    (item, own): (u32, u32),
) -> Result<(), CompilerError> {
    let public = if def.public { "pub " } else { "" };
    let (kind, instance) = (&words.kind, &words.instance);
    let imports: Vec<(&ForeignMember, &SplicedMember)> = def
        .members
        .iter()
        .zip(&words.members)
        .filter(|(member, _)| member.kind == MemberKind::Import)
        .collect();
    let mut taken: Vec<String> = imports
        .iter()
        .map(|(_, spliced)| spliced.name.to_string())
        .collect();
    let receiver = fresh(&mut taken, "_component");
    let id = fresh(&mut taken, "id");
    let mut params = format!("{receiver}: {kind}");
    let mut operands = format!("{item}");
    for (import, spliced) in &imports {
        let holder = &spliced.holder;
        let callable = callable(module, import);
        writer.format_line(0, format_args!("{public}struct {holder} {{"))?;
        writer.format_line(1, format_args!("call: {callable}"))?;
        writer.line(0, "}")?;
        let _ = write!(params, ", {}: {callable}", spliced.name);
        let _ = write!(operands, ", {holder}(call: {})", spliced.name);
    }
    writer.format_line(
        0,
        format_args!("{public}fn instantiate({params}) -> {instance} {{"),
    )?;
    let call = writer.format(format_args!("component_instantiate(({operands}))"))?;
    let reach = ForeignCall {
        item,
        member: own,
        method: None,
    };
    let before = writer.format(format_args!("let {id}: Int = "))?;
    writer.call_line(1, &before, &call, reach)?;
    writer.format_line(1, format_args!("{instance}(id: {id})"))?;
    writer.line(0, "}")
}

fn callable(module: &Module, import: &ForeignMember) -> String {
    let params: Vec<String> = import
        .params
        .iter()
        .map(|param| describe(module, param.ty))
        .collect();
    let mut text = format!("fn({})", params.join(", "));
    if let Some(ty) = import.return_type {
        let _ = write!(text, " -> {}", describe(module, ty));
    }
    if let Some(uses) = &import.uses {
        let paths: Vec<String> = uses.effects.iter().map(EffectPath::text).collect();
        let _ = write!(text, " uses {}", paths.join(", "));
    } else {
        text.push_str(" uses ()");
    }
    text
}

fn resource(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    (member, spliced): (&ForeignMember, &SplicedMember),
    (item, index): (u32, usize),
    (public, sealed): (&str, &str),
) -> Result<(), CompilerError> {
    let name = &spliced.name;
    writer.format_line(0, format_args!("{sealed}resource {name} {{"))?;
    writer.line(1, "handle: Int")?;
    writer.line(0, "}")?;
    writer.format_line(0, format_args!("{public}fn close(owner: {name}) {{"))?;
    writer.line(1, "match owner {")?;
    let member_at = u32::try_from(index).map_err(|_| writer.meter.overflow_error())?;
    let before = writer.format(format_args!("{name}(handle: handle) => "))?;
    let call = writer.format(format_args!(
        "component_close(({item}, {}, handle))",
        index + 1
    ))?;
    let reach = ForeignCall {
        item,
        member: member_at,
        method: None,
    };
    writer.call_line(2, &before, &call, reach)?;
    writer.line(1, "}")?;
    writer.line(0, "}")?;
    for (method_index, (method, method_name)) in
        member.methods.iter().zip(&spliced.methods).enumerate()
    {
        let function = Wrapped {
            module,
            member: method,
            name: method_name,
            public,
            instance: None,
            slot: (item, index, method_index + 1),
            reach: ForeignCall {
                item,
                member: member_at,
                method: Some(
                    u32::try_from(method_index).map_err(|_| writer.meter.overflow_error())?,
                ),
            },
        };
        function.write(writer)?;
    }
    Ok(())
}

struct Wrapped<'wrapped> {
    module: &'wrapped Module,
    member: &'wrapped ForeignMember,
    name: &'wrapped Word,
    public: &'wrapped str,
    instance: Option<&'wrapped Word>,
    /// The declaration, the member, and the method from 1 or 0 for a function.
    slot: (u32, usize, usize),
    reach: ForeignCall,
}

impl Wrapped<'_> {
    fn write(&self, writer: &mut Writer<'_, '_>) -> Result<(), CompilerError> {
        let name = self.name;
        let skip = usize::from(self.instance.is_none());
        let mut taken = Vec::new();
        let receiver = self.instance.map(|_| "instance");
        let (receiver, arguments) =
            parameter_names(self.module, &self.member.params, receiver, &mut taken);
        let mut params = String::new();
        let (item, at, method) = self.slot;
        let mut call = String::new();
        if let (Some(instance), Some(receiver)) = (self.instance, &receiver) {
            let _ = write!(params, "{receiver}: read {instance}");
            let _ = write!(call, "{item}, {at}, 0, {receiver}.id");
        } else if let Some(first) = arguments.first() {
            let _ = write!(call, "{item}, {at}, {method}, {first}.handle");
        }
        let mut operands = String::new();
        let mut consumed = Vec::new();
        for (index, (param, argument)) in self.member.params.iter().zip(arguments).enumerate() {
            let mode = if param.read { "read " } else { "" };
            if !params.is_empty() {
                params.push_str(", ");
            }
            let _ = write!(
                params,
                "{argument}: {mode}{}",
                describe(self.module, param.ty)
            );
            if index < skip {
                continue;
            }
            let resource = is_resource(self.module, param);
            if resource && !param.read {
                let bound = fresh(&mut taken, &format!("{argument}_handle"));
                let _ = write!(operands, ", {bound}");
                consumed.push((argument, bound, describe(self.module, param.ty)));
            } else if resource {
                let _ = write!(operands, ", {argument}.handle");
            } else {
                let _ = write!(operands, ", {argument}");
            }
        }
        let returns = self.member.return_type;
        let signature = match returns {
            Some(ty) => format!(" -> {}", describe(self.module, ty)),
            None => String::new(),
        };
        let result_type = returns.map_or_else(|| "()".to_string(), |ty| describe(self.module, ty));
        let returned_resource = returns.filter(|ty| {
            matches!(&self.module.ty(*ty).kind, TypeRefKind::Path { segments, args }
                if args.is_empty() && is_declared_resource(self.module, &segments[segments.len() - 1].text))
        });
        let public = self.public;
        writer.format_line(0, format_args!("{public}fn {name}({params}){signature} {{"))?;
        let mut depth = 1;
        for (argument, bound, ty) in &consumed {
            writer.format_line(depth, format_args!("match {argument} {{"))?;
            writer.format_line(depth + 1, format_args!("{ty}(handle: {bound}) => {{"))?;
            depth += 2;
        }
        let primitive = writer.format(format_args!("component_call(({call}{operands}))"))?;
        if returned_resource.is_some() {
            let handle = fresh(&mut taken, "handle");
            let before = writer.format(format_args!("let {handle}: Int = "))?;
            writer.call_line(depth, &before, &primitive, self.reach)?;
            writer.format_line(depth, format_args!("{result_type}(handle: {handle})"))?;
        } else {
            let result = fresh(&mut taken, "result");
            let before = writer.format(format_args!("let {result}: {result_type} = "))?;
            writer.call_line(depth, &before, &primitive, self.reach)?;
            writer.line(depth, &result)?;
        }
        for _ in &consumed {
            depth -= 2;
            writer.line(depth + 1, "}")?;
            writer.line(depth, "}")?;
        }
        writer.line(0, "}")
    }
}

fn is_resource(module: &Module, param: &Param) -> bool {
    matches!(&module.ty(param.ty).kind, TypeRefKind::Path { segments, args }
        if args.is_empty() && is_declared_resource(module, &segments[segments.len() - 1].text))
}

fn is_declared_resource(module: &Module, name: &str) -> bool {
    module.items.iter().any(|item| {
        matches!(item, crate::ast::Item::Foreign(def)
            if def.kind == ForeignKind::Component
                && def.members.iter().any(|member| member.kind == MemberKind::Resource && member.name.text == name))
    })
}
