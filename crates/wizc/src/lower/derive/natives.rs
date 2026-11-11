//! The wrappers of every `binding` declaration, as Wizzy source: each function is one guarded primitive call and the mapping of its result ([ADR-0195]).

use std::fmt::Write as _;

use crate::ast::{ForeignDef, ForeignKind, ForeignMember, Item, Module, TypeId, TypeRefKind};
use crate::compiler_control::CompilerError;
use crate::diagnostics::Diagnostic;
use crate::foreign::binding::{Binding, Returns};
use crate::foreign::contract::{describe, param_name};
use crate::span::Span;

use super::Writer;
use super::components::camel;

pub(super) fn source(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<(usize, usize, Span)>, CompilerError> {
    let mut blocks = Vec::new();
    for (item, def) in module.items.iter().enumerate() {
        writer.meter.work(1)?;
        let Item::Foreign(def) = def else {
            continue;
        };
        if def.kind != ForeignKind::Binding || !plain(def) {
            continue;
        }
        let reserved = def
            .members
            .iter()
            .map(|member| &member.name)
            .chain(std::iter::once(&def.name))
            .find(|name| crate::syntax::token::keyword(&name.text).is_some());
        if let Some(name) = reserved {
            diagnostics.push(Diagnostic::error(
                "reserved-word",
                name.span,
                format!(
                    "`{}` is reserved, and a binding's functions are Wizzy functions named by it",
                    name.text
                ),
            ));
            continue;
        }
        let Some(binding) = Binding::read(def, module) else {
            if crate::foreign::contract::validate(def, module).is_empty() {
                diagnostics.push(Diagnostic::error(
                    "unsupported-boundary",
                    def.span,
                    format!(
                        "binding `{}` has a shape the boundary cannot reach (reason `shape`): a binding resource is a whole `read` parameter, and a function type is its callback",
                        def.name.text
                    ),
                ));
            }
            continue;
        };
        let from = writer.text.len();
        wrap(writer, module, def, &binding, item as u32)?;
        blocks.push((from, writer.text.len(), def.name.span));
    }
    Ok(blocks)
}

fn plain(def: &ForeignDef) -> bool {
    let word = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
    };
    word(&def.name.text)
        && def.members.iter().all(|member| word(&member.name.text))
        && def.clauses.iter().all(|clause| {
            clause.key.text != "resource"
                || clause.words.first().is_some_and(|name| word(&name.text))
        })
}

fn wrap(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    def: &ForeignDef,
    binding: &Binding,
    item: u32,
) -> Result<(), CompilerError> {
    let name = &def.name.text;
    let kind = camel(name);
    let public = if def.public { "pub " } else { "" };
    let sealed = if def.public { "pub opaque " } else { "" };
    writer.format_line(0, format_args!("{public}struct {kind} {{"))?;
    writer.line(1, "tag: Int")?;
    writer.line(0, "}")?;
    writer.format_line(0, format_args!("{public}let {name} = {kind}(tag: 0)"))?;
    for (index, resource) in binding.resources.iter().enumerate() {
        let name = &resource.name;
        let at = def.members.len() + index;
        writer.format_line(0, format_args!("{sealed}resource {name} {{"))?;
        writer.line(1, "handle: Int")?;
        writer.line(0, "}")?;
        writer.format_line(0, format_args!("{public}fn close(owner: {name}) {{"))?;
        writer.line(1, "match owner {")?;
        writer.format_line(2, format_args!("{name}(handle: handle) => {{"))?;
        let operands = format!("({item}, {at}, handle)");
        let simulated = format!("native_twin({operands})");
        writer.format_line(3, format_args!("if {simulated} {{"))?;
        writer.line(4, "()")?;
        writer.line(3, "} else {")?;
        writer.format_line(
            4,
            format_args!("let _status: Int = native_call({operands})"),
        )?;
        writer.line(4, "()")?;
        writer.line(3, "}")?;
        writer.line(2, "}")?;
        writer.line(1, "}")?;
        writer.line(0, "}")?;
    }
    for (at, member) in def.members.iter().enumerate() {
        function(
            writer,
            module,
            def,
            binding,
            member,
            (item, at as u32),
            (&kind, public),
        )?;
    }
    Ok(())
}

