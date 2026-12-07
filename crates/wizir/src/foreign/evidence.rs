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
