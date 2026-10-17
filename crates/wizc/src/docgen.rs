//! `wzi doc`: the documentation a program already carries.
//!
//! Everything here is read from the checker: signatures come from the resolved
//! types, effect facts and declared ceilings from the checked program, prose
//! from the `///` lines above each item. Nothing is re-derived from source text,
//! so a page cannot disagree with what the compiler would say
//! ([docs/design/tooling.md]).
//!
//! One self-contained HTML file, no assets and no scripts: a documentation
//! site that needs a build step is a documentation site nobody regenerates.

use serde::Serialize;

use crate::api::Session;
use crate::check::types::{Row, Ty, WithParams, display};
use crate::check::world::{RequirementNames, World};

/// One documented item, in the order the source declares it.
#[derive(Serialize)]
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
    /// What each function type in the signature lets a call exercise, which
    /// depends on where the type is written.
    pub function_types: Vec<String>,
    pub docs: String,
}

/// One note per top-level function type among `typed`, naming what a call of
/// a value of that type may exercise there.
fn function_type_notes<'a>(
    world: &World,
    typed: impl IntoIterator<Item = (&'a str, &'a Ty)>,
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

#[derive(Serialize)]
pub struct Module {
    pub name: String,
    pub items: Vec<Entry>,
}

/// Every documented item of every module, in declaration order.
///
/// `private` includes what a module keeps to itself, which is what you want
/// while writing it and not what you publish.
///
/// The HTML page is a rendering of this and the `--json` output is this, so
/// the two cannot disagree.
pub fn collect(session: &Session, private: bool) -> Vec<Module> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("docs.collect");
    let world = &session.checked.world;
    let mut modules: Vec<Module> = Vec::new();
    for index in 0..session.modules.len() {
        let id = crate::check::types::ModuleId((index + crate::check::world::STD_MODULES) as u32);
        if world.is_standard_module(id) {
            continue;
        }
        let name = world.module(id).name.clone();
        let mut entries = Vec::new();

        for info in world.structs.iter().filter(|s| s.module == id) {
            if info.name.is_empty() || (!info.is_pub && !private) {
                continue;
            }
            let sealed = info.is_opaque && !private;
            let names = show_with(world, &info.generic_names);
            let fields: Vec<String> = if sealed {
                Vec::new()
            } else {
                info.fields
                    .iter()
                    .map(|(field, ty)| format!("    {field}: {}", display(ty, &names)))
                    .collect()
            };
            entries.push(Entry {
                kind: if info.is_opaque && info.is_resource {
                    "opaque resource"
                } else if info.is_opaque {
                    "opaque struct"
                } else if info.is_resource {
                    "resource"
                } else {
                    "struct"
                },
                name: info.name.clone(),
                signature: if sealed {
                    String::new()
                } else {
                    braced(&info.generic_names, &fields.join("\n"))
                },
                inferred: Vec::new(),
                declared: None,
                reserved: Vec::new(),
                unknown: false,
                function_types: if sealed {
                    Vec::new()
                } else {
                    function_type_notes(
                        world,
                        info.fields.iter().map(|(field, ty)| (field.as_str(), ty)),
                    )
                },
                docs: info.docs.clone(),
            });
        }
        for info in world.enums.iter().filter(|e| e.module == id) {
            if info.name.is_empty() || (!info.is_pub && !private) {
                continue;
            }
            let sealed = info.is_opaque && !private;
            let names = show_with(world, &info.generic_names);
            let variants: Vec<String> = if sealed {
                Vec::new()
            } else {
                info.variants
                    .iter()
                    .enumerate()
                    .map(|(index, (variant, payload))| {
                        if payload.is_empty() {
                            format!("    {variant}")
                        } else {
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
                        }
                    })
                    .collect()
            };
            entries.push(Entry {
                kind: if info.is_opaque {
                    "opaque enum"
                } else {
                    "enum"
                },
                name: info.name.clone(),
                signature: if sealed {
                    String::new()
                } else {
                    braced(&info.generic_names, &variants.join("\n"))
                },
                inferred: Vec::new(),
                declared: None,
                reserved: Vec::new(),
                unknown: false,
                function_types: Vec::new(),
                docs: info.docs.clone(),
            });
        }
        for info in world.interfaces.iter().filter(|i| i.module == id) {
            if info.name.is_empty() || (!info.is_pub && !private) {
                continue;
            }
            let names = RequirementNames {
                world,
                interface: info,
            };
            let requirements: Vec<String> = info
                .requirements
                .iter()
                .map(|requirement| {
                    let params: Vec<String> = requirement
                        .params
                        .iter()
                        .map(|p| {
                            let inout = if p.inout { "inout " } else { "" };
                            let pattern = session.modules[index]
                                .lowered
                                .module
                                .pat(p.pattern)
                                .span
                                .text(&session.modules[index].source);
                            format!("{pattern}: {inout}{}", display(&p.ty, &names))
                        })
                        .collect();
                    let ret = if requirement.ret == Ty::unit() {
                        String::new()
                    } else {
                        format!(" -> {}", display(&requirement.ret, &names))
                    };
                    let ceiling: Vec<String> = world
                        .effects
                        .canonical(&requirement.declared_effects)
                        .iter()
                        .map(|effect| world.effects.path(effect).to_string())
                        .collect();
                    let uses = if ceiling.is_empty() {
                        String::new()
                    } else {
                        format!(" uses {}", ceiling.join(", "))
                    };
                    format!(
                        "    fn {}({}){ret}{uses}",
                        requirement.name,
                        params.join(", ")
                    )
                })
                .collect();
            entries.push(Entry {
                kind: "interface",
                name: info.name.clone(),
                signature: braced(&info.generic_names, &requirements.join("\n")),
                inferred: Vec::new(),
                declared: None,
                reserved: Vec::new(),
                unknown: false,
                function_types: Vec::new(),
                docs: info.docs.clone(),
            });
        }
        for (position, info) in world.fns.iter().enumerate() {
            if info.module != id || info.name.is_empty() || (!info.is_pub && !private) {
                continue;
            }
            let names = show_with(world, &info.generic_names);
            let patterns: Vec<&str> = info
                .params
                .iter()
                .map(|p| {
                    session.modules[index]
                        .lowered
                        .module
                        .pat(p.pattern)
                        .span
                        .text(&session.modules[index].source)
                })
                .collect();
            let params: Vec<String> = info
                .params
                .iter()
                .zip(&patterns)
                .map(|(p, pattern)| {
                    let inout = if p.inout { "inout " } else { "" };
                    format!("{pattern}: {inout}{}", display(&p.ty, &names))
                })
                .collect();
            let function_types = function_type_notes(
                world,
                patterns
                    .iter()
                    .copied()
                    .zip(info.params.iter().map(|p| &p.ty))
                    .chain([("result", &info.ret)]),
            );
            let ret = if info.ret == Ty::unit() {
                String::new()
            } else {
                format!(" -> {}", display(&info.ret, &names))
            };
            let found = &session.checked.effects.fns[position];
            let inferred: Vec<String> = world
                .effects
                .canonical(&found.ground)
                .iter()
                .map(|effect| world.effects.path(effect).to_string())
                .collect();
            let declared: Option<Vec<String>> = info.uses_span.map(|_| {
                world
                    .effects
                    .canonical(&info.declared_effects)
                    .iter()
                    .map(|effect| world.effects.path(effect).to_string())
                    .collect()
            });
            let reserved = declared
                .iter()
                .flatten()
                .filter(|effect| !inferred.contains(effect))
                .cloned()
                .collect();
            entries.push(Entry {
                kind: "fn",
                name: info.name.clone(),
                signature: format!(
                    "{}({}){ret}",
                    generics_prefix(&info.generic_names),
                    params.join(", ")
                ),
                inferred,
                declared,
                reserved,
                unknown: found.unknown,
                function_types,
                docs: info.docs.clone(),
            });
        }
        for info in world.consts.iter().filter(|c| c.module == id) {
            if info.name.is_empty() || (!info.is_pub && !private) {
                continue;
            }
            entries.push(Entry {
                kind: "let",
                name: info.name.clone(),
                signature: String::new(),
                inferred: Vec::new(),
                declared: None,
                reserved: Vec::new(),
                unknown: false,
                function_types: Vec::new(),
                docs: info.docs.clone(),
            });
        }

        if !entries.is_empty() {
            modules.push(Module {
                name,
                items: entries,
            });
        }
    }
    modules
}

