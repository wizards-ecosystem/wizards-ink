use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use wizc::package::{
    Dependency, LOCK_FILE, Lock, LockSource, LockedPackage, Requirement, parse_package_file,
};
use wizexec::package::PACKAGE_FILE;

use super::Changes;

pub(super) struct Manifest {
    text: String,
    dependencies: Vec<Dependency>,
    lock: Option<Lock>,
}

impl Manifest {
    pub(super) fn read(root: &Path) -> Option<Self> {
        let request = crate::default_request();
        let text = fs::read_to_string(root.join(PACKAGE_FILE)).ok()?;
        let dependencies = parse_package_file(&request, PACKAGE_FILE, &text, true)
            .ok()?
            .dependencies;
        let lock = if dependencies.is_empty() {
            None
        } else {
            let text = fs::read_to_string(root.join(LOCK_FILE)).ok()?;
            Some(Lock::parse(&request, LOCK_FILE, &text).ok()?)
        };
        request.try_publish().ok()?;
        Some(Self {
            text,
            dependencies,
            lock,
        })
    }

    pub(super) fn len(&self) -> usize {
        self.dependencies.len()
    }

    pub(super) fn prune(&self, removed: &[bool], changes: &mut Changes) {
        let mut lines = self
            .dependencies
            .iter()
            .zip(removed)
            .filter_map(|(dependency, &remove)| remove.then_some(dependency.pos.line as usize))
            .peekable();
        let mut text = String::with_capacity(self.text.len());
        for (index, line) in self.text.split_inclusive('\n').enumerate() {
            if lines.next_if_eq(&(index + 1)).is_none() {
                text.push_str(line);
            } else if let Some(comment) = comment(line) {
                let indentation = line.len() - line.trim_start().len();
                text.push_str(&line[..indentation]);
                text.push_str(comment);
            }
        }
        changes.insert(PACKAGE_FILE.to_owned(), Some(text));
        if let Some(lock) = &self.lock {
            let kept = self
                .dependencies
                .iter()
                .zip(removed)
                .filter_map(|(dependency, &remove)| (!remove).then_some(dependency));
            if let Some(text) = prune_lock(lock, kept) {
                changes.insert(LOCK_FILE.to_owned(), Some(text));
            }
        }
    }
}

fn comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut bytes = line.bytes().enumerate();
    while let Some((at, byte)) = bytes.next() {
        match (quote, byte) {
            (None, b'#') => return Some(&line[at..]),
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(b'"'), b'\\') => {
                bytes.next();
            }
            (Some(delimiter), _) if delimiter == byte => quote = None,
            _ => {}
        }
    }
    None
}

fn satisfies(package: &LockedPackage, dependency: &Dependency) -> bool {
    package.name == dependency.key
        && match (&package.source, &dependency.requirement) {
            (LockSource::Path(actual), Requirement::Path(path)) => actual == path,
            (
                LockSource::Registry(actual),
                Requirement::Registry {
                    registry, version, ..
                },
            ) => {
                actual == registry
                    && package.version.major == version.major
                    && package.version >= *version
            }
            _ => false,
        }
}

fn prune_lock<'roots>(
    lock: &Lock,
    roots: impl Iterator<Item = &'roots Dependency>,
) -> Option<String> {
    let by_id: HashMap<_, _> = lock
        .packages
        .iter()
        .map(|package| (format!("{}@{}", package.name, package.version), package))
        .collect();
    let mut pending: Vec<_> = roots
        .filter_map(|dependency| {
            lock.packages
                .iter()
                .find(|package| satisfies(package, dependency))
        })
        .collect();
    let mut reachable = HashSet::new();
    while let Some(package) = pending.pop() {
        if reachable.insert((package.name.as_str(), package.version)) {
            pending.extend(
                package
                    .dependencies
                    .iter()
                    .filter_map(|id| by_id.get(id).copied()),
            );
        }
    }
    if reachable.len() == lock.packages.len() {
        return None;
    }
    let mut reduced = lock.clone();
    reduced
        .packages
        .retain(|package| reachable.contains(&(package.name.as_str(), package.version)));
    reduced
        .acknowledgments
        .retain(|ack| reachable.contains(&(ack.package.as_str(), ack.version)));
    Some(reduced.emit())
}
