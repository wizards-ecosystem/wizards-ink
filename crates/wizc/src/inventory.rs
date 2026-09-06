//! Compiler-derived inventory of the implicit prelude and standard primitives.

use std::collections::HashMap;

use crate::check::traits::TraitSet;
use crate::check::types::{BuiltinId, Ty, WithParams, display};
use crate::check::world::{
    self, DeterminismRequirement, ValueDef, builtin_behavior, builtin_cleanup_params,
    builtin_determinism, builtin_effects, builtin_normal_cleanup_params,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryEntry {
    pub scope: String,
    pub name: String,
    pub signature: String,
    pub implementation: &'static str,
    pub authority: String,
    pub behavior: String,
    pub deterministic_scope: &'static str,
}

pub fn standard_inventory() -> Result<Vec<InventoryEntry>, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let entries = standard_inventory_with_request(&request)?;
    request.try_publish()?;
    Ok(entries)
}

pub fn standard_inventory_with_request(
    request: &CompilerRequest,
) -> Result<Vec<InventoryEntry>, CompilerError> {
    let db = crate::RootDatabase::default();
    let module = crate::project::analyze_source_with_request(
        request,
        &db,
        "inventory",
        "inventory.wzi",
        String::new(),
    )?;
    let modules = crate::project::with_prelude_with_request(request, &db, vec![module])?;
    let checked = crate::project::check_modules_with_request(request, &db, &modules, 0)?;
    let world = &checked.world;

    let mut builtin_scopes = HashMap::new();
    for module in 1..world::STD_MODULES {
        for definition in world
            .module(crate::check::types::ModuleId(module as u32))
            .values
            .values()
        {
            if let ValueDef::Builtins(ids) = definition {
                for id in ids {
                    builtin_scopes.insert(*id, format!("std.{}", world.modules[module].name));
                }
            }
        }
    }

    let mut entries = Vec::new();
    for name in world::PRELUDE_TYPE_NAMES {
        entries.push(InventoryEntry {
            scope: "prelude".to_string(),
            name: (*name).to_string(),
            signature: type_signature(name).to_string(),
            implementation: "type",
            authority: "none".to_string(),
            behavior: "none".to_string(),
            deterministic_scope: "allowed",
        });
    }
    entries.push(InventoryEntry {
        scope: "std.fs".to_string(),
        name: "Error".to_string(),
        signature: "type Error".to_string(),
        implementation: "type",
        authority: "none".to_string(),
        behavior: "none".to_string(),
        deterministic_scope: "allowed",
    });

    for (index, builtin) in world.builtins.iter().enumerate() {
        let id = BuiltinId(index as u32);
        let scope = builtin_scopes
            .get(&id)
            .cloned()
            .unwrap_or_else(|| "prelude".to_string());
        entries.push(InventoryEntry {
            scope,
            name: builtin.name.to_string(),
            signature: builtin_signature(world, builtin),
            implementation: "primitive",
            authority: list(builtin_effects(builtin.kind).iter().copied()),
            behavior: builtin_behavior_description(builtin.kind),
            deterministic_scope: if builtin_normal_cleanup_params(builtin.kind).is_empty() {
                determinism(builtin_determinism(builtin.kind))
            } else {
                "checked with the concrete cleanup"
            },
        });
    }

    for (name, definition) in &world.prelude_values {
        let ValueDef::Variant(id, variant) = definition else {
            continue;
        };
        let info = world.enum_info(*id);
        let generic_names = (0..info.generics).map(type_parameter).collect::<Vec<_>>();
        let names = WithParams {
            names: world,
            params: &generic_names,
        };
        let result = Ty::Enum(*id, (0..info.generics).map(Ty::Param).collect::<Vec<_>>());
        let payload = &info.variants[*variant as usize].1;
        let prefix = if generic_names.is_empty() {
            String::new()
        } else {
            format!("<{}>", generic_names.join(", "))
        };
        let signature = if payload.is_empty() {
            format!("{name}{prefix}: {}", display(&result, &names))
        } else {
            format!(
                "fn {name}{prefix}({}) -> {}",
                payload
                    .iter()
                    .map(|ty| display(ty, &names))
                    .collect::<Vec<_>>()
                    .join(", "),
                display(&result, &names)
            )
        };
        entries.push(InventoryEntry {
            scope: "prelude".to_string(),
            name: name.clone(),
            signature,
            implementation: "variant",
            authority: "none".to_string(),
            behavior: "none".to_string(),
            deterministic_scope: "allowed",
        });
    }

    for ids in world.prelude_fns.values() {
        for id in ids {
            let info = world.fn_info(*id);
            let found = &checked.effects.fns[id.0 as usize];
            let names = WithParams {
                names: world,
                params: &info.generic_names,
            };
            let params = info
                .params
                .iter()
                .map(|param| {
                    let prefix = if param.inout { "inout " } else { "" };
                    format!("{prefix}{}", display(&param.ty, &names))
                })
                .collect::<Vec<_>>()
                .join(", ");
            let signature = format!(
                "fn {}{}({params}) -> {}",
                info.name,
                generics(&info.generic_names, &info.bounds),
                display(&info.ret, &names)
            );
            let authority = world.effects.render(&found.ground);
            let mut facts: Vec<String> = found
                .facets
                .iter()
                .map(|facet| facet.name().to_string())
                .collect();
            if !found.params.is_empty() {
                facts.push("forwards callback".to_string());
            }
            if let Some(cleanup) = cleanup_fact(
                found.cleanup_params.iter().copied(),
                &info.generic_names,
                "forwards cleanup",
            ) {
                facts.push(cleanup);
            }
            if found.unknown {
                facts.push("unknown".to_string());
            }
            facts.sort_unstable();
            entries.push(InventoryEntry {
                scope: "prelude".to_string(),
                name: info.name.clone(),
                signature,
                implementation: "Wizzy",
                authority: shown(authority),
                behavior: shown(facts.join(", ")),
                deterministic_scope: if found.unknown {
                    "rejected while unknown"
                } else if !found.params.is_empty() && !found.cleanup_params.is_empty() {
                    "checked with the concrete callback and cleanup"
                } else if !found.params.is_empty() {
                    "checked with the concrete callback"
                } else if !found.cleanup_params.is_empty() {
                    "checked with the concrete cleanup"
                } else {
                    "allowed"
                },
            });
        }
    }

    entries.sort_by(|left, right| {
        (&left.scope, &left.name, &left.signature).cmp(&(
            &right.scope,
            &right.name,
            &right.signature,
        ))
    });
    request.poll()?;
    Ok(entries)
}

