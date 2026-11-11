//! The wrappers of every `component` declaration, as Wizzy source: the instance and each resource are linear, and each call is one primitive ([ADR-0196]).

use crate::ast::{ForeignDef, ForeignKind, ForeignMember, MemberKind, Module, Param, TypeRefKind};
use crate::compiler_control::CompilerError;
use crate::diagnostics::Diagnostic;
use crate::foreign::contract::{describe, param_name};
use crate::foreign::declaration::{Declaration, Wit};
use crate::span::Span;

use std::fmt::Write as _;

use super::Writer;

pub(super) fn source(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<(usize, usize, Span)>, CompilerError> {
    let mut blocks = Vec::new();
    for (item, def) in module.items.iter().enumerate() {
        writer.meter.work(1)?;
        let crate::ast::Item::Foreign(def) = def else {
            continue;
        };
        if def.kind != ForeignKind::Component
            || !plain(def)
            || !crate::foreign::contract::validate(def, module).is_empty()
        {
            continue;
        }
        let Some(declaration) = Declaration::read(def, module) else {
            diagnostics.push(Diagnostic::error(
                "unsupported-boundary",
                def.span,
                format!(
                    "component `{}` has a shape the boundary cannot reach (reason `shape`): a resource crosses only as a whole parameter or result of an export, and an import takes and returns plain values",
                    def.name.text
                ),
            ));
            continue;
        };
        if let Some(finding) = misplaced_self(def, &declaration) {
            diagnostics.push(finding);
            continue;
        }
        let from = writer.text.len();
        component(writer, module, def, item as u32)?;
        blocks.push((from, writer.text.len(), def.name.span));
    }
    Ok(blocks)
}

pub(super) fn plain(def: &ForeignDef) -> bool {
    let word = |text: &str| {
        text.chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
            && !text.is_empty()
    };
    word(&def.name.text)
        && def.members.iter().all(|member| {
            word(&member.name.text) && member.methods.iter().all(|m| word(&m.name.text))
        })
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

pub(super) fn camel(name: &str) -> String {
    name.split('_')
        .map(|part| {
            let mut characters = part.chars();
            characters
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + characters.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn component(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    def: &ForeignDef,
    item: u32,
) -> Result<(), CompilerError> {
    let name = &def.name.text;
    let kind = camel(name);
    let public = if def.public { "pub " } else { "" };
    let instance = format!("{kind}Instance");
    writer.format_line(0, format_args!("{public}struct {kind} {{"))?;
    writer.line(1, "tag: Int")?;
    writer.line(0, "}")?;
    writer.format_line(0, format_args!("{public}let {name} = {kind}(tag: 0)"))?;
    let sealed = if def.public { "pub opaque " } else { "" };
    writer.format_line(0, format_args!("{sealed}resource {instance} {{"))?;
    writer.line(1, "id: Int")?;
    writer.line(0, "}")?;
    instantiate(writer, module, def, &kind, &instance, item)?;
    writer.format_line(0, format_args!("{public}fn close(instance: {instance}) {{"))?;
    writer.line(1, "match instance {")?;
    writer.format_line(
        2,
        format_args!("{instance}(id: id) => component_close(({item}, 0, id))"),
    )?;
    writer.line(1, "}")?;
    writer.line(0, "}")?;
    for (at, member) in def.members.iter().enumerate() {
        match member.kind {
            MemberKind::Resource => {
                resource(writer, module, member, item, at, (public, sealed))?;
            }
            MemberKind::Fn => {
                let function = Wrapped {
                    module,
                    member,
                    public,
                    instance: Some(&instance),
                    call: format!("{item}, {at}, 0, instance.id"),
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
    def: &ForeignDef,
    kind: &str,
    instance: &str,
    item: u32,
) -> Result<(), CompilerError> {
    let public = if def.public { "pub " } else { "" };
    let imports: Vec<&ForeignMember> = def
        .members
        .iter()
        .filter(|member| member.kind == MemberKind::Import)
        .collect();
    let mut params = format!("_component: {kind}");
    let mut operands = format!("{item}");
    for import in &imports {
        let holder = format!("{kind}{}Import", camel(&import.name.text));
        let callable = callable(module, import);
        writer.format_line(0, format_args!("{public}struct {holder} {{"))?;
        writer.format_line(1, format_args!("call: {callable}"))?;
        writer.line(0, "}")?;
        let _ = write!(params, ", {}: {callable}", import.name.text);
        let _ = write!(operands, ", {holder}(call: {})", import.name.text);
    }
    writer.format_line(
        0,
        format_args!("{public}fn instantiate({params}) -> {instance} {{"),
    )?;
    writer.format_line(
        1,
        format_args!("let id: Int = component_instantiate(({operands}))"),
    )?;
    writer.format_line(1, format_args!("{instance}(id: id)"))?;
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
        let paths: Vec<String> = uses
            .effects
            .iter()
            .map(|path| {
                path.segments
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join(".")
            })
            .collect();
        let _ = write!(text, " uses {}", paths.join(", "));
    } else {
        text.push_str(" uses ()");
    }
    text
}

fn resource(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    member: &ForeignMember,
    item: u32,
    index: usize,
    (public, sealed): (&str, &str),
) -> Result<(), CompilerError> {
    let name = &member.name.text;
    writer.format_line(0, format_args!("{sealed}resource {name} {{"))?;
    writer.line(1, "handle: Int")?;
    writer.line(0, "}")?;
    writer.format_line(0, format_args!("{public}fn close(owner: {name}) {{"))?;
    writer.line(1, "match owner {")?;
    writer.format_line(
        2,
        format_args!(
            "{name}(handle: handle) => component_close(({item}, {}, handle))",
            index + 1
        ),
    )?;
    writer.line(1, "}")?;
    writer.line(0, "}")?;
    for (method_index, method) in member.methods.iter().enumerate() {
        let function = Wrapped {
            module,
            member: method,
            public,
            instance: None,
            call: format!(
                "{item}, {index}, {}, {}.handle",
                method_index + 1,
                param_text(module, &method.params[0], 0).1
            ),
        };
        function.write(writer)?;
    }
    Ok(())
}

struct Wrapped<'wrapped> {
    module: &'wrapped Module,
    member: &'wrapped ForeignMember,
    public: &'wrapped str,
    instance: Option<&'wrapped str>,
    call: String,
}

impl Wrapped<'_> {
    fn write(&self, writer: &mut Writer<'_, '_>) -> Result<(), CompilerError> {
        let name = &self.member.name.text;
        let skip = usize::from(self.instance.is_none());
        let mut params = String::new();
        if let Some(instance) = self.instance {
            let _ = write!(params, "instance: read {instance}");
        }
        let mut operands = String::new();
        let mut consumed = Vec::new();
        for (index, param) in self.member.params.iter().enumerate() {
            let (declared, argument) = param_text(self.module, param, index);
            if !params.is_empty() {
                params.push_str(", ");
            }
            params.push_str(&declared);
            if index < skip {
                continue;
            }
            let resource = is_resource(self.module, param);
            if resource && !param.read {
                let bound = format!("{argument}_handle");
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
        let call = &self.call;
        if returned_resource.is_some() {
            writer.format_line(
                depth,
                format_args!("let handle: Int = component_call(({call}{operands}))"),
            )?;
            writer.format_line(depth, format_args!("{result_type}(handle: handle)"))?;
        } else {
            writer.format_line(
                depth,
                format_args!("let result: {result_type} = component_call(({call}{operands}))"),
            )?;
            writer.line(depth, "result")?;
        }
        for _ in &consumed {
            depth -= 2;
            writer.line(depth + 1, "}")?;
            writer.line(depth, "}")?;
        }
        writer.line(0, "}")
    }
}

fn param_text(module: &Module, param: &Param, index: usize) -> (String, String) {
    let name = param_name(module, param)
        .map_or_else(|| format!("argument{index}"), |name| name.text.clone());
    let mode = if param.read { "read " } else { "" };
    (
        format!("{name}: {mode}{}", describe(module, param.ty)),
        name,
    )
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
