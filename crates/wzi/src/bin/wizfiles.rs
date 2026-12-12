//! Commit a new project or one batch of checked UTF-8 replacements from the Wizzy frontend.
use std::process::ExitCode;

#[cfg(target_family = "wasm")]
fn main() -> ExitCode {
    eprintln!("file transactions require a native host");
    ExitCode::FAILURE
}

#[cfg(not(target_family = "wasm"))]
fn commit() -> Result<(), String> {
    use std::path::PathBuf;

    use serde::Deserialize;
    use wzi::transaction::{CommitChange, commit_changes};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        version: u32,
        changes: Option<Vec<Replacement>>,
        scaffold: Option<Scaffold>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Replacement {
        path: PathBuf,
        original: String,
        source: String,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Scaffold {
        root: PathBuf,
        files: Vec<ScaffoldFile>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ScaffoldFile {
        path: PathBuf,
        source: String,
    }

    if std::env::args_os().len() != 1 {
        return Err("expected one file transaction on stdin".to_string());
    }
    let request: Request = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|error| format!("invalid file transaction: {error}"))?;
    let version = request.version;
    if version != 1 {
        return Err(format!("unknown file transaction version {version}"));
    }
    let result = match (request.changes, request.scaffold) {
        (None, Some(project)) => {
            use wzi::transaction::scaffold::{self, File};
            let files: Vec<_> = project
                .files
                .into_iter()
                .map(|file| File {
                    path: file.path,
                    contents: file.source.into_bytes(),
                })
                .collect();
            scaffold::project(&project.root, &files)
        }
        (Some(replacements), None) => {
            let changes: Vec<_> = replacements
                .into_iter()
                .map(|change| CommitChange {
                    old_path: change.path.clone(),
                    new_path: change.path,
                    original: change.original.into_bytes(),
                    source: change.source.into_bytes(),
                })
                .collect();
            commit_changes(&changes)
        }
        _ => return Err("expected exactly one transaction operation".to_string()),
    };
    result.map_err(|failure| format!("{}: {}", failure.code, failure.message))
}

#[cfg(not(target_family = "wasm"))]
fn main() -> ExitCode {
    match commit() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
