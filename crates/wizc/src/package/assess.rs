use std::collections::BTreeSet;

use crate::api::{RetireWithRequest as _, Session};
use crate::ast::{ForeignDef, ForeignKind, Item};
use crate::compiler_control::{CompilerError, CompilerRequest};

use crate::foreign::evidence::{EvidenceClass, binding_class};

use super::activation::{self, Reach};
use super::operations::finish;
use super::resolution::Resolution;
use super::store::Project;
use super::{owner_of, refuse};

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
                for item in &module.ast().items {
                    let Item::Foreign(def) = item else {
                        continue;
                    };
                    native.insert(foreign_fact(def));
                    if def.kind == ForeignKind::Component {
                        components.insert(def.origin.text.clone());
                    }
                }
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
