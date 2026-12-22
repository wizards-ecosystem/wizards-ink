use std::path::Path;

use wizc::compiler_control::CompilerRequest;
use wizc::package::{self, Keys, Published, Signer};
use wizhost::transaction::publish_new;

use super::Failure;

pub(super) fn publish(
    request: &CompilerRequest,
    registry: &Path,
    key: Option<&Path>,
    registry_key: Option<&Path>,
) -> Result<(Published, Option<String>), Failure> {
    let publisher = key.map(signer).transpose()?;
    let operator = registry_key.map(signer).transpose()?;
    let keys = publisher.as_ref().map(|publisher| Keys {
        publisher,
        registry: operator.as_ref(),
    });
    let published = package::publish(request, Path::new("."), registry, keys.as_ref())?;
    Ok((published, operator.map(|key| key.public())))
}

fn signer(file: &Path) -> Result<Signer, Failure> {
    let invalid = |why: &str| Failure::Message {
        code: "invalid-key",
        message: format!("invalid-key: {}: {why}", file.display()),
    };
    let text = std::fs::read(file)
        .and_then(wizexec::io::utf8)
        .map_err(|error| invalid(&wizexec::io::io_reason(&error).to_string()))?;
    Signer::parse(&text)
        .ok_or_else(|| invalid("a key file holds `ed25519-seed:` and the base64 of a 32-byte seed"))
}

pub(super) fn new_key(file: &Path) -> Result<String, Failure> {
    let failed = |why: String| Failure::Message {
        code: "cannot-write-key",
        message: format!("cannot-write-key: {}: {why}", file.display()),
    };
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed)
        .map_err(|_| failed("the system's random source failed".to_string()))?;
    let text = package::seed_text(&seed);
    #[cfg(unix)]
    let mode = Some(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600));
    #[cfg(not(unix))]
    let mode = None;
    publish_new(file, text.as_bytes(), mode).map_err(|error| Failure::Message {
        code: "cannot-write-key",
        message: format!("cannot-write-key: {}", error.message),
    })?;
    let signer = Signer::parse(&text).expect("a generated seed parses");
    Ok(signer.public())
}
