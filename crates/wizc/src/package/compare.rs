use std::path::Path;

use crate::api::{
    RetireWithRequest as _, Session, VersionRefusal, check_version_bump_with_request,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::LoadError;

use super::activation::{self, Reach};
use super::operations::{finish, sources_of};
use super::refuse;
use super::registry::{self, Judged, Predecessor, Registry};
use super::resolution::{Online, read_member, resolve};
use super::schema::PackageFile;
use super::store::Project;
use wizexec::package::PACKAGE_FILE;
use wizhost::trees::Files;

/// Compares the package with the release before it in the registry, and refuses a version smaller than the interface
/// difference needs. A new major satisfies every difference, so nothing is compared under one.
pub fn judge(
    request: &CompilerRequest,
    package: &Path,
    registry: &Path,
) -> Result<Judged, CompilerError> {
    let label = package.join(PACKAGE_FILE).display().to_string();
    let (file, files, tree) = registry::snapshot(request, package, &label, None)?;
    let opened = Registry::open_or_create(request, registry)?;
    let rows = opened.rows(request, &file.name)?;
    let before = registry::before(&rows, file.version);
    let judged = Judged {
        tree,
        after: before.map(|row| Predecessor {
            version: row.version,
            tree: row.tree.clone(),
        }),
    };
    let listed = rows.iter().any(|row| row.version == file.version);
    let Some(row) = before.filter(|row| !listed && row.version.major == file.version.major) else {
        return Ok(judged);
    };
    let compared = (|| {
        let held = opened.artifact(request, &row.tree)?;
        let shown = registry.join("artifacts").join(&row.tree);
        let held_label = shown.display().to_string();
        let previous = read_member(request, &held, &held_label, &file.name, Some(row.version))?;
        let project = Project::ambient(package)?;
        let program = |root: &Path, file: &PackageFile, files: &Files| {
            let opened = Registry::open_ambient(request, registry)?;
            let resolution = resolve(request, &mut Online::published(&project, file, opened))?;
            let graph = activation::build(&resolution, Reach::Every);
            let loaded = finish(&resolution, &graph, None)?;
            let sources = sources_of(files, &root.display().to_string())?;
            Session::open_project_hashed_with_request(request, root, &sources, Some(&loaded))
        };
        check_version_bump_with_request(
            request,
            &program(&shown, &previous, &held)?,
            &program(package, &file, &files)?,
            &row.version.to_string(),
            &file.version.to_string(),
        )
    })();
    let refusal = match compared {
        Ok(diff) => {
            diff.retire_with_request(request)?;
            return Ok(judged);
        }
        Err(refusal) => refusal,
    };
    request.poll()?;
    if let VersionRefusal::Mislabelled(_) = refusal {
        return Err(CompilerError::Load(LoadError {
            code: "mislabelled-version",
            path: label,
            message: refusal.to_string(),
        }));
    }
    Err(refuse(
        "incomparable-release",
        &label,
        None,
        format_args!(
            "`{}` {} (the patch) cannot be compared with {} (the base), so only a new major version can follow it: {refusal}",
            file.name, file.version, row.version
        ),
    ))
}
