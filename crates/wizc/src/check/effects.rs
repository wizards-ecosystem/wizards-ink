//! Effects: the static labels a `uses` clause renders.
//!
//! The compiler has no built-in effect list ([docs/design/effects.md]). Effects
//! are *declared* — by the std modules that own the primitives, and by any
//! module writing `effect ai`. Declaring `fs.read` also declares the namespace
//! `fs`, which is what makes `uses fs` a rollup of everything under it.

use std::collections::{BTreeSet, HashMap};

use crate::check::types::ModuleId;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectId(pub u32);

#[derive(Debug)]
struct EffectInfo {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
    /// Written by someone, rather than conjured as an ancestor. An effect a
    /// primitive can actually carry is never rolled up into or out of.
    declared: bool,
    /// The module that wrote it, and whether that module exported it. `None`
    /// means the standard library, which every module can name.
    owner: Option<(ModuleId, bool)>,
}

/// Every effect known to a program, as a forest of dotted paths.
#[derive(Default, Debug)]
pub struct Effects {
    infos: Vec<EffectInfo>,
    by_path: HashMap<(Option<ModuleId>, String), EffectId>,
}

/// Why a `effect` declaration was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclareError {
    /// Already declared in the same module.
    Duplicate,
}

impl Effects {
    /// Declares `path` and every namespace above it, returning the leaf. Used
    /// for the standard library, whose effects belong to no user module.
    pub fn declare(&mut self, path: &str) -> EffectId {
        let id = self.intern(path, None);
        self.infos[id.0 as usize].declared = true;
        id
    }

    /// Declares a user effect. Equal paths in different modules are distinct.
    pub fn declare_in(
        &mut self,
        path: &str,
        module: ModuleId,
        is_pub: bool,
    ) -> Result<EffectId, DeclareError> {
        let key = (Some(module), path.to_string());
        if let Some(id) = self.by_path.get(&key)
            && self.infos[id.0 as usize].declared
        {
            return Err(DeclareError::Duplicate);
        }
        let id = self.intern(path, Some(module));
        let info = &mut self.infos[id.0 as usize];
        info.declared = true;
        info.owner = Some((module, is_pub));
        Ok(id)
    }

    /// Whether `module` may name this effect: std effects and exported ones are
    /// visible everywhere, a private one only where it was written.
    pub fn visible_to(&self, id: EffectId, module: ModuleId) -> bool {
        let info = &self.infos[id.0 as usize];
        match info.owner {
            None => true,
            Some((owner, _)) if owner == module => true,
            Some(_) if !info.declared => info
                .children
                .iter()
                .all(|child| self.visible_to(*child, module)),
            Some((_, true)) => true,
            Some((_, false)) => false,
        }
    }

    pub fn owner(&self, id: EffectId) -> Option<ModuleId> {
        self.infos[id.0 as usize].owner.map(|(module, _)| module)
    }

    fn intern(&mut self, path: &str, owner: Option<ModuleId>) -> EffectId {
        let key = (owner, path.to_string());
        if let Some(id) = self.by_path.get(&key) {
            return *id;
        }
        let parent = path.rfind('.').map(|dot| self.intern(&path[..dot], owner));
        let id = EffectId(self.infos.len() as u32);
        self.infos.push(EffectInfo {
            path: path.to_string(),
            parent,
            children: Vec::new(),
            declared: false,
            owner: owner.map(|module| (module, false)),
        });
        self.by_path.insert(key, id);
        if let Some(parent) = parent {
            self.infos[parent.0 as usize].children.push(id);
        }
        id
    }

    pub fn lookup(&self, path: &str) -> Option<EffectId> {
        self.by_path.get(&(None, path.to_string())).copied()
    }

    pub fn lookup_in(&self, module: ModuleId, path: &str) -> Option<EffectId> {
        self.by_path.get(&(Some(module), path.to_string())).copied()
    }

    pub fn lookup_visible(&self, module: ModuleId, path: &str) -> Option<EffectId> {
        self.lookup_in(module, path).or_else(|| self.lookup(path))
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
    /// and a **pure namespace** rolled up once every effect under it is present.
    ///
    /// Only a namespace rolls up. An effect a primitive can carry — `io`, which
    /// is also a namespace as soon as someone declares `io.extra` — never does:
    /// otherwise `uses io.extra` would canonicalise to `uses io` and let a body
    /// doing real `io` hide behind a name it invented.
    pub fn canonical(&self, set: &EffectSet) -> EffectSet {
        let mut current: BTreeSet<EffectId> = set.0.clone();
        loop {
            let mut rolled = current.clone();
            for id in self.all() {
                let children = self.children(id);
                if children.is_empty() || rolled.contains(&id) || self.is_declared(id) {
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

    pub fn is_declared(&self, id: EffectId) -> bool {
        self.infos[id.0 as usize].declared
    }

    fn covered_by(&self, set: &BTreeSet<EffectId>, id: EffectId) -> bool {
        self.ancestors(id).any(|a| set.contains(&a))
            || (!self.is_declared(id)
                && !self.children(id).is_empty()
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

    /// `io` is a real effect a primitive carries. Once someone declares
    /// `io.extra` it is also a namespace — but it must never roll up, or
    /// `uses io.extra` would silently mean `uses io`.
    #[test]
    fn a_declared_effect_never_rolls_up_into_its_own_name() {
        let mut effects = std_effects();
        let ai = effects.declare_in("ai", ModuleId(6), true).expect("fresh");
        let ask = effects
            .declare_in("ai.ask", ModuleId(6), true)
            .expect("its own namespace");
        // `ai` is a real effect, not just a namespace, so its only child must
        // not roll up into it — that would let `uses ai.ask` mean `uses ai`.
        assert_eq!(effects.render(&EffectSet::of([ask])), "ai.ask");
        assert_eq!(effects.render(&EffectSet::of([ai])), "ai");
        assert_ne!(
            effects.canonical(&EffectSet::of([ask])),
            effects.canonical(&EffectSet::of([ai]))
        );
        // A pure namespace still rolls up.
        let read = effects.lookup("fs.read").unwrap();
        let write = effects.lookup("fs.write").unwrap();
        assert_eq!(effects.render(&EffectSet::of([read, write])), "fs");
    }

    #[test]
    fn equal_paths_in_different_modules_are_nominally_distinct() {
        let mut effects = std_effects();
        let first = effects.declare_in("cache", ModuleId(6), false).unwrap();
        let second = effects.declare_in("cache", ModuleId(7), false).unwrap();
        let local_io = effects.declare_in("io", ModuleId(6), false).unwrap();
        assert_ne!(first, second);
        assert_ne!(local_io, effects.lookup("io").unwrap());
        assert_eq!(effects.lookup_in(ModuleId(6), "cache"), Some(first));
        assert_eq!(effects.lookup_in(ModuleId(7), "cache"), Some(second));
        assert_eq!(
            effects.declare_in("cache", ModuleId(6), false),
            Err(DeclareError::Duplicate)
        );
    }

    #[test]
    fn a_private_effect_is_visible_only_where_it_was_written() {
        let mut effects = Effects::default();
        let secret = effects.declare_in("secret", ModuleId(6), false).unwrap();
        let shared = effects.declare_in("shared", ModuleId(6), true).unwrap();
        assert!(effects.visible_to(secret, ModuleId(6)));
        assert!(!effects.visible_to(secret, ModuleId(7)));
        assert!(effects.visible_to(shared, ModuleId(7)));
    }

    #[test]
    fn a_bare_signature_renders_as_no_clause() {
        let effects = std_effects();
        assert_eq!(effects.clause(&EffectSet::new()), "");
    }
}