/// Renders every public item of every module to one HTML page.
pub fn render(session: &Session, private: bool) -> String {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("docs.render");
    let modules = collect(session, private);
    let mut page = String::new();
    page.push_str(HEAD);

    page.push_str("<nav><h1>Wizzy</h1><ul>");
    for module in &modules {
        page.push_str(&format!(
            "<li><a href=\"#{0}\">{0}</a></li>",
            escape(&module.name)
        ));
    }
    page.push_str("</ul></nav><main>");

    if modules.is_empty() {
        page.push_str(
            "<p class=\"empty\">Nothing public to document yet: <code>--private</code> \
             renders what a module keeps to itself as well.</p>",
        );
    }
    for module in &modules {
        page.push_str(&format!(
            "<section id=\"{0}\"><h2>{0}</h2>",
            escape(&module.name)
        ));
        for entry in &module.items {
            page.push_str("<article><h3><span class=\"kw\">");
            page.push_str(entry.kind);
            page.push_str("</span> ");
            page.push_str(&escape(&entry.name));
            page.push_str("</h3>");
            if !entry.signature.is_empty() {
                page.push_str(&format!("<pre>{}</pre>", escape(&entry.signature)));
            }
            if entry.unknown {
                let found = if entry.inferred.is_empty() {
                    "nothing found yet".to_string()
                } else {
                    format!("uses {}", escape(&entry.inferred.join(", ")))
                };
                page.push_str(&format!(
                    "<p class=\"uses\">inferred: {found} (incomplete: a hole or unresolved call may add more)</p>"
                ));
            } else if entry.inferred.is_empty() && entry.kind == "fn" {
                page.push_str(
                    "<p class=\"authority-free\">inferred authority: none. This does not imply purity</p>",
                );
            } else if !entry.inferred.is_empty() {
                page.push_str(&format!(
                    "<p class=\"uses\">inferred: uses {}</p>",
                    escape(&entry.inferred.join(", "))
                ));
            }
            if let Some(declared) = &entry.declared {
                let declared = if declared.is_empty() {
                    "authority-free".to_string()
                } else {
                    format!("uses {}", escape(&declared.join(", ")))
                };
                page.push_str(&format!(
                    "<p class=\"contract\">declared ceiling: {declared}</p>"
                ));
            }
            if !entry.reserved.is_empty() {
                page.push_str(&format!(
                    "<p class=\"contract\">reserved headroom: {}</p>",
                    escape(&entry.reserved.join(", "))
                ));
            }
            for note in &entry.function_types {
                page.push_str(&format!("<p class=\"contract\">{}</p>", escape(note)));
            }
            if entry.docs.is_empty() {
                page.push_str("<p class=\"undocumented\">undocumented</p>");
            } else {
                for paragraph in entry.docs.split("\n\n") {
                    page.push_str(&format!("<p>{}</p>", escape(paragraph)));
                }
            }
            page.push_str("</article>");
        }
        page.push_str("</section>");
    }
    page.push_str("</main></body></html>\n");
    page
}

