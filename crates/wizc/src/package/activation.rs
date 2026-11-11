use std::collections::HashMap;
use std::sync::Arc;

use super::graph::PackageScope;
use super::resolution::Resolution;
use super::resolve::Identity;
use super::schema::{Dependency, Requirement, Target};

#[derive(Clone, Debug)]
pub(super) struct Active {
    pub member: usize,
    pub scope: Arc<PackageScope>,
}

#[derive(Clone, Debug)]
pub(super) struct Graph {
    pub root: Arc<PackageScope>,
    pub active: Vec<Active>,
}

fn target_of(identity: &Dependency) -> &[Target] {
    match &identity.requirement {
        Requirement::Registry { targets, .. } => targets,
        Requirement::Path(_) => &[],
    }
}

/// Which dependencies a graph follows: those active on a host, or every one whatever its targets.
#[derive(Clone, Copy)]
pub(super) enum Reach {
    Host(Option<Target>),
    Every,
}

pub(super) fn member_of(resolution: &Resolution, dependency: &Dependency) -> Option<usize> {
    match &dependency.requirement {
        Requirement::Registry {
            version, registry, ..
        } => resolution.find(&Identity::of(registry, &dependency.key, *version)),
        Requirement::Path(_) => resolution
            .members
            .iter()
            .position(|member| member.identity.is_path() && member.identity.name == dependency.key),
    }
}

fn is_active(dependency: &Dependency, reach: Reach) -> bool {
    let targets = target_of(dependency);
    match reach {
        Reach::Every => true,
        Reach::Host(host) => {
            targets.is_empty() || host.is_some_and(|host| targets.contains(&host))
        }
    }
}

/// The members reachable over the dependencies `reach` follows, each with the scope its modules import under.
pub(super) fn build(resolution: &Resolution, reach: Reach) -> Graph {
    let members = &resolution.members;
    let mut reached = vec![false; members.len()];
    let mut pending: Vec<usize> = resolution
        .root
        .dependencies
        .iter()
        .filter(|dependency| is_active(dependency, reach))
        .filter_map(|dependency| member_of(resolution, dependency))
        .collect();
    while let Some(index) = pending.pop() {
        if std::mem::replace(&mut reached[index], true) {
            continue;
        }
        pending.extend(
            members[index]
                .file
                .dependencies
                .iter()
                .filter(|dependency| is_active(dependency, reach))
                .filter_map(|dependency| member_of(resolution, dependency)),
        );
    }
    let mut held: HashMap<&str, u32> = HashMap::new();
    for index in (0..members.len()).filter(|index| reached[*index]) {
        *held.entry(&members[index].identity.name).or_default() += 1;
    }
    let label = |index: usize| {
        let identity = &members[index].identity;
        if held[identity.name.as_str()] == 1 {
            identity.name.clone()
        } else {
            format!("{}@{}", identity.name, identity.major)
        }
    };
    let scope = |own: String, file: &super::schema::PackageFile| {
        let mut dependencies: Vec<(String, String)> = file
            .dependencies
            .iter()
            .filter(|dependency| is_active(dependency, reach))
            .filter_map(|dependency| {
                let target = member_of(resolution, dependency)?;
                Some((dependency.key.clone(), label(target)))
            })
            .collect();
        dependencies.sort();
        Arc::new(PackageScope {
            label: own,
            dependencies,
        })
    };
    let root = scope(String::new(), &resolution.root);
    let active = (0..members.len())
        .filter(|index| reached[*index])
        .map(|index| Active {
            member: index,
            scope: scope(label(index), &members[index].file),
        })
        .collect();
    Graph { root, active }
}