fn function(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    def: &ForeignDef,
    binding: &Binding,
    member: &ForeignMember,
    (item, at): (u32, u32),
    (kind, public): (&str, &str),
) -> Result<(), CompilerError> {
    let contract = &binding.functions[at as usize];
    let name = &member.name.text;
    let mut params = format!("_binding: read {kind}");
    let mut operands = format!("{item}, {at}");
    let mut passed = Vec::new();
    let mut rows: Vec<String> = member
        .uses
        .iter()
        .flat_map(|uses| row(&uses.effects))
        .collect();
    let mut views = Vec::new();
    for (index, param) in member.params.iter().enumerate() {
        let argument = param_name(module, param)
            .map_or_else(|| format!("argument{index}"), |name| name.text.clone());
        let mode = if param.inout {
            "inout "
        } else if param.read {
            "read "
        } else {
            ""
        };
        let declared = type_text(module, param.ty, &mut rows);
        let _ = write!(params, ", {argument}: {mode}{declared}");
        if matches!(module.ty(param.ty).kind, TypeRefKind::Fn { .. }) {
            let holder = format!("{kind}{}Callback", camel(name));
            writer.format_line(0, format_args!("{public}struct {holder} {{"))?;
            writer.format_line(1, format_args!("call: {declared}"))?;
            writer.line(0, "}")?;
            let _ = write!(operands, ", {holder}(call: {argument})");
        } else {
            let handle = binding
                .resources
                .iter()
                .any(|r| is_path(module, param.ty, &r.name));
            let _ = write!(
                operands,
                ", {argument}{}",
                if handle { ".handle" } else { "" }
            );
        }
        passed.push(if param.inout {
            format!("&{argument}")
        } else {
            argument.clone()
        });
        if param.inout {
            views.push(argument);
        }
    }
    rows.dedup();
    let returns = member.return_type.map(|ty| describe(module, ty));
    let signature = returns
        .as_ref()
        .map_or_else(String::new, |ty| format!(" -> {ty}"));
    let uses = if rows.is_empty() {
        String::new()
    } else {
        format!(" uses {}", rows.join(", "))
    };
    writer.format_line(
        0,
        format_args!("{public}fn {name}({params}){signature}{uses} {{"),
    )?;
    let (raw, mapped) = result(module, def, binding, member, &contract.returns);
    let call = format!("native_call(({operands}))");
    let mut real = Vec::new();
    if views.is_empty() {
        real.push(format!("let raw: {raw} = {call}"));
    } else {
        let mut shape = raw.clone();
        let mut pattern = "raw".to_string();
        for index in 0..views.len() {
            shape.push_str(", Bytes");
            let _ = write!(pattern, ", region{index}");
        }
        real.push(format!("let ({pattern}): ({shape}) = {call}"));
        for (index, view) in views.iter().enumerate() {
            real.push(format!("{view} = region{index}"));
        }
    }
    real.push(mapped);
    let simulated = format!("native_twin(({operands}))");
    match &binding.twin {
        Some(twin) => {
            writer.format_line(1, format_args!("if {simulated} {{"))?;
            writer.format_line(2, format_args!("{twin}.{name}({})", passed.join(", ")))?;
            writer.line(1, "} else {")?;
            for line in &real {
                writer.line(2, line)?;
            }
            writer.line(1, "}")?;
        }
        None => {
            writer.format_line(1, format_args!("let _simulated: Bool = {simulated}"))?;
            for line in &real {
                writer.line(1, line)?;
            }
        }
    }
    writer.line(0, "}")
}

