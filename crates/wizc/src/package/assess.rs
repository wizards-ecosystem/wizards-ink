use std::collections::BTreeSet;

use crate::api::{RetireWithRequest as _, Session};
use crate::ast::{ForeignDef, ForeignKind, Item};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::db::RootDatabase;

use crate::foreign::evidence::binding_class;
use wizir::foreign::evidence::EvidenceClass;

use super::activation::{self, Reach};
use super::operations::{finish, sources_of};
use super::refuse;
use super::resolution::{Member, Resolution};
use super::store::Project;
use wizir::run_world::owner_of;

/// What the checked source of one package declares, exercises and reaches natively.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Facts {
    pub declared: Vec<String>,
    pub inferred: Vec<String>,
    pub native: Vec<String>,
    /// The artifact each `component` declaration loads, sorted.
    pub components: Vec<String>,
}

/// A foreign declaration as fact 3 states it: the evidence class its contract claims, then what it is and the artifact it loads.
fn foreign_fact(def: &ForeignDef) -> String {
    let (class, kind) = match def.kind {
        ForeignKind::Component => (EvidenceClass::ComponentEnforced, "component"),
        ForeignKind::Binding => (binding_class(def), "binding"),
    };
    format!(
        "{} {kind} {} {}",
        class.name(),
        def.name.text,
        def.origin.text
    )
}

/// Fact 3 of the foreign declarations among `items`, and the artifact each component declaration loads.
fn foreign_facts(items: &[Item], native: &mut BTreeSet<String>, components: &mut BTreeSet<String>) {
    for item in items {
        let Item::Foreign(def) = item else {
            continue;
        };
        native.insert(foreign_fact(def));
        if def.kind == ForeignKind::Component {
            components.insert(def.origin.text.clone());
        }
    }
}

/// The native fact and the component artifacts of a member, read from the syntax of its own verified sources,
/// so loading a lock holds what it records to the package and decides policy on what the package declares ([ADR-0223]).
pub(super) fn declared_foreign(
    request: &CompilerRequest,
    member: &Member,
) -> Result<(Vec<String>, Vec<String>), CompilerError> {
    let directory = member
        .path
        .clone()
        .unwrap_or_else(|| Project::cache_path(&member.tree));
    let mut native = BTreeSet::new();
    let mut components = BTreeSet::new();
    for (name, text) in sources_of(&member.files, &directory)? {
        request.work(1)?;
        let stem = name.strip_suffix(".wzi").unwrap_or(&name);
        let module = crate::project::analyze_source_with_request(
            request,
            &RootDatabase::default(),
            stem,
            &format!("src/{name}"),
            text,
            member.file.level,
        )?;
        foreign_facts(&module.ast().items, &mut native, &mut components);
    }
    Ok((
        native.into_iter().collect(),
        components.into_iter().collect(),
    ))
}

/// The facts of every member, in member order, read from the authority manifest of the project with the whole build list loaded.
pub(super) fn assess(
    request: &CompilerRequest,
    project: &Project,
    resolution: &Resolution,
) -> Result<Vec<Facts>, CompilerError> {
    if resolution.members.is_empty() {
        return Ok(Vec::new());
    }
    let graph = activation::build(resolution, Reach::Every);
    let loaded = finish(resolution, &graph, None)?;
    let session = Session::open_project_staged_with_request(request, &project.root, &loaded)?;
    let manifest = crate::authority::manifest_with_request(&session, request)?;
    let read = (|| {
        let mut facts = vec![Facts::default(); resolution.members.len()];
        for (active, member) in graph.active.iter().zip(&loaded.members) {
            request.work(1)?;
            let mut declared = BTreeSet::new();
            let mut inferred = BTreeSet::new();
            let mut native = BTreeSet::new();
            let mut components = BTreeSet::new();
            for declaration in &manifest.package.declarations {
                if owner_of(&declaration.module) != member.scope.label {
                    continue;
                }
                request.work(1)?;
                if declaration.callable.unknown {
                    return Err(refuse(
                        "unassessable-authority",
                        &project.root.display().to_string(),
                        None,
                        format_args!(
                            "the authority of `{}.{}` cannot be read: it reaches code that does not resolve",
                            declaration.module, declaration.name
                        ),
                    ));
                }
                declared.extend(declaration.callable.declared.iter().flatten().cloned());
                inferred.extend(declaration.callable.inferred.iter().cloned());
            }
            for module in &session.modules {
                request.work(1)?;
                if owner_of(&module.name) != member.scope.label {
                    continue;
                }
                foreign_facts(&module.ast().items, &mut native, &mut components);
            }
            facts[active.member] = Facts {
                declared: declared.into_iter().collect(),
                inferred: inferred.into_iter().collect(),
                native: native.into_iter().collect(),
                components: components.into_iter().collect(),
            };
        }
        Ok(facts)
    })();
    manifest.retire_with_request(request)?;
    read
}
