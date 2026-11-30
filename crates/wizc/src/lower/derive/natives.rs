//! The wrappers of every `binding` declaration, as Wizzy source: each function is one guarded primitive call and the mapping of its result ([ADR-0195]).

use std::fmt::Write as _;

use crate::ast::{
    EffectPath, ForeignCall, ForeignDef, ForeignKind, ForeignMember, Item, Module, TypeId,
    TypeRefKind,
};
use crate::compiler_control::CompilerError;
use crate::foreign::binding::{Binding, Returns};
use crate::foreign::contract::{Spliced, describe};

use super::{Blocks, Writer, fresh, parameter_names};

pub(super) fn source(
    writer: &mut Writer<'_, '_>,
    module: &Module,
) -> Result<Blocks, CompilerError> {
    let mut blocks = Vec::new();
    for (item, def) in module.items.iter().enumerate() {
        writer.meter.work(1)?;
        let Item::Foreign(def) = def else {
            continue;
        };
        if def.kind != ForeignKind::Binding {
            continue;
        }
        let (Some(binding), Some(words)) = (Binding::read(def, module), Spliced::read(def, module))
        else {
            continue;
        };
        let from = writer.text.len();
        wrap(writer, module, (def, &binding, &words), item as u32)?;
        blocks.push((from, writer.text.len(), def.name.span));
    }
    Ok(blocks)
}

fn wrap(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    (def, binding, words): (&ForeignDef, &Binding, &Spliced),
    item: u32,
) -> Result<(), CompilerError> {
    let name = &words.name;
    let kind = &words.kind;
    let public = if def.public { "pub " } else { "" };
    let sealed = if def.public { "pub opaque " } else { "" };
    writer.format_line(0, format_args!("{public}struct {kind} {{"))?;
    writer.line(1, "tag: Int")?;
    writer.line(0, "}")?;
    writer.format_line(0, format_args!("{public}let {name} = {kind}(tag: 0)"))?;
    for (index, name) in words.resources.iter().enumerate() {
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
        let call = format!("native_call({operands})");
        let reach = ForeignCall {
            item,
            member: u32::try_from(at).map_err(|_| writer.meter.overflow_error())?,
            method: None,
        };
        writer.call_line(4, "let _status: Int = ", &call, reach)?;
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
            (def, binding, words),
            member,
            (item, at as u32),
            public,
        )?;
    }
    Ok(())
}