pub fn standard_inventory_markdown() -> Result<String, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let markdown = standard_inventory_markdown_with_request(&request)?;
    request.try_publish()?;
    Ok(markdown)
}

pub fn standard_inventory_markdown_with_request(
    request: &CompilerRequest,
) -> Result<String, CompilerError> {
    let mut out = String::from(
        "<!-- Generated by wizc::inventory::standard_inventory_markdown. -->\n\
         # Prelude and primitive inventory\n\n\
         This snapshot is derived from the compiler tables and checked-in prelude. The test\n\
         suite rejects any surface, signature, authority, behavior, or deterministic-scope\n\
         change until this file is regenerated and reviewed.\n\n\
         | Scope | Name | Signature | Implementation | Authority | Behavior | `scope deterministic` |\n\
         | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for entry in standard_inventory_with_request(request)? {
        out.push_str(&format!(
            "| `{}` | `{}` | `{}` | {} | {} | {} | {} |\n",
            entry.scope,
            entry.name,
            entry.signature,
            entry.implementation,
            entry.authority,
            entry.behavior,
            entry.deterministic_scope,
        ));
    }
    out.push_str(
        "\n\
         `std.random` is **reproducible and not cryptographically secure**. Every draw comes from\n\
         one seeded generator, so a run replays exactly under `--seed` (ADR-0030), and that\n\
         property is the opposite of what a secret needs: the seed is the wall clock unless one\n\
         is given, and one observed output recovers every other. Never use it for a token, a\n\
         nonce, a key, or a password. The secure source is `std.secrets` under the sibling effect\n\
         `secrets`, so a manifest tells the two apart (ADR-0139); it arrives with the standard\n\
         library's outer ring (ROADMAP row G-134), and until it does, Wizzy has no way to make a\n\
         secret.\n",
    );
    request.poll()?;
    Ok(out)
}

