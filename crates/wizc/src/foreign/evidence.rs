use std::fmt::Write as _;

/// What is proved about a reach, from the weakest claim to the strongest hazard (ADR-0197).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum EvidenceClass {
    Proved,
    ComponentEnforced,
    TrustedNative,
    OpaqueNative,
}

impl EvidenceClass {
    pub const ALL: [Self; 4] = [
        Self::Proved,
        Self::ComponentEnforced,
        Self::TrustedNative,
        Self::OpaqueNative,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::ComponentEnforced => "component-enforced",
            Self::TrustedNative => "trusted-native",
            Self::OpaqueNative => "opaque-native",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.name() == name)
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

/// One foreign reach of a callable. `Proved` is the empty set, so no entry holds it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EvidenceEntry {
    pub class: EvidenceClass,
    pub via: ForeignId,
}

/// The class a callable is reported under: the highest in its set.
pub fn headline<'set>(set: impl IntoIterator<Item = &'set EvidenceEntry>) -> EvidenceClass {
    set.into_iter()
        .map(|entry| entry.class)
        .max()
        .unwrap_or(EvidenceClass::Proved)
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

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: &str = include_str!(
        "../../../../docs/decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md"
    );

    fn cells(line: &str) -> Vec<String> {
        line.trim()
            .trim_matches('|')
            .split(" | ")
            .map(|cell| cell.trim().trim_matches('`').to_string())
            .collect()
    }

    #[test]
    fn the_printed_table_is_the_one_the_record_holds() {
        let rows: Vec<Vec<String>> = RECORD
            .lines()
            .skip_while(|line| !line.starts_with("| Class | Type"))
            .skip(2)
            .take_while(|line| line.starts_with('|'))
            .map(cells)
            .collect();
        assert_eq!(rows.len(), 4);
        for ((class, row), record) in EvidenceClass::ALL.into_iter().zip(ROWS).zip(&rows) {
            assert_eq!(record[0], class.name());
            assert_eq!(&record[1..], &row.map(String::from), "{}", class.name());
        }
        assert_eq!(
            COLUMNS.to_vec(),
            cells(
                RECORD
                    .lines()
                    .find(|line| line.starts_with("| Class | Type"))
                    .unwrap()
            )[1..]
        );
    }

    #[test]
    fn the_headline_is_the_highest_class_and_an_empty_set_is_proved() {
        let at = |member| ForeignId {
            module: 1,
            item: 0,
            member,
            method: None,
        };
        assert_eq!(headline(&[]), EvidenceClass::Proved);
        let mixed = [
            EvidenceEntry {
                class: EvidenceClass::ComponentEnforced,
                via: at(0),
            },
            EvidenceEntry {
                class: EvidenceClass::TrustedNative,
                via: at(1),
            },
        ];
        assert_eq!(headline(&mixed), EvidenceClass::TrustedNative);
        assert!(EvidenceClass::Proved < EvidenceClass::OpaqueNative);
    }
}
