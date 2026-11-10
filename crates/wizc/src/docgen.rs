//! `wzi doc`: the documentation a program already carries ([docs/design/tooling.md]).
//! Types and effects come from the checker, so a page cannot disagree with the compiler.

use std::fmt::Write;

use crate::api::Session;
use crate::check::effects::{EffectSet, FnEffects};
use crate::check::types::{FnId, ModuleId, Row, Ty, TypeNames, WithParams, display};
use crate::check::world::{
    EnumInfo, FnInfo, InterfaceInfo, ParamSig, RequirementInfo, RequirementNames, STD_MODULES,
    StructInfo, World,
};
use crate::project::ModuleData;
use crate::span::Span;

const HEAD: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Wizzy documentation</title>
<style>
:root { color-scheme: light dark; --ink: #14121a; --paper: #fbfaf7; --dim: #6b6577;
        --rule: #e2ded6; --mark: #6d3fd4; }
@media (prefers-color-scheme: dark) {
  :root { --ink: #ece9f3; --paper: #14121a; --dim: #9a93a8; --rule: #2b2735; --mark: #b79cff; }
}
* { box-sizing: border-box }
body { margin: 0; background: var(--paper); color: var(--ink); font: 16px/1.6
       ui-sans-serif, system-ui, sans-serif; display: grid;
       grid-template-columns: minmax(0, 14rem) minmax(0, 1fr); }
nav { position: sticky; top: 0; align-self: start; max-height: 100vh; overflow: auto;
      padding: 2rem 1.5rem; border-right: 1px solid var(--rule); }
nav h1 { font-size: 1.1rem; letter-spacing: .04em; text-transform: uppercase; margin: 0 0 1rem }
nav ul { list-style: none; margin: 0; padding: 0 }
nav a { color: var(--dim); text-decoration: none; display: block; padding: .2rem 0 }
nav a:hover { color: var(--mark) }
main { padding: 2rem 2.5rem; max-width: 60rem }
h2 { font-size: 1.5rem; margin: 2.5rem 0 1rem; padding-bottom: .4rem;
     border-bottom: 1px solid var(--rule) }
section:first-of-type h2 { margin-top: 0 }
article { margin: 1.5rem 0 2rem }
h3 { font: 600 1.05rem/1.4 ui-monospace, SFMono-Regular, Menlo, monospace; margin: 0 0 .4rem }
.kw { color: var(--mark) }
pre { font: 14px/1.5 ui-monospace, SFMono-Regular, Menlo, monospace; margin: .4rem 0;
      padding: .7rem .9rem; background: color-mix(in srgb, var(--ink) 5%, transparent);
      border-radius: 6px; overflow-x: auto }
p { margin: .5rem 0 }
.uses, .authority-free, .contract { font: 13px ui-monospace, SFMono-Regular, Menlo, monospace;
                          color: var(--dim) }
.undocumented, .empty { color: var(--dim); font-style: italic }
@media (max-width: 44rem) {
  body { grid-template-columns: minmax(0, 1fr) }
  nav { position: static; max-height: none; border-right: 0; border-bottom: 1px solid var(--rule) }
  main { padding: 1.5rem 1.25rem }
}
</style></head><body>
"#;

#[derive(Debug, serde::Serialize)]
pub struct Entry {
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
    /// Authority the current body is inferred to exercise.
    pub inferred: Vec<String>,
    /// The written authority ceiling, when the source has one.
    pub declared: Option<Vec<String>>,
    /// Declared authority the current body does not use.
    pub reserved: Vec<String>,
    /// Whether a hole or unresolved call leaves `inferred` a lower bound.
    pub unknown: bool,
    /// What each function type in the signature lets a call exercise where it is written.
    pub function_types: Vec<String>,
    /// For a function: allocates nothing, directly or through any call ([ADR-0193]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fip: Option<bool>,
    pub docs: String,
    #[serde(skip)]
    pub span: Span,
}

#[derive(Debug, serde::Serialize)]
pub struct Module {
    pub name: String,
    pub items: Vec<Entry>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visibility {
    PublicOnly,
    /// Also what a module keeps to itself.
    IncludingPrivate,
}

/// One self-contained HTML page of every item the visibility admits, with no assets and no scripts.
pub fn render(session: &Session, visibility: Visibility) -> String {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("docs.render");
    let modules = collect(session, visibility);
    let mut page = String::new();
    page.push_str(HEAD);

    page.push_str("<nav><h1>Wizzy</h1><ul>");
    for module in &modules {
        let _ = write!(
            page,
            "<li><a href=\"#{0}\">{0}</a></li>",
            escape(&module.name)
        );
    }
    page.push_str("</ul></nav><main>");

    if modules.is_empty() {
        page.push_str(
            "<p class=\"empty\">Nothing public to document yet: <code>--private</code> \
             renders what a module keeps to itself as well.</p>",
        );
    }
    for module in &modules {
        let _ = write!(
            page,
            "<section id=\"{0}\"><h2>{0}</h2>",
            escape(&module.name)
        );
        for entry in &module.items {
            push_article(&mut page, entry);
        }
        page.push_str("</section>");
    }
    page.push_str("</main></body></html>\n");
    page
}

/// Every item of every module the visibility admits.
pub fn collect(session: &Session, visibility: Visibility) -> Vec<Module> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("docs.collect");
    let world = &session.checked.world;
    let mut modules: Vec<Module> = Vec::new();
    for (index, module) in session.modules.iter().enumerate() {
        let id = ModuleId((index + STD_MODULES) as u32);
        if world.is_standard_module(id) {
            continue;
        }
        let name = world.module(id).name.clone();
        let entries = module_entries(
            session,
            module,
            id,
            visibility == Visibility::IncludingPrivate,
        );
        if !entries.is_empty() {
            modules.push(Module {
                name,
                items: entries,
            });
        }
    }
    modules
}

/// Text escaped for both text and attribute position: a module name reaches both.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn push_article(page: &mut String, entry: &Entry) {
    page.push_str("<article><h3><span class=\"kw\">");
    page.push_str(entry.kind);
    page.push_str("</span> ");
    page.push_str(&escape(&entry.name));
    page.push_str("</h3>");
    if !entry.signature.is_empty() {
        let _ = write!(page, "<pre>{}</pre>", escape(&entry.signature));
    }
    push_authority(page, entry);
    for note in &entry.function_types {
        let _ = write!(page, "<p class=\"contract\">{}</p>", escape(note));
    }
    if entry.docs.is_empty() {
        page.push_str("<p class=\"undocumented\">undocumented</p>");
    } else {
        for paragraph in entry.docs.split("\n\n") {
            let _ = write!(page, "<p>{}</p>", escape(paragraph));
        }
    }
    page.push_str("</article>");
}

fn module_entries(
    session: &Session,
    module: &ModuleData,
    id: ModuleId,
    private: bool,
) -> Vec<Entry> {
    let world = &session.checked.world;
    let listed = |name: &str, public: bool| !name.is_empty() && (public || private);
    let mut entries = Vec::new();
    entries.extend(
        world
            .structs
            .iter()
            .filter(|info| info.module == id && listed(&info.name, info.public))
            .map(|info| struct_entry(world, info, private)),
    );
    entries.extend(
        world
            .enums
            .iter()
            .filter(|info| info.module == id && listed(&info.name, info.public))
            .map(|info| enum_entry(world, info, private)),
    );
    entries.extend(
        world
            .interfaces
            .iter()
            .filter(|info| info.module == id && listed(&info.name, info.public))
            .map(|info| interface_entry(world, module, info)),
    );
    entries.extend(
        world
            .fns
            .iter()
            .enumerate()
            .filter(|(position, info)| {
                info.module == id
                    && listed(&info.name, info.public)
                    && !world.is_derived(FnId(*position as u32))
            })
            .map(|(position, info)| {
                fn_entry(world, module, info, &session.checked.effects.fns[position])
            }),
    );
    entries.extend(
        world
            .consts
            .iter()
            .enumerate()
            .filter(|(_, info)| info.module == id && listed(&info.name, info.public))
            .map(|(position, info)| {
                let ty = display(&session.checked.const_tys[position], &show_with(world, &[]));
                entry_without_authority(
                    "let",
                    &info.name,
                    format!(": {ty}"),
                    Vec::new(),
                    &info.docs,
                    info.span,
                )
            }),
    );
    entries
}

fn push_authority(page: &mut String, entry: &Entry) {
    if entry.unknown {
        let found = if entry.inferred.is_empty() {
            "nothing found yet".to_string()
        } else {
            format!("uses {}", escape(&entry.inferred.join(", ")))
        };
        let _ = write!(
            page,
            "<p class=\"uses\">inferred: {found} (incomplete: a hole or unresolved call may add more)</p>"
        );
    } else if entry.inferred.is_empty() && entry.kind == "fn" {
        page.push_str(
            "<p class=\"authority-free\">inferred authority: none. This does not imply purity</p>",
        );
    } else if !entry.inferred.is_empty() {
        let _ = write!(
            page,
            "<p class=\"uses\">inferred: uses {}</p>",
            escape(&entry.inferred.join(", "))
        );
    }
    if let Some(fip) = entry.fip {
        let shown = if fip { "fip" } else { "not fip" };
        let _ = write!(page, "<p class=\"contract\">inferred: {shown}</p>");
    }
    if let Some(declared) = &entry.declared {
        let declared = if declared.is_empty() {
            "authority-free".to_string()
        } else {
            format!("uses {}", escape(&declared.join(", ")))
        };
        let _ = write!(
            page,
            "<p class=\"contract\">declared ceiling: {declared}</p>"
        );
    }
    if !entry.reserved.is_empty() {
        let _ = write!(
            page,
            "<p class=\"contract\">reserved headroom: {}</p>",
            escape(&entry.reserved.join(", "))
        );
    }
}

fn struct_entry(world: &World, info: &StructInfo, private: bool) -> Entry {
    let kind = if info.opaque && info.resource {
        "opaque resource"
    } else if info.opaque {
        "opaque struct"
    } else if info.resource {
        "resource"
    } else {
        "struct"
    };
    if info.opaque && !private {
        return entry_without_authority(
            kind,
            &info.name,
            String::new(),
            Vec::new(),
            &info.docs,
            info.span,
        );
    }
    let names = show_with(world, &info.generic_names);
    let fields: Vec<String> = info
        .fields
        .iter()
        .map(|(field, ty)| format!("    {field}: {}", display(ty, &names)))
        .collect();
    entry_without_authority(
        kind,
        &info.name,
        braced(&info.generic_names, &fields.join("\n")),
        function_type_notes(
            world,
            info.fields.iter().map(|(field, ty)| (field.as_str(), ty)),
        ),
        &info.docs,
        info.span,
    )
}

fn enum_entry(world: &World, info: &EnumInfo, private: bool) -> Entry {
    let kind = if info.opaque { "opaque enum" } else { "enum" };
    if info.opaque && !private {
        return entry_without_authority(
            kind,
            &info.name,
            String::new(),
            Vec::new(),
            &info.docs,
            info.span,
        );
    }
    let names = show_with(world, &info.generic_names);
    let variants: Vec<String> = info
        .variants
        .iter()
        .enumerate()
        .map(|(index, (variant, payload))| {
            if payload.is_empty() {
                return format!("    {variant}");
            }
            let labels = info.variant_labels(index as u32);
            let shown: Vec<String> = payload
                .iter()
                .enumerate()
                .map(|(field, ty)| match labels.get(field) {
                    Some(label) => format!("{label}: {}", display(ty, &names)),
                    None => display(ty, &names),
                })
                .collect();
            format!("    {variant}({})", shown.join(", "))
        })
        .collect();
    entry_without_authority(
        kind,
        &info.name,
        braced(&info.generic_names, &variants.join("\n")),
        Vec::new(),
        &info.docs,
        info.span,
    )
}

fn interface_entry(world: &World, module: &ModuleData, info: &InterfaceInfo) -> Entry {
    let names = RequirementNames {
        world,
        interface: info,
    };
    let requirements: Vec<String> = info
        .requirements
        .iter()
        .map(|requirement| requirement_line(world, module, &names, requirement))
        .collect();
    entry_without_authority(
        "interface",
        &info.name,
        braced(&info.generic_names, &requirements.join("\n")),
        Vec::new(),
        &info.docs,
        info.span,
    )
}

fn fn_entry(world: &World, module: &ModuleData, info: &FnInfo, effects: &FnEffects) -> Entry {
    let names = show_with(world, &info.generic_names);
    let patterns: Vec<&str> = info
        .params
        .iter()
        .map(|param| pattern_text(module, param))
        .collect();
    let params: Vec<String> = info
        .params
        .iter()
        .zip(&patterns)
        .map(|(param, pattern)| param_text(pattern, param, &names))
        .collect();
    let function_types = function_type_notes(
        world,
        patterns
            .iter()
            .copied()
            .zip(info.params.iter().map(|param| &param.ty))
            .chain([("result", &info.return_type)]),
    );
    let returned = return_suffix(&info.return_type, &names);
    let inferred = effect_paths(world, &effects.ground);
    let declared = info
        .uses_span
        .map(|_| effect_paths(world, &info.declared_effects));
    let reserved = declared
        .iter()
        .flatten()
        .filter(|effect| !inferred.contains(effect))
        .cloned()
        .collect();
    Entry {
        kind: "fn",
        name: info.name.clone(),
        signature: format!(
            "{}({}){returned}",
            generics_prefix(&info.generic_names),
            params.join(", ")
        ),
        inferred,
        declared,
        reserved,
        unknown: effects.unknown,
        function_types,
        fip: Some(effects.is_fip()),
        docs: info.docs.clone(),
        span: info.span,
    }
}

fn entry_without_authority(
    kind: &'static str,
    name: &str,
    signature: String,
    function_types: Vec<String>,
    docs: &str,
    span: Span,
) -> Entry {
    Entry {
        kind,
        name: name.to_string(),
        signature,
        inferred: Vec::new(),
        declared: None,
        reserved: Vec::new(),
        unknown: false,
        function_types,
        fip: None,
        docs: docs.to_string(),
        span,
    }
}

fn show_with<'world>(world: &'world World, generic_names: &'world [String]) -> WithParams<'world> {
    WithParams {
        names: world,
        params: generic_names,
    }
}

fn braced(generic_names: &[String], lines: &str) -> String {
    let prefix = generics_prefix(generic_names);
    if prefix.is_empty() {
        format!("{{\n{lines}\n}}")
    } else {
        format!("{prefix} {{\n{lines}\n}}")
    }
}

/// One note per top-level function type among `typed`: what a call may exercise there.
fn function_type_notes<'typed>(
    world: &World,
    typed: impl IntoIterator<Item = (&'typed str, &'typed Ty)>,
) -> Vec<String> {
    typed
        .into_iter()
        .filter_map(|(name, ty)| {
            let Ty::Fn(_, _, row) = ty else {
                return None;
            };
            Some(match row {
                Row::Forwarded => {
                    format!(
                        "{name}: a bare parameter, forwarding whatever the function passed does"
                    )
                }
                Row::Uses(row) if row.is_free() => {
                    format!("{name}: authority-free, a bare function type outside a parameter")
                }
                Row::Uses(row) => {
                    let mut paths: Vec<&str> = row
                        .effects()
                        .iter()
                        .map(|&id| world.effects.path(id))
                        .collect();
                    paths.sort_unstable();
                    format!("{name}: a call may exercise at most {}", paths.join(", "))
                }
                Row::Var(_) => format!("{name}: inferred"),
            })
        })
        .collect()
}

