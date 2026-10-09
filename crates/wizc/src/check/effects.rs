//! Effects: the static labels a `uses` clause renders.
//!
//! The compiler has no built-in effect list ([docs/design/effects.md]). Effects
//! are *declared*: by the std modules that own the primitives, and by any
//! module writing `effect ai`. Declaring `fs.read` also declares the namespace
//! `fs`, which is what makes `uses fs` a rollup of everything under it.

use std::collections::HashMap;

use crate::check::types::ModuleId;

mod canonical;
mod registry;
mod set;

pub(in crate::check) use registry::EffectDeclarations;
pub use set::EffectSet;

#[cfg(test)]
mod metering_tests;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectId(pub u32);

struct EffectInfo {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
    children_capacity: u64,
    /// Written by someone, rather than conjured as an ancestor. An effect a
    /// primitive can actually carry is never rolled up into or out of.
    declared: bool,
    /// The module that wrote it, and whether that module exported it. `None`
    /// means the standard library, which every module can name.
    owner: Option<(ModuleId, bool)>,
}

/// Every effect known to a program, as a forest of dotted paths.
pub struct Effects {
    infos: Vec<EffectInfo>,
    by_path: HashMap<(Option<ModuleId>, String), EffectId>,
    infos_capacity: u64,
    paths_capacity: u64,
    path_hash_work: usize,
}

/// Why a `effect` declaration was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclareError {
    /// Already declared in the same module.
    Duplicate,
}

impl Effects {
    pub(in crate::check) fn declaration_owner(&self, id: EffectId) -> Option<(ModuleId, bool)> {
        self.infos[id.0 as usize].owner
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

    pub(in crate::check) fn len(&self) -> usize {
        self.infos.len()
    }

    pub fn all(&self) -> impl Iterator<Item = EffectId> + '_ {
        (0..self.infos.len()).map(|i| EffectId(i as u32))
    }

    pub fn is_declared(&self, id: EffectId) -> bool {
        self.infos[id.0 as usize].declared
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
    /// `io.extra` it is also a namespace, but it must never roll up, or
    /// `uses io.extra` would silently mean `uses io`.
    #[test]
    fn a_declared_effect_never_rolls_up_into_its_own_name() {
        let mut effects = std_effects();
        let ai = effects.declare_in("ai", ModuleId(6), true).expect("fresh");
        let ask = effects
            .declare_in("ai.ask", ModuleId(6), true)
            .expect("its own namespace");
        // `ai` is a real effect, not just a namespace, so its only child must
        // not roll up into it: that would let `uses ai.ask` mean `uses ai`.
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

    #[test]
    fn canonicalization_preserves_exact_declared_authority_for_every_subset() {
        let mut effects = Effects::default();
        for path in [
            "io",
            "io.audit",
            "fs.read.local",
            "fs.read.remote",
            "fs.write",
        ] {
            effects.declare(path);
        }
        effects.declare_in("fs.read", ModuleId(6), true).unwrap();
        effects.declare_in("fs.read", ModuleId(7), false).unwrap();
        let ids: Vec<_> = effects.all().collect();
        let expand = |set: &EffectSet| {
            ids.iter()
                .copied()
                .filter(|&id| {
                    effects.is_declared(id) && set.iter().any(|outer| effects.covers(outer, id))
                })
                .collect::<Vec<_>>()
        };
        let mut spellings = std::collections::BTreeMap::new();
        for mask in 0..(1usize << ids.len()) {
            let set = EffectSet::of(
                ids.iter()
                    .copied()
                    .enumerate()
                    .filter(|(bit, _)| mask & (1 << bit) != 0)
                    .map(|(_, id)| id),
            );
            let canonical = effects.canonical(&set);
            let meaning = expand(&set);
            assert_eq!(expand(&canonical), meaning);
            assert_eq!(effects.canonical(&canonical), canonical);
            if let Some(previous) = spellings.insert(meaning, canonical.clone()) {
                assert_eq!(previous, canonical);
            }
        }
    }

    #[test]
    fn deep_namespaces_use_an_ordinary_stack() {
        std::thread::spawn(|| {
            let mut effects = Effects::default();
            let path = format!("{}leaf", "n.".repeat(2_048));
            let module = ModuleId(6);
            let reader = ModuleId(7);
            let leaf = effects.declare_in(&path, module, true).unwrap();
            let root = effects.lookup_in(module, "n").unwrap();
            assert!(effects.covers(root, leaf));
            assert!(effects.visible_to(root, reader));
            assert_eq!(
                effects.canonical(&EffectSet::of([leaf])),
                EffectSet::of([root])
            );
            let private = effects
                .declare_in(&format!("{path}.private"), module, false)
                .unwrap();
            assert!(!effects.visible_to(private, reader));
            assert!(effects.visible_to(private, module));
            assert!(effects.visible_to(root, reader));
            assert_eq!(
                effects.canonical(&EffectSet::of([private])),
                EffectSet::of([private])
            );
            let hidden = effects.declare_in("n.hidden", module, false).unwrap();
            assert!(!effects.visible_to(root, reader));
            assert!(effects.visible_to(hidden, module));
        })
        .join()
        .expect("effect namespaces fit the ordinary thread stack");
    }
}
