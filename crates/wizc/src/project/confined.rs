use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::compiler_control::materialize::{
    AGGREGATE_RETIREMENT_WORK, admit_aggregate_owner, retire_aggregate_owner,
};
use crate::compiler_control::{CompilerError, CompilerRequest};

#[cfg(windows)]
use super::paths::{charge_path_allocation, overflow};
use super::paths::{
    charge_path_retirement_walk, copy_path_with_request, join_path_with_request, lexically_normal,
    lexically_normal_with_request, scan_bytes, scan_pair,
};
use super::{LoadError, stop_load_error};

/// A retained directory capability for source loading without ambient path access.
#[derive(Debug)]
pub struct ConfinedSourceRoot {
    named: PathBuf,
    ambient_base: PathBuf,
    pub(super) directory: Dir,
}

impl ConfinedSourceRoot {
    pub fn open(root: &Path) -> Result<Self, LoadError> {
        let ambient_base =
            std::env::current_dir().map_err(|error| LoadError::unreadable(root, &error))?;
        let named = if root.is_absolute() {
            std::path::absolute(root)
        } else {
            std::path::absolute(ambient_base.join(root))
        }
        .map_err(|error| LoadError::unreadable(root, &error))?;
        let named = lexically_normal(&named);
        let directory = Dir::open_ambient_dir(&named, ambient_authority())
            .map_err(|error| LoadError::unreadable(root, &error))?;
        if !directory
            .dir_metadata()
            .map_err(|error| LoadError::unreadable(root, &error))?
            .is_dir()
        {
            return Err(LoadError::unreadable(
                root,
                &std::io::Error::other("the confinement root is not a directory"),
            ));
        }
        Ok(Self {
            named,
            ambient_base,
            directory,
        })
    }

    pub fn admit(&self, path: &Path) -> Result<(), LoadError> {
        self.relative(path).map(|_| ())
    }

    pub fn admit_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<(), CompilerError> {
        self.relative_with_request(request, path).map(|_| ())
    }

    pub(crate) fn try_clone_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Self, CompilerError> {
        admit_aggregate_owner(request.control())?;
        let named = copy_path_with_request(request, &self.named)?;
        let ambient_base = copy_path_with_request(request, &self.ambient_base)?;
        let directory = self.directory.try_clone().map_err(|error| {
            let error = LoadError::unreadable_in(request.control(), &self.named, &error);
            stop_load_error(request, error)
        })?;
        Ok(Self {
            named,
            ambient_base,
            directory,
        })
    }

    #[expect(clippy::unused_self, reason = "every root owns the same two paths")]
    pub(crate) fn retirement_work_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<u64, CompilerError> {
        retire_aggregate_owner(request.control())?;
        charge_path_retirement_walk(request)?;
        charge_path_retirement_walk(request)?;
        Ok(AGGREGATE_RETIREMENT_WORK + 2)
    }

    pub(crate) fn inspect_nofollow_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<std::io::Result<()>, CompilerError> {
        let relative = self.relative_with_request(request, path)?;
        let inspected = self.directory.symlink_metadata(&relative).map(|_| ());
        request.poll()?;
        charge_path_retirement_walk(request)?;
        Ok(inspected)
    }

    pub(super) fn relative_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<PathBuf, CompilerError> {
        self.relative_path_with_request(request, path)
            .map_err(|error| {
                let error = match error {
                    ConfinementError::Compiler(error) => return error,
                    ConfinementError::OutsideRoot => {
                        LoadError::outside_root_in(request.control(), path, &self.named)
                    }
                };
                stop_load_error(request, error)
            })
    }

    fn relative(&self, path: &Path) -> Result<PathBuf, LoadError> {
        self.relative_path(path).map_err(|error| match error {
            RelativeError::Unreadable(error) => LoadError::unreadable(path, &error),
            RelativeError::OutsideRoot => LoadError::outside_root(path, &self.named),
        })
    }

