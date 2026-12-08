use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;

use wizexec::sha256::sha256_hex;

#[cfg(not(target_family = "wasm"))]
use super::lock::Acknowledgment;
use super::lock::{Lock, LockSource, LockedPackage};
use super::policy::{Disposition, Fact, Policy};

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Delta {
    pub fact: Fact,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub digest: String,
    pub disposition: Disposition,
    pub acknowledged: bool,
}

impl Delta {
    fn refused(&self) -> bool {
        self.disposition == Disposition::Deny && !self.acknowledged
    }
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Change {
    pub package: String,
    pub version: String,
    /// The version the lock held before, absent for a package it did not hold.
    pub previous: Option<String>,
    /// The packages from the direct dependency down to this one.
    pub via: Vec<String>,
    pub deltas: Vec<Delta>,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Report {
    pub root: String,
    pub changes: Vec<Change>,
    /// Locked versions their registry has since yanked, as `name@version`.
    pub yanked: Vec<String>,
    /// Names the registry holds that read like a dependency a refused `wzi add` asked for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn items(package: &LockedPackage, fact: Fact) -> Vec<String> {
    match fact {
        Fact::Declared => package.declared.clone(),
        Fact::Inferred => package.inferred.clone(),
        Fact::Native => package.native.clone(),
        Fact::Build => package.plugins.clone(),
        Fact::Provenance => {
            let mut held = vec![match &package.source {
                LockSource::Registry(name) => format!("registry {name}"),
                LockSource::Path(path) => format!("path {path}"),
            }];
            if let Some(provenance) = &package.provenance {
                held.push(format!("registry-key {}", provenance.registry));
                held.push(format!("publisher {}", provenance.publisher));
            }
            held
        }
        Fact::Artifacts => vec![format!("tree {}", package.tree)],
    }
}

/// The digest an acknowledgment binds: one fact of one version, as it stands.
pub fn fact_digest(package: &LockedPackage, fact: Fact) -> String {
    let mut held = items(package, fact);
    held.sort();
    let mut text = format!(
        "wizzy.fact-v1\n{}\n{}\n{}\n",
        package.name,
        package.version,
        fact.name()
    );
    text.push_str(&held.join("\n"));
    sha256_hex(text.as_bytes())
}

/// The rows of `lock` whose digest still names the fact they cover.
#[cfg(not(target_family = "wasm"))]
pub(super) fn standing(lock: &Lock) -> Vec<Acknowledgment> {
    lock.acknowledgments
        .iter()
        .filter(|held| {
            lock.packages.iter().any(|package| {
                package.name == held.package
                    && package.version == held.version
                    && fact_digest(package, held.fact) == held.digest
            })
        })
        .cloned()
        .collect()
}

fn attribution(lock: &Lock, direct: &[String]) -> Vec<Vec<String>> {
    let index: HashMap<String, usize> = lock
        .packages
        .iter()
        .enumerate()
        .map(|(at, package)| (format!("{}@{}", package.name, package.version), at))
        .collect();
    let mut paths: Vec<Option<Vec<String>>> = vec![None; lock.packages.len()];
    let mut pending = VecDeque::new();
    for name in direct {
        if let Some(&at) = index.get(name)
            && paths[at].is_none()
        {
            paths[at] = Some(vec![lock.packages[at].name.clone()]);
            pending.push_back(at);
        }
    }
    while let Some(at) = pending.pop_front() {
        let path = paths[at].clone().unwrap_or_default();
        for dependency in &lock.packages[at].dependencies {
            if let Some(&next) = index.get(dependency)
                && paths[next].is_none()
            {
                let mut through = path.clone();
                through.push(lock.packages[next].name.clone());
                paths[next] = Some(through);
                pending.push_back(next);
            }
        }
    }
    paths.into_iter().map(Option::unwrap_or_default).collect()
}

/// What an install of `after` over `before` changes in the six facts of every package, and what `policy` makes of each.
pub fn package_diff(before: &Lock, after: &Lock, direct: &[String], policy: &Policy) -> Report {
    let via = attribution(after, direct);
    let mut changes = Vec::new();
    for (at, package) in after.packages.iter().enumerate() {
        let held = before
            .packages
            .iter()
            .find(|held| held.name == package.name && held.version.major == package.version.major);
        let mut deltas = Vec::new();
        for fact in Fact::ALL {
            let now = items(package, fact);
            let was = held.map(|held| items(held, fact)).unwrap_or_default();
            let added: Vec<String> = now
                .iter()
                .filter(|item| !was.contains(item))
                .cloned()
                .collect();
            let removed: Vec<String> = was
                .iter()
                .filter(|item| !now.contains(item))
                .cloned()
                .collect();
            if added.is_empty() && removed.is_empty() {
                continue;
            }
            let digest = fact_digest(package, fact);
            let disposition = if added.is_empty() {
                Disposition::Allow
            } else {
                policy.of(fact)
            };
            let acknowledged = after.acknowledgments.iter().any(|row| {
                row.package == package.name
                    && row.version == package.version
                    && row.fact == fact
                    && row.digest == digest
            });
            deltas.push(Delta {
                fact,
                added,
                removed,
                digest,
                disposition,
                acknowledged,
            });
        }
        if !deltas.is_empty() {
            changes.push(Change {
                package: package.name.clone(),
                version: package.version.to_string(),
                previous: held.map(|held| held.version.to_string()),
                via: via[at].clone(),
                deltas,
            });
        }
    }
    Report {
        root: after.root.clone(),
        changes,
        yanked: after
            .packages
            .iter()
            .filter(|package| package.yanked)
            .map(|package| format!("{}@{}", package.name, package.version))
            .collect(),
        warnings: Vec::new(),
    }
}

impl Report {
    /// Every change a `deny` policy refuses until it is acknowledged.
    pub fn denied(&self) -> Vec<(&Change, &Delta)> {
        self.changes
            .iter()
            .flat_map(|change| change.deltas.iter().map(move |delta| (change, delta)))
            .filter(|(_, delta)| delta.refused())
            .collect()
    }

    /// The commands that accept each refused change.
    pub fn commands(&self) -> Vec<String> {
        self.denied()
            .into_iter()
            .map(|(change, delta)| {
                format!(
                    "wzi audit --acknowledge {}@{} {} {}",
                    change.package,
                    change.version,
                    delta.fact.name(),
                    delta.digest
                )
            })
            .collect()
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for warning in &self.warnings {
            let _ = writeln!(out, "warning[near-name]: {warning}");
        }
        if self.changes.is_empty() {
            out.push_str("no dependency fact changed\n");
        }
        for change in &self.changes {
            let _ = write!(out, "{} {}", change.package, change.version);
            match &change.previous {
                None => out.push_str(" (new)"),
                Some(was) if *was != change.version => {
                    let _ = write!(out, " (was {was})");
                }
                Some(_) => {}
            }
            let _ = write!(out, "  required by: {}", self.root);
            for name in &change.via {
                let _ = write!(out, " -> {name}");
            }
            out.push('\n');
            if change.previous.is_none() {
                for fact in Fact::ALL {
                    match change.deltas.iter().find(|delta| delta.fact == fact) {
                        Some(delta) => line(&mut out, delta),
                        None => {
                            let _ = writeln!(out, "  {:<10} none", fact.name());
                        }
                    }
                }
            } else {
                for delta in &change.deltas {
                    line(&mut out, delta);
                }
            }
        }
        for name in &self.yanked {
            let _ = writeln!(
                out,
                "yanked {name}: its registry no longer offers it and this lock still builds it"
            );
        }
        out.push_str("unchanged permissions never imply benign behavior\n");
        out
    }
}

fn line(out: &mut String, delta: &Delta) {
    let mut shown: Vec<String> = delta.added.iter().map(|item| format!("+{item}")).collect();
    shown.extend(delta.removed.iter().map(|item| format!("-{item}")));
    let mark = match (delta.disposition, delta.acknowledged) {
        (Disposition::Allow, _) => "",
        (Disposition::Warn, _) => "  WARN",
        (Disposition::Deny, true) => "  DENY (acknowledged)",
        (Disposition::Deny, false) => "  DENY",
    };
    let _ = writeln!(
        out,
        "  {:<10} {}{mark}",
        delta.fact.name(),
        shown.join(", ")
    );
}
