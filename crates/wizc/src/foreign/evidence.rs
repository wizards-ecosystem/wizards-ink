use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::ast::{ForeignDef, ForeignKind, Item, MemberKind};
use crate::project::ModuleData;

/// What is checked about a reach, from the weakest claim to the strongest hazard (ADR-0197).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum EvidenceClass {
    Checked,
    ComponentEnforced,
    TrustedNative,
    OpaqueNative,
}

impl EvidenceClass {
    pub const ALL: [Self; 4] = [
        Self::Checked,
        Self::ComponentEnforced,
        Self::TrustedNative,
        Self::OpaqueNative,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Checked => "checked",
            Self::ComponentEnforced => "component-enforced",
            Self::TrustedNative => "trusted-native",
            Self::OpaqueNative => "opaque-native",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.name() == name)
    }
}

impl serde::Serialize for EvidenceClass {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// A binding function, a component export or a method of a component resource, named by where its declaration is written.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ForeignId {
    pub module: u32,
    pub item: u32,
    pub member: u32,
    pub method: Option<u32>,
}

/// One foreign reach of a callable. `Checked` is the empty set, so no entry holds it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EvidenceEntry {
    pub class: EvidenceClass,
    pub via: ForeignId,
}

/// The class a binding's reaches carry: `trusted-native` only where its `trust` clause says so.
pub fn binding_class(def: &ForeignDef) -> EvidenceClass {
    match def.header("trust") {
        Some("trusted-native") => EvidenceClass::TrustedNative,
        _ => EvidenceClass::OpaqueNative,
    }
}

/// The names of the bindings `modules` declare opaque-native, which an `[audit]` table may acknowledge.
pub fn opaque_bindings(modules: &[ModuleData]) -> BTreeSet<String> {
    modules
        .iter()
        .flat_map(|module| &module.ast().items)
        .filter_map(|item| match item {
            Item::Foreign(def)
                if def.kind == ForeignKind::Binding
                    && binding_class(def) == EvidenceClass::OpaqueNative =>
            {
                Some(def.name.text.clone())
            }
            _ => None,
        })
        .collect()
}

/// What a `ForeignId` names in its declaration, displayed as every surface prints it.
#[derive(Clone, Copy, Debug)]
pub struct Reach<'def> {
    kind: &'static str,
    declaration: &'def str,
    path: [Option<&'def str>; 2],
}

impl std::fmt::Display for Reach<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} {}", self.kind, self.declaration)?;
        for part in self.path.iter().flatten() {
            write!(formatter, ".{part}")?;
        }
        Ok(())
    }
}

/// What `via` names in `def`; a component's own slot, one past its members, is its instance.
pub fn reach(def: &ForeignDef, via: ForeignId) -> Option<Reach<'_>> {
    let at = via.member as usize;
    let (kind, path) = match (def.kind, def.members.get(at)) {
        (ForeignKind::Binding, Some(function)) => {
            ("binding", [Some(function.name.text.as_str()), None])
        }
        (ForeignKind::Binding, None) => {
            let resource = def.resources().nth(at.checked_sub(def.members.len())?)?;
            ("binding", [Some(resource.name), Some("close")])
        }
        (ForeignKind::Component, Some(member)) => {
            let inner = match via.method {
                Some(method) => Some(member.methods.get(method as usize)?.name.text.as_str()),
                None if member.kind == MemberKind::Resource => Some("close"),
                None => None,
            };
            ("component", [Some(member.name.text.as_str()), inner])
        }
        (ForeignKind::Component, None) if at == def.members.len() => ("component", [None, None]),
        (ForeignKind::Component, None) => return None,
    };
    Some(Reach {
        kind,
        declaration: &def.name.text,
        path,
    })
}

/// The class a callable is reported under: the highest in its set.
pub fn headline<'set>(set: impl IntoIterator<Item = &'set EvidenceEntry>) -> EvidenceClass {
    set.into_iter()
        .map(|entry| entry.class)
        .max()
        .unwrap_or(EvidenceClass::Checked)
}

const COLUMNS: [&str; 5] = [
    "Type",
    "Authority",
    "Simulation",
    "Memory isolation",
    "Crash containment",
];

const ROWS: [[&str; 5]; 4] = [
    [
        "Compiler checked every line",
        "Derived from inferred effects and held under the declared ceiling",
        "Inside; every effect crosses the driver",
        "Value semantics; no foreign memory",
        "A panic is FD-02 and can be supervised",
    ],
    [
        "Checked at the WIT signature; values cross by the canonical ABI",
        "Exactly the callables handed at instantiation; the boundary enforces it",
        "Inside by construction: the handed callables are Wizzy and are replaced",
        "The component's own linear memory and store",
        "A trap is FD-12 and can be supervised; a call is not preemptible",
    ],
    [
        "The wrapper is checked against the contract; the callee is not",
        "The contract's `uses` row, trusted",
        "Stops at the call; the declared twin answers under simulation",
        "None; the library shares the address space",
        "None; a native crash is FD-13",
    ],
    [
        "Nothing is claimed about the callee",
        "Full-authority-equivalent, whatever the contract says",
        "Stops at the call; a `twin none` is refused under simulation",
        "None",
        "None; a native crash is FD-13",
    ],
];

/// The table `wzi capabilities --explain-evidence` prints: ADR-0197's, one class at a time.
pub fn explain() -> String {
    let mut text = String::new();
    for (class, row) in EvidenceClass::ALL.into_iter().zip(ROWS) {
        let _ = writeln!(text, "{}", class.name());
        for (column, cell) in COLUMNS.into_iter().zip(row) {
            let _ = writeln!(text, "  {column}: {cell}");
        }
        text.push('\n');
    }
    text.pop();
    text
}
