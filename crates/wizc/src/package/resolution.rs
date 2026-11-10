use std::collections::BTreeMap;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::lock::{Lock, LockSource, LockedPackage};
use super::resolve::{Identity, Need, select};
use super::schema::{PackageFile, Requirement, Version, confusable_key};
use super::{PACKAGE_FILE, refuse};

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Fetched {
    pub file: PackageFile,
    pub tree: String,
}

pub(super) trait Provider {
    fn fetch(
        &mut self,
        request: &CompilerRequest,
        identity: &Identity,
        version: Version,
    ) -> Result<Fetched, CompilerError>;

    fn path_source(&self, name: &str) -> Option<String>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Member {
    pub identity: Identity,
    pub version: Version,
    pub tree: String,
    pub path: Option<String>,
    pub file: PackageFile,
}

impl Member {
    pub(super) fn source(&self) -> LockSource {
        match &self.path {
            Some(path) => LockSource::Path(path.clone()),
            None => LockSource::Registry(self.identity.registry.clone()),
        }
    }

    pub(super) fn needs(file: &PackageFile) -> Vec<Need> {
        file.dependencies
            .iter()
            .filter_map(|dependency| match &dependency.requirement {
                Requirement::Registry {
                    version, registry, ..
                } => Some((Identity::of(registry, &dependency.key, *version), *version)),
                Requirement::Path(_) => None,
            })
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Resolution {
    pub root: PackageFile,
    pub members: Vec<Member>,
}

impl Resolution {
    pub(super) fn lock(&self, toolchain: &str) -> Lock {
        Lock::new(
            toolchain,
            &self.root.name,
            self.members
                .iter()
                .map(|member| LockedPackage {
                    name: member.identity.name.clone(),
                    version: member.version,
                    source: member.source(),
                    tree: member.tree.clone(),
                })
                .collect(),
        )
    }

    pub(super) fn find(&self, identity: &Identity) -> Option<usize> {
        self.members
            .binary_search_by(|member| member.identity.cmp(identity))
            .ok()
    }

    pub(super) fn edges(&self, file: &PackageFile) -> Vec<(String, usize)> {
        Member::needs(file)
            .into_iter()
            .filter_map(|(identity, _)| Some((identity.name.clone(), self.find(&identity)?)))
            .collect()
    }
}

pub(super) fn resolve(
    request: &CompilerRequest,
    root: &PackageFile,
    provider: &mut dyn Provider,
) -> Result<Resolution, CompilerError> {
    let mut needs = Member::needs(root);
    for dependency in &root.dependencies {
        if let Requirement::Path(_) = dependency.requirement {
            let probe = Identity {
                registry: String::new(),
                name: dependency.key.clone(),
                major: 0,
            };
            let fetched = provider.fetch(
                request,
                &probe,
                Version {
                    major: 0,
                    minor: 0,
                    patch: 0,
                },
            )?;
            needs.push((
                Identity::of("", &dependency.key, fetched.file.version),
                fetched.file.version,
            ));
        }
    }
    let mut fetched: BTreeMap<Need, Fetched> = BTreeMap::new();
    let selected = select(request, &needs, &mut |identity, version| {
        let found = provider.fetch(request, identity, version)?;
        let wanted = Member::needs(&found.file);
        fetched.insert((identity.clone(), version), found);
        Ok(wanted)
    })?;
    let mut members = Vec::with_capacity(selected.len());
    for (identity, version) in selected {
        request.work(1)?;
        let Some(found) = fetched.remove(&(identity.clone(), version)) else {
            continue;
        };
        let path = if identity.is_path() {
            provider.path_source(&identity.name)
        } else {
            None
        };
        members.push(Member {
            identity,
            version,
            tree: found.tree,
            path,
            file: found.file,
        });
    }
    let resolution = Resolution {
        root: root.clone(),
        members,
    };
    check(request, &resolution)?;
    Ok(resolution)
}

fn check(request: &CompilerRequest, resolution: &Resolution) -> Result<(), CompilerError> {
    let members = &resolution.members;
    for (index, member) in members.iter().enumerate() {
        request.work(1 + index as u64)?;
        let name = &member.identity.name;
        if *name == resolution.root.name {
            return Err(refuse(
                "self-dependency",
                PACKAGE_FILE,
                None,
                format_args!("`{name}` is the root package and also one of its own dependencies"),
            ));
        }
        for other in &members[..index] {
            let other_name = &other.identity.name;
            if name == other_name {
                let (code, why) = if member.identity.major == other.identity.major {
                    (
                        "package-identity-mismatch",
                        format!(
                            "`{name}` {} comes from registries `{}` and `{}`: one name is one package",
                            member.identity.major,
                            other.identity.registry,
                            member.identity.registry
                        ),
                    )
                } else {
                    (
                        "two-majors-in-one-build",
                        format!(
                            "`{name}` is needed at majors {} and {}: a build holds one major of a package, so move the dependents to one",
                            other.identity.major, member.identity.major
                        ),
                    )
                };
                return Err(refuse(code, PACKAGE_FILE, None, format_args!("{why}")));
            }
            if name != other_name && confusable_key(name) == confusable_key(other_name) {
                return Err(refuse(
                    "confusable-name",
                    PACKAGE_FILE,
                    None,
                    format_args!("`{name}` reads like `{other_name}`: a build holds one of them"),
                ));
            }
        }
    }
    cycle(request, resolution)
}

fn cycle(request: &CompilerRequest, resolution: &Resolution) -> Result<(), CompilerError> {
    let edges: Vec<Vec<usize>> = resolution
        .members
        .iter()
        .map(|member| {
            resolution
                .edges(&member.file)
                .into_iter()
                .map(|(_, to)| to)
                .collect()
        })
        .collect();
    let mut state = vec![0u8; edges.len()];
    for start in 0..edges.len() {
        let mut stack = vec![(start, 0usize)];
        let mut path = Vec::new();
        while let Some(&(node, next)) = stack.last() {
            request.work(1)?;
            if next == 0 {
                match state[node] {
                    2 => {
                        stack.pop();
                        continue;
                    }
                    1 => {
                        let from = path.iter().position(|held| *held == node).unwrap_or(0);
                        let names: Vec<&str> = path[from..]
                            .iter()
                            .chain(std::iter::once(&node))
                            .map(|index| resolution.members[*index].identity.name.as_str())
                            .collect();
                        return Err(refuse(
                            "dependency-cycle",
                            PACKAGE_FILE,
                            None,
                            format_args!("packages depend on each other: {}", names.join(" -> ")),
                        ));
                    }
                    _ => {
                        state[node] = 1;
                        path.push(node);
                    }
                }
            }
            if let Some(&to) = edges[node].get(next) {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
                stack.push((to, 0));
            } else {
                state[node] = 2;
                path.pop();
                stack.pop();
            }
        }
    }
    Ok(())
}
