//! What a launch reads from its project, as the frontend that read the lock states it.

use std::collections::BTreeSet;

use wizexec::foreign::sources::Sources;
use wizexec::package::PACKAGE_FILE;
use wizir::toml::Pos;

use crate::Refusal;

/// The lock's sources and the bindings the root's `[audit]` table acknowledges.
#[derive(Default, Debug)]
pub struct Launched {
    pub sources: Option<Sources>,
    pub acknowledged: Vec<String>,
}

/// The names `audit` lists, each refused unless it is one of the `opaque` bindings the program declares.
pub fn acknowledged<'audit>(
    audit: impl IntoIterator<Item = (&'audit str, Pos)>,
    opaque: &BTreeSet<String>,
) -> Result<Vec<String>, Refusal> {
    audit
        .into_iter()
        .map(|(name, Pos { line, col })| {
            if opaque.contains(name) {
                Ok(name.to_string())
            } else {
                Err(Refusal {
                    code: "unknown-opaque-binding",
                    path: PACKAGE_FILE.to_string(),
                    message: format!(
                        "unknown-opaque-binding: {PACKAGE_FILE}:{line}:{col}: no binding `{name}` in this program is opaque-native: an acknowledgment for nothing is refused"
                    ),
                })
            }
        })
        .collect()
}