fn function(
    writer: &mut Writer<'_, '_>,
    module: &Module,
    (def, binding, words): (&ForeignDef, &Binding, &Spliced),
    member: &ForeignMember,
    (item, at): (u32, u32),
    public: &str,
) -> Result<(), CompilerError> {
    let contract = &binding.functions[at as usize];
    let kind = &words.kind;
    let spliced = &words.members[at as usize];
    let name = &spliced.name;
    let failure = from_code(module, def);
    let mut taken = reached(words, &failure);
    let (receiver, arguments) =
        parameter_names(module, &member.params, Some("_binding"), &mut taken);
    let receiver = receiver.unwrap_or_default();
    let mut params = format!("{receiver}: read {kind}");
    let mut operands = format!("{item}, {at}");
    let mut passed = Vec::new();
    let mut rows: Vec<String> = member
        .uses
        .iter()
        .flat_map(|uses| uses.effects.iter().map(EffectPath::text))
        .collect();
    let mut views = Vec::new();
    for (param, argument) in member.params.iter().zip(arguments) {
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
            let holder = &spliced.holder;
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
    let tail = signature_tail(module, member, rows);
    writer.format_line(0, format_args!("{public}fn {name}({params}){tail} {{"))?;
    let raw = fresh(&mut taken, "raw");
    let (raw_type, mapped) = result(module, words, member, &contract.returns, &raw, &failure);
    let (bound, after) = bound_and_after(
        (raw_type.as_str(), raw.as_str()),
        &views,
        &mut taken,
        mapped,
    );
    let simulated_name = fresh(&mut taken, "_simulated");
    let call = format!("native_call(({operands}))");
    let reach = ForeignCall {
        item,
        member: at,
        method: None,
    };
    let real = |writer: &mut Writer<'_, '_>, indent: usize| -> Result<(), CompilerError> {
        writer.call_line(indent, &bound, &call, reach)?;
        for line in &after {
            writer.line(indent, line)?;
        }
        Ok(())
    };
    let simulated = format!("native_twin(({operands}))");
    if let Some(twin) = &words.twin {
        writer.format_line(1, format_args!("if {simulated} {{"))?;
        writer.format_line(2, format_args!("{twin}.{name}({})", passed.join(", ")))?;
        writer.line(1, "} else {")?;
        real(writer, 2)?;
        writer.line(1, "}")?;
    } else {
        writer.format_line(1, format_args!("let {simulated_name}: Bool = {simulated}"))?;
        real(writer, 1)?;
    }
    writer.line(0, "}")
}

/// What a binding function's signature says after its parameters: its result, and its `uses` row with each
/// callback's effects.
fn signature_tail(module: &Module, member: &ForeignMember, mut rows: Vec<String>) -> String {
    rows.sort();
    rows.dedup();
    let mut tail = member
        .return_type
        .map_or_else(String::new, |ty| format!(" -> {}", describe(module, ty)));
    if !rows.is_empty() {
        let _ = write!(tail, " uses {}", rows.join(", "));
    }
    tail
}

/// The module names a binding function's body reaches: its twin and the head of its `from_code`.
fn reached(words: &Spliced, from_code: &str) -> Vec<String> {
    let mut names: Vec<String> = words.twin.iter().map(ToString::to_string).collect();
    let head = from_code
        .split_once('.')
        .map_or(from_code, |(head, _)| head);
    names.push(head.to_string());
    names
}

/// What the line of the primitive call binds its result to, and the lines after it that write back each `inout` view,
/// through a fresh region each, and make the result.
fn bound_and_after(
    (raw_type, raw): (&str, &str),
    views: &[String],
    taken: &mut Vec<String>,
    mapped: String,
) -> (String, Vec<String>) {
    let regions: Vec<String> = (0..views.len())
        .map(|index| fresh(taken, &format!("region{index}")))
        .collect();
    let bound = if views.is_empty() {
        format!("let {raw}: {raw_type} = ")
    } else {
        let mut shape = raw_type.to_string();
        let mut pattern = raw.to_string();
        for region in &regions {
            shape.push_str(", Bytes");
            let _ = write!(pattern, ", {region}");
        }
        format!("let ({pattern}): ({shape}) = ")
    };
    let mut after: Vec<String> = views
        .iter()
        .zip(&regions)
        .map(|(view, region)| format!("{view} = {region}"))
        .collect();
    after.push(mapped);
    (bound, after)
}

/// The type the primitive hands back for the C result, bound to `raw`, and the expression that makes the function's
/// result from it, where `from_code` makes an error.
fn result(
    module: &Module,
    words: &Spliced,
    member: &ForeignMember,
    returns: &Returns,
    raw: &str,
    from_code: &str,
) -> (String, String) {
    let declared = member.return_type.map(|ty| describe(module, ty));
    match returns {
        Returns::Value(_) => (
            declared.unwrap_or_else(|| "()".to_string()),
            raw.to_string(),
        ),
        Returns::Status => (
            "Int".to_string(),
            format!("if {raw} == 0 {{ Ok(()) }} else {{ Err({from_code}({raw})) }}"),
        ),
        Returns::SizeOrError => (
            "Int".to_string(),
            format!("if {raw} < 0 {{ Err({from_code}({raw})) }} else {{ Ok({raw}) }}"),
        ),
        Returns::Handle => {
            let handle = declared.unwrap_or_default();
            ("Int".to_string(), format!("{handle}(handle: {raw})"))
        }
        Returns::NullableHandle => {
            let handle = member
                .return_type
                .and_then(|ty| inner(module, ty))
                .or_else(|| words.resources.first().map(ToString::to_string))
                .unwrap_or_default();
            (
                "Int".to_string(),
                format!("if {raw} == 0 {{ None }} else {{ Some({handle}(handle: {raw})) }}"),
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
    let error = def.header("error").unwrap_or_default();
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
            let effects: Vec<String> = uses.effects.iter().map(EffectPath::text).collect();
            let _ = write!(text, " uses {}", effects.join(", "));
            rows.extend(effects);
        }
        _ => text.push_str(" uses ()"),
    }
    text
}