fn requirement_line(
    world: &World,
    module: &ModuleData,
    names: &RequirementNames<'_>,
    requirement: &RequirementInfo,
) -> String {
    let params: Vec<String> = requirement
        .params
        .iter()
        .map(|param| param_text(pattern_text(module, param), param, names))
        .collect();
    let returned = return_suffix(&requirement.return_type, names);
    let ceiling = effect_paths(world, &requirement.declared_effects);
    let uses = if ceiling.is_empty() {
        String::new()
    } else {
        format!(" uses {}", ceiling.join(", "))
    };
    format!(
        "    fn {}({}){returned}{uses}",
        requirement.name,
        params.join(", ")
    )
}

fn pattern_text<'module>(module: &'module ModuleData, param: &ParamSig) -> &'module str {
    module
        .lowered
        .module
        .pat(param.pattern)
        .span
        .text(&module.source)
}

fn param_text(pattern: &str, param: &ParamSig, names: &dyn TypeNames) -> String {
    let mode = param.mode_prefix();
    format!("{pattern}: {mode}{}", display(&param.ty, names))
}

fn return_suffix(ty: &Ty, names: &dyn TypeNames) -> String {
    if *ty == Ty::unit() {
        String::new()
    } else {
        format!(" -> {}", display(ty, names))
    }
}

fn effect_paths(world: &World, effects: &EffectSet) -> Vec<String> {
    world
        .effects
        .canonical(effects)
        .iter()
        .map(|effect| world.effects.path(effect).to_string())
        .collect()
}

fn generics_prefix(generic_names: &[String]) -> String {
    if generic_names.is_empty() {
        String::new()
    } else {
        format!("<{}>", generic_names.join(", "))
    }
}

#[cfg(test)]
mod tests;