fn builtin_signature(world: &world::World, builtin: &world::BuiltinSig) -> String {
    let names = (0..builtin.generics)
        .map(type_parameter)
        .collect::<Vec<_>>();
    let mut bounds = vec![TraitSet::new(); builtin.generics as usize];
    for (parameter, bound) in world::builtin_bounds(builtin.kind) {
        bounds[*parameter as usize].insert(*bound);
    }
    let names_with_types = WithParams {
        names: world,
        params: &names,
    };
    let params = builtin
        .params
        .iter()
        .enumerate()
        .map(|(index, ty)| {
            let prefix = if index == 0 && builtin.first_inout {
                "inout "
            } else {
                ""
            };
            format!("{prefix}{}", display(ty, &names_with_types))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "fn {}{}({params}) -> {}",
        builtin.name,
        generics(&names, &bounds),
        display(&builtin.ret, &names_with_types)
    )
}

fn type_signature(name: &str) -> &'static str {
    match name {
        "Int" => "type Int",
        "Float" => "type Float",
        "Bool" => "type Bool",
        "String" => "type String",
        "Range" => "type Range",
        "List" => "type List<T>",
        "Map" => "type Map<K: Hash + Copy, V>",
        "Set" => "type Set<T: Hash + Copy>",
        "Deque" => "type Deque<T>",
        "Heap" => "type Heap<T: Ord>",
        "Option" => "type Option<T>",
        "Result" => "type Result<T, E>",
        "ParseError" => "type ParseError",
        "Desc" => "type Desc<T>",
        "Task" => "type Task<T: Data>",
        "Channel" => "type Channel<T: Data>",
        "Caps" => "pub opaque type Caps",
        _ => unreachable!("the prelude type inventory is closed"),
    }
}

fn generics(names: &[String], bounds: &[TraitSet]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let rendered = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let mut written = bounds.get(index).cloned().unwrap_or_default();
            let implied: TraitSet = written
                .iter()
                .flat_map(|bound| bound.implied().iter().copied())
                .collect();
            written.retain(|bound| !implied.contains(bound));
            if written.is_empty() {
                name.clone()
            } else {
                format!(
                    "{name}: {}",
                    written
                        .iter()
                        .map(|bound| bound.name())
                        .collect::<Vec<_>>()
                        .join(" + ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("<{rendered}>")
}

fn type_parameter(index: u32) -> String {
    const NAMES: [&str; 7] = ["T", "U", "V", "W", "X", "Y", "Z"];
    NAMES
        .get(index as usize)
        .map_or_else(|| format!("T{index}"), |name| (*name).to_string())
}

fn builtin_behavior_description(kind: world::Builtin) -> String {
    let facts = builtin_behavior(kind);
    let mut names: Vec<String> = Vec::new();
    if facts.state {
        names.push("state".to_string());
    }
    if facts.suspend {
        names.push("suspend".to_string());
    }
    if facts.nondeterministic {
        names.push("nondeterministic".to_string());
    }
    if facts.terminate {
        names.push("terminate".to_string());
    }
    if facts.nonportable {
        names.push("nonportable".to_string());
    }
    let cleanup = builtin_cleanup_params(kind);
    let normal = builtin_normal_cleanup_params(kind);
    if let Some(fact) = cleanup_fact(
        cleanup
            .iter()
            .copied()
            .filter(|param| normal.contains(param)),
        &[],
        "forwards cleanup",
    ) {
        names.push(fact);
    }
    if let Some(fact) = cleanup_fact(
        cleanup
            .iter()
            .copied()
            .filter(|param| !normal.contains(param)),
        &[],
        "forwards cleanup on panic",
    ) {
        names.push(fact);
    }
    shown(names.join(", "))
}

fn cleanup_fact(
    params: impl IntoIterator<Item = u32>,
    names: &[String],
    prefix: &str,
) -> Option<String> {
    let params = params
        .into_iter()
        .map(|index| {
            names
                .get(index as usize)
                .cloned()
                .unwrap_or_else(|| type_parameter(index))
        })
        .collect::<Vec<_>>();
    (!params.is_empty()).then(|| format!("{prefix} {}", params.join(" + ")))
}

fn determinism(requirement: DeterminismRequirement) -> &'static str {
    match requirement {
        DeterminismRequirement::Allowed => "allowed",
        DeterminismRequirement::OneDriverOwner => "one runtime-driver owner",
        DeterminismRequirement::OneChannelSender => "one sender/close owner per channel",
        DeterminismRequirement::OneChannelReceiver => "one receiver owner per channel",
        DeterminismRequirement::Forbidden => "forbidden",
    }
}

fn list<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    shown(values.into_iter().collect::<Vec<_>>().join(", "))
}

fn shown(value: impl Into<String>) -> String {
    let value = value.into();
    if value.is_empty() {
        "none".to_string()
    } else {
        value
    }
}
