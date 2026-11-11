use std::collections::BTreeSet;

use crate::api::{RetireWithRequest as _, Session};
use crate::compiler_control::{CompilerError, CompilerRequest};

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
                native.extend(
                    declaration
                        .callable
                        .evidence
                        .iter()
                        .map(|fact| fact.class.clone()),
                );
            }
            facts[active.member] = Facts {
                declared: declared.into_iter().collect(),
                inferred: inferred.into_iter().collect(),
                native: native.into_iter().collect(),
            };
        }
        Ok(facts)
    })();
    manifest.retire_with_request(request)?;
    read
}
