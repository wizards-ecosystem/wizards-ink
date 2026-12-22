use std::path::PathBuf;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use wizexec::package::portable;
use wizhost::registry::{OWNERS_FILE, RegistryLock, VERSIONS_FILE, create_if_empty};
use wizhost::trees::{self, Files, unreadable};
use wizhost::{Refusal, unmetered};

use super::{Payload, finish, read_header, read_package};

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Open {
        registry: PathBuf,
        definition: String,
    },
    Commit(Commit),
}

/// One change to a package's index, made only while the index still reads as it did when the frontend decided it.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    registry: PathBuf,
    package: String,
    /// The packages the registry holds, for a change that depends on their names.
    packages: Option<Vec<String>>,
    versions: IndexFile,
    owners: Option<IndexFile>,
    artifact: Option<Artifact>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexFile {
    expected: Option<String>,
    source: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    tree: String,
    files: Vec<Payload>,
}

pub(super) fn transact() -> Result<(), String> {
    let mut input = std::io::stdin().lock();
    let answer = match read_header(&mut input, "registry transaction")? {
        Request::Open {
            registry,
            definition,
        } => {
            finish(&mut input, "registry transaction")?;
            create_if_empty(&registry, definition.as_bytes()).map(|()| true)
        }
        Request::Commit(mut change) => {
            let artifact = match change.artifact.take() {
                Some(artifact) => Some((artifact.tree, read_package(&mut input, artifact.files)?)),
                None => {
                    finish(&mut input, "registry transaction")?;
                    None
                }
            };
            commit(&change, artifact.as_ref())
        }
    };
    let reply = match answer {
        Ok(committed) => serde_json::json!({ "committed": committed }),
        Err(refusal) => serde_json::json!({ "error": refusal.message }),
    };
    serde_json::to_writer(std::io::stdout().lock(), &reply).map_err(|error| error.to_string())
}

/// Whether the change was made: a registry that has moved on since the frontend read it is left as it is.
fn commit(change: &Commit, artifact: Option<&(String, Files)>) -> Result<bool, Refusal> {
    let label = change.registry.display().to_string();
    let package = &change.package;
    if package.contains('/') || matches!(package.as_str(), "" | "." | "..") {
        return Err(invalid(&label, "is not one name"));
    }
    portable(package).map_err(|why| invalid(&label, &why))?;
    if let Some((tree, files)) = artifact {
        trees::verify_artifact(tree, &label, files)?;
    }
    let dir = Dir::open_ambient_dir(&change.registry, ambient_authority())
        .map_err(|error| unreadable(&change.registry, &error))?;
    let held = RegistryLock::take(&unmetered, &dir, &label)?;
    let written = [
        (OWNERS_FILE, change.owners.as_ref()),
        (VERSIONS_FILE, Some(&change.versions)),
    ];
    for (file, index) in written {
        if let Some(index) = index
            && index.expected != read_index(&dir, &change.registry, package, file)?
        {
            return Ok(false);
        }
    }
    if let Some(expected) = &change.packages
        && *expected != packages(&dir, &change.registry)?
    {
        return Ok(false);
    }
    if let Some((tree, files)) = artifact {
        held.place(&unmetered, tree, files)?;
    }
    for (file, index) in written {
        if let Some(source) = index.and_then(|index| index.source.as_ref()) {
            held.write_index(package, file, source.as_bytes())?;
        }
    }
    held.release()?;
    Ok(true)
}

fn invalid(label: &str, why: &str) -> Refusal {
    Refusal::new(
        "invalid-registry",
        label,
        format_args!("the package name {why}"),
    )
}

fn read_index(
    dir: &Dir,
    registry: &std::path::Path,
    package: &str,
    file: &str,
) -> Result<Option<String>, Refusal> {
    let relative = format!("index/{package}/{file}");
    match dir.read(&relative).and_then(wizexec::io::utf8) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable(&registry.join(relative), &error)),
    }
}

fn packages(dir: &Dir, registry: &std::path::Path) -> Result<Vec<String>, Refusal> {
    let refused = |error| unreadable(&registry.join("index"), &error);
    let entries = match dir.read_dir("index") {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(refused(error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        if let Ok(name) = entry.map_err(refused)?.file_name().into_string() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}
