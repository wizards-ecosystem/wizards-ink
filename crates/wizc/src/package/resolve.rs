use std::collections::{BTreeMap, BTreeSet};

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::schema::Version;

type Requirements<'run> = dyn FnMut(&Identity, Version) -> Result<Vec<Need>, CompilerError> + 'run;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Identity {
    pub registry: String,
    pub name: String,
    pub major: u32,
}

impl Identity {
    pub fn of(registry: &str, name: &str, version: Version) -> Self {
        Self {
            registry: registry.to_string(),
            name: name.to_string(),
            major: version.major,
        }
    }

    pub fn is_path(&self) -> bool {
        self.registry.is_empty()
    }
}

pub type Need = (Identity, Version);

/// What an offline check found wrong with a lock.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Disagreement {
    NotLocked(Identity, Version),
    Below {
        identity: Identity,
        needed: Version,
        locked: Version,
    },
    Unneeded(Identity, Version),
}

fn raise(into: &mut BTreeMap<Identity, Version>, (identity, version): Need) {
    into.entry(identity)
        .and_modify(|held| *held = (*held).max(version))
        .or_insert(version);
}

/// For each identity the greatest minimum among every version reachable from `root`, superseded ones included.
pub fn select(
    request: &CompilerRequest,
    root: &[Need],
    requirements: &mut Requirements<'_>,
) -> Result<Vec<Need>, CompilerError> {
    let mut best = BTreeMap::new();
    let mut reached = BTreeSet::new();
    let mut pending: Vec<Need> = root.to_vec();
    while let Some(need) = pending.pop() {
        request.poll()?;
        request.work(1)?;
        if reached.contains(&need) {
            continue;
        }
        request.nodes(1)?;
        raise(&mut best, need.clone());
        request.control().check_modules(best.len() as u64)?;
        let needs = requirements(&need.0, need.1)?;
        reached.insert(need);
        for next in needs {
            request.work(1)?;
            if !reached.contains(&next) {
                pending.push(next);
            }
        }
    }
    Ok(best.into_iter().collect())
}

/// The part of `selected` the program can name: the identities reachable from `root` through the selected versions' own requirements.
pub fn reachable(
    request: &CompilerRequest,
    root: &[Need],
    selected: &[Need],
    needs: &dyn Fn(&Need) -> Vec<Need>,
) -> Result<Vec<Need>, CompilerError> {
    let held: BTreeMap<&Identity, Version> = selected
        .iter()
        .map(|(identity, version)| (identity, *version))
        .collect();
    let mut seen: BTreeSet<&Identity> = BTreeSet::new();
    let mut pending: Vec<&Identity> = root.iter().map(|(identity, _)| identity).collect();
    while let Some(identity) = pending.pop() {
        request.poll()?;
        request.work(1)?;
        let Some(&version) = held.get(identity) else {
            continue;
        };
        if !seen.insert(identity) {
            continue;
        }
        for (next, _) in &needs(&(identity.clone(), version)) {
            request.work(1)?;
            if let Some((key, _)) = held.get_key_value(next) {
                pending.push(key);
            }
        }
    }
    Ok(selected
        .iter()
        .filter(|(identity, _)| seen.contains(identity))
        .cloned()
        .collect())
}

/// Whether a lock holds up using only its members' own requirements: each need met, each member reachable.
pub fn verify(
    request: &CompilerRequest,
    root: &[Need],
    members: &[(Need, Vec<Need>)],
) -> Result<Option<Disagreement>, CompilerError> {
    let held: BTreeMap<&Identity, (Version, &[Need])> = members
        .iter()
        .map(|((identity, version), needs)| (identity, (*version, needs.as_slice())))
        .collect();
    let mut seen: BTreeSet<&Identity> = BTreeSet::new();
    let mut pending: Vec<&[Need]> = vec![root];
    while let Some(needs) = pending.pop() {
        request.poll()?;
        for (identity, needed) in needs {
            request.work(1)?;
            let Some((key, &(locked, next))) = held.get_key_value(identity) else {
                return Ok(Some(Disagreement::NotLocked(identity.clone(), *needed)));
            };
            if locked < *needed {
                return Ok(Some(Disagreement::Below {
                    identity: identity.clone(),
                    needed: *needed,
                    locked,
                }));
            }
            if seen.insert(key) {
                pending.push(next);
            }
        }
    }
    Ok(members
        .iter()
        .find(|((identity, _), _)| !seen.contains(identity))
        .map(|((identity, version), _)| Disagreement::Unneeded(identity.clone(), *version)))
}
