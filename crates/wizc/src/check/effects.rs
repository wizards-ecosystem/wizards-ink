//! Effects: the static labels a `uses` clause renders.
//!
//! The compiler has no built-in effect list ([docs/design/effects.md]). Effects
//! are *declared* — by the std modules that own the primitives, and by any
//! module writing `effect ai`. Declaring `fs.read` also declares the namespace
//! `fs`, which is what makes `uses fs` a rollup of everything under it.

use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectId(pub u32);

#[derive(Debug)]
struct EffectInfo {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
}

/// Every effect known to a program, as a forest of dotted paths.
#[derive(Default, Debug)]
pub struct Effects {
    infos: Vec<EffectInfo>,
    by_path: HashMap<String, EffectId>,
}

impl Effects {
    /// Declares `path` and every namespace above it, returning the leaf.
    pub fn declare(&mut self, path: &str) -> EffectId {
        if let Some(id) = self.by_path.get(path) {
            return *id;
        }
        let parent = path.rfind('.').map(|dot| self.declare(&path[..dot]));
        let id = EffectId(self.infos.len() as u32);
        self.infos.push(EffectInfo {
            path: path.to_string(),
            parent,
            children: Vec::new(),
        });
        self.by_path.insert(path.to_string(), id);
        if let Some(parent) = parent {
            self.infos[parent.0 as usize].children.push(id);
        }
        id
    }

    pub fn lookup(&self, path: &str) -> Option<EffectId> {
        self.by_path.get(path).copied()
    }

    pub fn path(&self, id: EffectId) -> &str {
        &self.infos[id.0 as usize].path
    }

    pub fn parent(&self, id: EffectId) -> Option<EffectId> {
        self.infos[id.0 as usize].parent
    }

    pub fn children(&self, id: EffectId) -> &[EffectId] {
        &self.infos[id.0 as usize].children
    }

    pub fn all(&self) -> impl Iterator<Item = EffectId> + '_ {
        (0..self.infos.len()).map(|i| EffectId(i as u32))
    }

    /// Whether `outer` is `inner` or one of its ancestors — `uses fs` covers
    /// `fs.read`.
    pub fn covers(&self, outer: EffectId, inner: EffectId) -> bool {
        let mut cursor = Some(inner);
        while let Some(id) = cursor {
            if id == outer {
                return true;
            }
            cursor = self.parent(id);
        }
        false
    }

    /// The one spelling of a set: children absorbed into a present ancestor,
    /// and a namespace rolled up once every effect under it is present.
    pub fn canonical(&self, set: &EffectSet) -> EffectSet {
        let mut current: BTreeSet<EffectId> = set.0.clone();
        loop {
            let mut rolled = current.clone();
            for id in self.all() {
                let children = self.children(id);
                if children.is_empty() || rolled.contains(&id) {
                    continue;
                }
                if children.iter().all(|c| self.covered_by(&rolled, *c)) {
                    rolled.insert(id);
                }
            }
            let pruned: BTreeSet<EffectId> = rolled
                .iter()
                .copied()
                .filter(|id| {
                    !self
                        .ancestors(*id)
                        .any(|ancestor| ancestor != *id && rolled.contains(&ancestor))
                })
                .collect();
            if pruned == current {
                return EffectSet(pruned);
            }
            current = pruned;
        }
    }

    fn ancestors(&self, id: EffectId) -> impl Iterator<Item = EffectId> + '_ {
        let mut cursor = Some(id);
        std::iter::from_fn(move || {
            let current = cursor?;
            cursor = self.parent(current);
            Some(current)
        })
    }

    fn covered_by(&self, set: &BTreeSet<EffectId>, id: EffectId) -> bool {
        self.ancestors(id).any(|a| set.contains(&a))
            || (!self.children(id).is_empty()
                && self.children(id).iter().all(|c| self.covered_by(set, *c)))
    }

    /// `uses` rendering: canonical, sorted by path.
    pub fn render(&self, set: &EffectSet) -> String {
        let mut paths: Vec<&str> = self
            .canonical(set)
            .0
            .iter()
            .map(|id| self.path(*id))
            .collect();
        paths.sort_unstable();
        paths.join(", ")
    }

    /// The `uses ...` clause text for a set, or the empty string when a bare
    /// signature is the honest answer.
    pub fn clause(&self, set: &EffectSet) -> String {
        if set.is_empty() {
            String::new()
        } else {
            format!("uses {}", self.render(set))
        }
    }
}

/// A set of effects. Canonical form is imposed by [`Effects::canonical`], never
/// by construction, so unions stay cheap.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct EffectSet(pub BTreeSet<EffectId>);

impl EffectSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn of(ids: impl IntoIterator<Item = EffectId>) -> Self {
        EffectSet(ids.into_iter().collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn insert(&mut self, id: EffectId) -> bool {
        self.0.insert(id)
    }

    pub fn extend(&mut self, other: &EffectSet) -> bool {
        let before = self.0.len();
        self.0.extend(other.0.iter().copied());
        self.0.len() != before
    }

    pub fn iter(&self) -> impl Iterator<Item = EffectId> + '_ {
        self.0.iter().copied()
    }

    pub fn contains(&self, id: EffectId) -> bool {
        self.0.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn std_effects() -> Effects {
        let mut effects = Effects::default();
        effects.declare("io");
        effects.declare("fs.read");
        effects.declare("fs.write");
        effects.declare("net");
        effects
    }

    #[test]
    fn declaring_a_leaf_declares_its_namespace() {
        let effects = std_effects();
        let fs = effects.lookup("fs").expect("namespace declared");
        let read = effects.lookup("fs.read").expect("leaf declared");
        assert!(effects.covers(fs, read));
        assert!(!effects.covers(read, fs));
    }

    #[test]
    fn a_full_namespace_rolls_up() {
        let effects = std_effects();
        let read = effects.lookup("fs.read").unwrap();
        let write = effects.lookup("fs.write").unwrap();
        let io = effects.lookup("io").unwrap();
        let set = EffectSet::of([read, write, io]);
        assert_eq!(effects.render(&set), "fs, io");
    }

    #[test]
    fn a_partial_namespace_does_not() {
        let effects = std_effects();
        let read = effects.lookup("fs.read").unwrap();
        let io = effects.lookup("io").unwrap();
        assert_eq!(effects.render(&EffectSet::of([read, io])), "fs.read, io");
    }

    #[test]
    fn an_ancestor_absorbs_its_children() {
        let effects = std_effects();
        let fs = effects.lookup("fs").unwrap();
        let read = effects.lookup("fs.read").unwrap();
        assert_eq!(effects.render(&EffectSet::of([fs, read])), "fs");
    }

    #[test]
    fn a_bare_signature_renders_as_no_clause() {
        let effects = std_effects();
        assert_eq!(effects.clause(&EffectSet::new()), "");
    }
}
