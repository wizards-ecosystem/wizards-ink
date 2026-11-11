use crate::compiler_control::{CompilerError, CompilerRequest};

use super::fields::{Fields, PACKAGE_FILE_CODES};
use super::file::{Entry, Pos};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fact {
    Declared,
    Inferred,
    Native,
    Build,
    Provenance,
    Artifacts,
}

impl Fact {
    pub const ALL: [Self; 6] = [
        Self::Declared,
        Self::Inferred,
        Self::Native,
        Self::Build,
        Self::Provenance,
        Self::Artifacts,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Inferred => "inferred",
            Self::Native => "native",
            Self::Build => "build",
            Self::Provenance => "provenance",
            Self::Artifacts => "artifacts",
        }
    }

    /// The facts a policy key and an acknowledgment cover: build-time code has neither.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|fact| *fact != Self::Build && fact.name() == text)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Disposition {
    Allow,
    Warn,
    Deny,
}

impl Disposition {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "allow" => Some(Self::Allow),
            "warn" => Some(Self::Warn),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Policy {
    declared: Disposition,
    inferred: Disposition,
    native: Disposition,
    provenance: Disposition,
    artifacts: Disposition,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            declared: Disposition::Warn,
            inferred: Disposition::Warn,
            native: Disposition::Warn,
            provenance: Disposition::Warn,
            artifacts: Disposition::Allow,
        }
    }
}

impl Policy {
    pub fn of(&self, fact: Fact) -> Disposition {
        match fact {
            Fact::Declared => self.declared,
            Fact::Inferred => self.inferred,
            Fact::Native => self.native,
            Fact::Provenance => self.provenance,
            Fact::Artifacts => self.artifacts,
            Fact::Build => Disposition::Allow,
        }
    }

    pub(super) fn read(
        request: &CompilerRequest,
        path: &str,
        at: Pos,
        entries: &[Entry],
    ) -> Result<Self, CompilerError> {
        let keys = ["declared", "inferred", "native", "provenance", "artifacts"];
        let fields = Fields::new(
            request,
            path,
            PACKAGE_FILE_CODES,
            "[policy]",
            at,
            entries,
            &keys,
        )?;
        let mut policy = Self::default();
        for key in keys {
            let Some((text, at)) = fields.string(key)? else {
                continue;
            };
            let disposition = Disposition::parse(text).ok_or_else(|| {
                fields.invalid(
                    at,
                    format_args!("`{text}` is not a disposition: write `allow`, `warn` or `deny`"),
                )
            })?;
            match key {
                "declared" => policy.declared = disposition,
                "inferred" => policy.inferred = disposition,
                "native" => policy.native = disposition,
                "provenance" => policy.provenance = disposition,
                _ => policy.artifacts = disposition,
            }
        }
        Ok(policy)
    }
}
