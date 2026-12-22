use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::package::{self, Judged, Keys, Predecessor, Published, Signer, Version};

use crate::{Failure, FailureMessage};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Key {
        file: PathBuf,
    },
    Publish {
        registry: PathBuf,
        tree: String,
        after: Option<After>,
        key: Option<PathBuf>,
        registry_key: Option<PathBuf>,
    },
    Yank {
        registry: PathBuf,
        name: String,
        version: String,
        undo: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct After {
    version: String,
    tree: String,
}

pub fn transact(input: impl Read, output: impl Write) -> Result<(), String> {
    let profile = CompilerProfile::default();
    let limit = profile.limits().answer_bytes;
    let mut bytes = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("oversized registry request".to_string());
    }
    let command: Request = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid registry transaction: {error}"))?;
    let request = CompilerRequest::new(profile);
    let response = match commit(&request, command) {
        Ok(receipt) => receipt,
        Err(error) => json!({"error": FailureMessage(&error).to_string()}),
    };
    serde_json::to_writer(output, &response).map_err(|error| error.to_string())
}

fn commit(request: &CompilerRequest, command: Request) -> Result<Value, Failure> {
    let receipt = match command {
        Request::Key { file } => json!({"public": new_key(&file)?}),
        Request::Publish {
            registry,
            tree,
            after,
            key,
            registry_key,
        } => {
            if key.is_none() && registry_key.is_some() {
                return Err(Failure::Message {
                    code: "invalid-key",
                    message: "a registry key requires a publisher key".to_string(),
                });
            }
            let after = after
                .map(|held| {
                    Ok::<_, Failure>(Predecessor {
                        version: version(&held.version)?,
                        tree: held.tree,
                    })
                })
                .transpose()?;
            let (published, operator) = publish(
                request,
                &registry,
                key.as_deref(),
                registry_key.as_deref(),
                &Judged { tree, after },
            )?;
            json!({
                "already": published.already,
                "publisher": published.publisher,
                "operator": operator,
            })
        }
        Request::Yank {
            registry,
            name,
            version: text,
            undo,
        } => {
            json!({"changed": package::yank(request, &registry, &name, version(&text)?, undo)?})
        }
    };
    request.try_publish()?;
    Ok(receipt)
}

fn version(text: &str) -> Result<Version, Failure> {
    Version::parse(text).ok_or_else(|| Failure::Message {
        code: "invalid-version",
        message: format!("invalid version {text}"),
    })
}

pub(crate) fn publish(
    request: &CompilerRequest,
    registry: &Path,
    key: Option<&Path>,
    registry_key: Option<&Path>,
    judged: &Judged,
) -> Result<(Published, Option<String>), Failure> {
    let publisher = key.map(signer).transpose()?;
    let operator = registry_key.map(signer).transpose()?;
    let keys = publisher.as_ref().map(|publisher| Keys {
        publisher,
        registry: operator.as_ref(),
    });
    let published =
        package::publish_judged(request, Path::new("."), registry, keys.as_ref(), judged)?;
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

pub(crate) fn new_key(file: &Path) -> Result<String, Failure> {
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
    super::publish_new(file, text.as_bytes(), mode).map_err(|error| Failure::Message {
        code: "cannot-write-key",
        message: format!("cannot-write-key: {}", error.message),
    })?;
    let signer = Signer::parse(&text).expect("a generated seed parses");
    Ok(signer.public())
}