    fn relative_path_with_request(
        &self,
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<PathBuf, ConfinementError> {
        request.poll()?;
        scan_bytes(request.control(), path.as_os_str().len())?;
        if forbidden_windows_path(path) {
            return Err(ConfinementError::OutsideRoot);
        }
        let absolute = absolute_path_with_request(request, path, &self.ambient_base)?;
        let absolute = if has_parent_component(&absolute) {
            let normal = lexically_normal_with_request(request, &absolute)?;
            charge_path_retirement_walk(request)?;
            normal
        } else {
            absolute
        };
        let relative = confined_relative_with_request(request, &absolute, &self.named);
        if request.poll().is_ok() {
            charge_path_retirement_walk(request)?;
        }
        relative
    }

    fn relative_path(&self, path: &Path) -> Result<PathBuf, RelativeError> {
        if forbidden_windows_path(path) {
            return Err(RelativeError::OutsideRoot);
        }
        let absolute = if path.is_absolute() {
            std::path::absolute(path)
        } else {
            std::path::absolute(self.ambient_base.join(path))
        }
        .map_err(RelativeError::Unreadable)?;
        confined_relative(&lexically_normal(&absolute), &self.named)
            .map_err(|()| RelativeError::OutsideRoot)
    }
}

enum RelativeError {
    Unreadable(std::io::Error),
    OutsideRoot,
}

enum ConfinementError {
    Compiler(CompilerError),
    OutsideRoot,
}

impl From<CompilerError> for ConfinementError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

#[cfg(windows)]
fn forbidden_windows_path(path: &Path) -> bool {
    use std::path::Prefix;

    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => !path.is_absolute(),
            Prefix::Verbatim(_)
            | Prefix::VerbatimUNC(_, _)
            | Prefix::VerbatimDisk(_)
            | Prefix::DeviceNS(_)
            | Prefix::UNC(_, _) => true,
        },
        _ => false,
    }
}

#[cfg(not(windows))]
fn forbidden_windows_path(_path: &Path) -> bool {
    false
}

fn has_parent_component(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn absolute_path_with_request(
    request: &CompilerRequest,
    path: &Path,
    ambient_base: &Path,
) -> Result<PathBuf, ConfinementError> {
    scan_bytes(request.control(), path.as_os_str().len())?;
    let absolute = if path.is_absolute() {
        copy_path_with_request(request, path)
    } else {
        join_path_with_request(request, ambient_base, path)
    };
    absolute.map_err(ConfinementError::Compiler)
}

#[cfg(windows)]
fn confined_relative_with_request(
    request: &CompilerRequest,
    path: &Path,
    root: &Path,
) -> Result<PathBuf, ConfinementError> {
    let mut path_components = path.components();
    for root_component in root.components() {
        let Some(path_component) = path_components.next() else {
            return Err(ConfinementError::OutsideRoot);
        };
        scan_pair(
            request.control(),
            path_component.as_os_str().len(),
            root_component.as_os_str().len(),
        )?;
        if !path_component
            .as_os_str()
            .eq_ignore_ascii_case(root_component.as_os_str())
        {
            return Err(ConfinementError::OutsideRoot);
        }
    }
    path_from_components_with_request(request, path_components).map_err(ConfinementError::Compiler)
}

#[cfg(not(windows))]
fn confined_relative_with_request(
    request: &CompilerRequest,
    path: &Path,
    root: &Path,
) -> Result<PathBuf, ConfinementError> {
    scan_pair(
        request.control(),
        path.as_os_str().len(),
        root.as_os_str().len(),
    )?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| ConfinementError::OutsideRoot)?;
    copy_path_with_request(request, relative).map_err(ConfinementError::Compiler)
}

#[cfg(windows)]
fn confined_relative(path: &Path, root: &Path) -> Result<PathBuf, ()> {
    let path_components: Vec<_> = path.components().collect();
    let root_components: Vec<_> = root.components().collect();
    if path_components.len() < root_components.len()
        || !path_components
            .iter()
            .zip(&root_components)
            .all(|(path, root)| path.as_os_str().eq_ignore_ascii_case(root.as_os_str()))
    {
        return Err(());
    }
    Ok(path_components[root_components.len()..]
        .iter()
        .map(|component| component.as_os_str())
        .collect())
}

#[cfg(not(windows))]
fn confined_relative(path: &Path, root: &Path) -> Result<PathBuf, ()> {
    path.strip_prefix(root)
        .map(Path::to_path_buf)
        .map_err(|_| ())
}

#[cfg(windows)]
fn path_from_components_with_request(
    request: &CompilerRequest,
    components: std::path::Components<'_>,
) -> Result<PathBuf, CompilerError> {
    let mut bytes = 0usize;
    for component in components.clone() {
        scan_bytes(request.control(), component.as_os_str().len())?;
        if bytes != 0 {
            bytes = bytes.checked_add(1).ok_or_else(|| overflow(request))?;
        }
        bytes = bytes
            .checked_add(component.as_os_str().len())
            .ok_or_else(|| overflow(request))?;
    }
    let capacity = charge_path_allocation(request, bytes)?;
    let mut output = PathBuf::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for component in components {
        output.push(component.as_os_str());
    }
    request.poll()?;
    Ok(output)
}

#[cfg(test)]
mod tests;
