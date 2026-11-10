use std::collections::BTreeMap;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::schema::Version;
use super::{PACKAGE_FILE, refuse};

const MAX_ROUNDS: usize = 258;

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

pub(super) type Need = (Identity, Version);

fn raise(into: &mut BTreeMap<Identity, Version>, (identity, version): Need) {
    into.entry(identity)
        .and_modify(|held| *held = (*held).max(version))
        .or_insert(version);
}

/// For each identity the greatest minimum reachable from `root`, to the fixpoint of the selected members' requirements.
pub fn select(
    request: &CompilerRequest,
    root: &[Need],
    requirements: &mut Requirements<'_>,
) -> Result<Vec<Need>, CompilerError> {
    let mut memo: BTreeMap<Need, Vec<Need>> = BTreeMap::new();
    let mut selected = BTreeMap::new();
    for need in root {
        raise(&mut selected, need.clone());
    }
    for _ in 0..MAX_ROUNDS {
        request.poll()?;
        request.control().check_modules(selected.len() as u64)?;
        let mut next = BTreeMap::new();
        for need in root {
            raise(&mut next, need.clone());
        }
        for (identity, version) in &selected {
            request.work(1)?;
            let key = (identity.clone(), *version);
            if !memo.contains_key(&key) {
                request.nodes(1)?;
                let needs = requirements(identity, *version)?;
                memo.insert(key.clone(), needs);
            }
            for need in &memo[&key] {
                request.work(1)?;
                raise(&mut next, need.clone());
            }
        }
        if next == selected {
            return Ok(selected.into_iter().collect());
        }
        selected = next;
    }
    Err(refuse(
        "program-limit",
        PACKAGE_FILE,
        None,
        format_args!("the requirements do not settle within {MAX_ROUNDS} rounds"),
    ))
}