fn show_with<'a>(world: &'a World, generic_names: &'a [String]) -> WithParams<'a> {
    WithParams {
        names: world,
        params: generic_names,
    }
}

fn generics_prefix(generic_names: &[String]) -> String {
    if generic_names.is_empty() {
        String::new()
    } else {
        format!("<{}>", generic_names.join(", "))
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

/// Escapes for both text and attribute position: a module name reaches both.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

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

#[cfg(test)]
mod tests {
    use crate::api::Session;
    use crate::project;

    /// A public interface is documented with each requirement's signature and
    /// ceiling; a private one only when the page includes private items.
    #[test]
    fn an_interface_is_documented_with_its_requirements() {
        let source = "/// Says what a value is.
pub interface Describe {
    fn describe(value: Self) -> String
    fn tell(value: Self, prefix: String) uses io
}

interface Hidden {
    fn hide(value: Self) -> Int
}
";
        let modules =
            vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
        let session = Session::from_modules(modules, 0).unwrap();
        let public = super::collect(&session, false);
        let interfaces: Vec<_> = public[0]
            .items
            .iter()
            .filter(|entry| entry.kind == "interface")
            .collect();
        assert_eq!(interfaces.len(), 1);
        assert_eq!(interfaces[0].name, "Describe");
        assert!(interfaces[0].docs.contains("Says what a value is."));
        assert_eq!(
            interfaces[0].signature,
            "{\n    fn describe(value: Self) -> String\n    fn tell(value: Self, prefix: String) uses io\n}"
        );
        let private = super::collect(&session, true);
        assert_eq!(
            private[0]
                .items
                .iter()
                .filter(|entry| entry.kind == "interface")
                .count(),
            2
        );
    }
}