/// The type the primitive hands back for the C result, and the expression that makes the function's result from it.
fn result(
    module: &Module,
    def: &ForeignDef,
    binding: &Binding,
    member: &ForeignMember,
    returns: &Returns,
) -> (String, String) {
    let declared = member.return_type.map(|ty| describe(module, ty));
    let failure = || format!("{}(raw)", from_code(module, def));
    match returns {
        Returns::Value(_) => (
            declared.unwrap_or_else(|| "()".to_string()),
            "raw".to_string(),
        ),
        Returns::Status => (
            "Int".to_string(),
            format!("if raw == 0 {{ Ok(()) }} else {{ Err({}) }}", failure()),
        ),
        Returns::SizeOrError => (
            "Int".to_string(),
            format!("if raw < 0 {{ Err({}) }} else {{ Ok(raw) }}", failure()),
        ),
        Returns::Handle => {
            let handle = declared.unwrap_or_default();
            ("Int".to_string(), format!("{handle}(handle: raw)"))
        }
        Returns::NullableHandle => {
            let handle = member
                .return_type
                .and_then(|ty| inner(module, ty))
                .or_else(|| binding.resources.first().map(|r| r.name.clone()))
                .unwrap_or_default();
            (
                "Int".to_string(),
                format!("if raw == 0 {{ None }} else {{ Some({handle}(handle: raw)) }}"),
            )
        }
    }
}

fn inner(module: &Module, ty: TypeId) -> Option<String> {
    match &module.ty(ty).kind {
        TypeRefKind::Optional(inner) => Some(describe(module, *inner)),
        TypeRefKind::Path { segments, args }
            if segments.last()?.text == "Option" && args.len() == 1 =>
        {
            Some(describe(module, args[0]))
        }
        _ => None,
    }
}

fn is_path(module: &Module, ty: TypeId, name: &str) -> bool {
    matches!(&module.ty(ty).kind, TypeRefKind::Path { segments, args }
        if args.is_empty() && segments.last().is_some_and(|last| last.text == name))
}

/// The `from_code` of the `error` enum: local to this module, or behind the module an import of the enum names.
fn from_code(module: &Module, def: &ForeignDef) -> String {
    let error = def
        .clauses
        .iter()
        .find(|clause| clause.key.text == "error")
        .and_then(|clause| clause.words.first())
        .map(|word| word.text.as_str())
        .unwrap_or_default();
    let imported = module.items.iter().find_map(|item| match item {
        Item::Import(import) if import.bound_name().is_some_and(|name| name.text == error) => {
            import
                .path
                .len()
                .checked_sub(2)
                .map(|at| import.path[at].text.clone())
        }
        _ => None,
    });
    match imported {
        Some(qualifier) => format!("{qualifier}.from_code"),
        None => "from_code".to_string(),
    }
}

fn row(effects: &[crate::ast::EffectPath]) -> Vec<String> {
    effects
        .iter()
        .map(|path| {
            path.segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join(".")
        })
        .collect()
}

/// A type as written; a callback type with no row is authority-free, and its row joins the wrapper's.
fn type_text(module: &Module, ty: TypeId, rows: &mut Vec<String>) -> String {
    let TypeRefKind::Fn {
        params,
        return_type,
        uses,
    } = &module.ty(ty).kind
    else {
        return describe(module, ty);
    };
    let params: Vec<String> = params
        .iter()
        .map(|&param| describe(module, param))
        .collect();
    let mut text = format!("fn({})", params.join(", "));
    if let Some(ret) = return_type {
        let _ = write!(text, " -> {}", describe(module, *ret));
    }
    match uses {
        Some(uses) if !uses.effects.is_empty() => {
            let effects = row(&uses.effects);
            let _ = write!(text, " uses {}", effects.join(", "));
            rows.extend(effects);
        }
        _ => text.push_str(" uses ()"),
    }
    text
}
