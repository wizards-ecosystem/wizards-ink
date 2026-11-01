use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::compiler_control::materialize::{
    admit_aggregate_owner, finish_owned, retire_aggregate_owner, retire_collection,
    retire_collection_element_owner, retire_collection_shell_owner, retire_text,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::loading::{LoadFailureMode, access};
use crate::project::paths::charge_path_retirement_walk;
use crate::project::{
    LoadError, copy_path_with_request, file_key_with_request, format_owned_text,
    module_path_text_with_request, path_display_with_request, path_extension_is_with_request, read,
    stop_load_error,
};

use super::{FormatSource, FormatSourceFile, operation_io};

#[cfg(windows)]
type TargetKey = String;
#[cfg(unix)]
type TargetKey = PathBuf;

struct Candidate {
    spelling: PathBuf,
    display: String,
    key: String,
    explicit: bool,
}

#[derive(Default)]
struct Candidates {
    values: Vec<Candidate>,
    capacity: u64,
    sort_key_bytes: u64,
}

impl Candidates {
    fn push(
        &mut self,
        request: &CompilerRequest,
        spelling: PathBuf,
        explicit: bool,
    ) -> Result<(), CompilerError> {
        module_path_text_with_request(request, &spelling)?;
        let display = path_display_with_request(request, &spelling)?;
        let key = file_key_with_request(request, &display)?;
        let bytes = key
            .len()
            .checked_add(spelling.as_os_str().len())
            .ok_or_else(|| overflow(request))?;
        self.sort_key_bytes = self
            .sort_key_bytes
            .checked_add(u64::try_from(bytes).map_err(|_| overflow(request))?)
            .ok_or_else(|| overflow(request))?;
        admit_aggregate_owner(request.control())?;
        push_owned_value(
            request,
            &mut self.values,
            &mut self.capacity,
            Candidate {
                spelling,
                display,
                key,
                explicit,
            },
        )
    }

    fn into_sorted(mut self, request: &CompilerRequest) -> Result<Vec<Candidate>, CompilerError> {
        request.sort(
            u64::try_from(self.values.len()).map_err(|_| overflow(request))?,
            self.sort_key_bytes,
        )?;
        self.values.sort_unstable_by(|left, right| {
            right
                .explicit
                .cmp(&left.explicit)
                .then_with(|| left.key.cmp(&right.key))
                .then_with(|| left.spelling.as_os_str().cmp(right.spelling.as_os_str()))
        });
        request.poll()?;
        Ok(self.values)
    }
}

struct PendingDirectory {
    path: PathBuf,
    follow: bool,
}

#[derive(Default)]
struct PendingDirectories {
    values: Vec<PendingDirectory>,
    capacity: u64,
}

impl PendingDirectories {
    fn push(
        &mut self,
        request: &CompilerRequest,
        path: PathBuf,
        follow: bool,
    ) -> Result<(), CompilerError> {
        admit_aggregate_owner(request.control())?;
        push_owned_value(
            request,
            &mut self.values,
            &mut self.capacity,
            PendingDirectory { path, follow },
        )
    }

    fn pop(&mut self, request: &CompilerRequest) -> Result<Option<(PathBuf, bool)>, CompilerError> {
        let Some(PendingDirectory { path, follow }) = self.values.pop() else {
            return Ok(None);
        };
        retire_collection_element_owner(request.control())?;
        retire_aggregate_owner(request.control())?;
        Ok(Some((path, follow)))
    }

    fn finish(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        if !self.values.is_empty() {
            return Err(request.fail(CompilerError::Invalidated));
        }
        if self.capacity == 0 {
            request.poll()
        } else {
            retire_collection_shell_owner(request.control())
        }
    }
}

#[derive(Default)]
struct MaterializedSources {
    sources: Vec<FormatSource>,
    source_capacity: u64,
    targets: HashSet<TargetKey>,
    target_capacity: u64,
}

impl MaterializedSources {
    fn add(
        &mut self,
        request: &CompilerRequest,
        candidate: Candidate,
    ) -> Result<(), CompilerError> {
        let Candidate {
            spelling,
            display,
            key,
            explicit,
        } = candidate;
        retire_aggregate_owner(request.control())?;
        retire_text_owner(request, key)?;
        let result = self.read_candidate(request, &spelling, display, explicit);
        finish_owned(request.control(), spelling, result, |_, _| {
            charge_path_retirement_walk(request)
        })
    }

    fn read_candidate(
        &mut self,
        request: &CompilerRequest,
        spelling: &Path,
        display: String,
        explicit: bool,
    ) -> Result<(), CompilerError> {
        let opened = if explicit {
            access::open_file_follow(request, spelling)
        } else {
            access::open_file_nofollow(request, spelling)
        };
        let file = match recover_entry(request, spelling, opened)? {
            Ok(file) => file,
            Err(error) => return self.push_failed(request, display, error),
        };

        let regular =
            match recover_entry(request, spelling, access::file_is_regular(request, &file))? {
                Ok(regular) => regular,
                Err(error) => return self.push_failed(request, display, error),
            };
        if !regular {
            if explicit {
                return Err(not_regular(request, spelling));
            }
            let error = LoadError::unreadable_with_control(
                request.control(),
                spelling,
                &std::io::Error::from(std::io::ErrorKind::InvalidInput),
            )?;
            return self.push_failed(request, display, error);
        }

        let target = match recover_entry(
            request,
            spelling,
            access::canonical_file_path(request, &file),
        )? {
            Ok(target) => target,
            Err(error) => return self.push_failed(request, display, error),
        };
        if !self.claim_target(request, target_key(request, &target)?)? {
            retire_path_owner(request, target)?;
            return retire_text_owner(request, display);
        }

        let text = match read::source(request.control(), file, spelling, LoadFailureMode::Recover) {
            Ok(text) => text,
            Err(CompilerError::Load(error)) => {
                retire_path_owner(request, target)?;
                return self.push_failed(request, display, error);
            }
            Err(error) => return Err(error),
        };
        let source = loaded_source(request, display, target, text)?;
        push_owned_value(
            request,
            &mut self.sources,
            &mut self.source_capacity,
            source,
        )
    }

    fn push_failed(
        &mut self,
        request: &CompilerRequest,
        display: String,
        error: LoadError,
    ) -> Result<(), CompilerError> {
        let source = failed_source(request, display, error)?;
        push_owned_value(
            request,
            &mut self.sources,
            &mut self.source_capacity,
            source,
        )
    }

    fn claim_target(
        &mut self,
        request: &CompilerRequest,
        target: TargetKey,
    ) -> Result<bool, CompilerError> {
        request.lookup(target_key_bytes(request, &target)?)?;
        if self.targets.contains(&target) {
            retire_target_key(request, target)?;
            return Ok(false);
        }
        request.work(1 + u64::from(self.targets.is_empty()))?;
        let required = self
            .targets
            .len()
            .checked_add(1)
            .ok_or_else(|| overflow(request))?;
        request.reserve_set(&mut self.targets, &mut self.target_capacity, required)?;
        if !self.targets.insert(target) {
            return Err(request.fail(CompilerError::Invalidated));
        }
        request.poll()?;
        Ok(true)
    }
}

pub(super) fn discover(
    request: &CompilerRequest,
    paths: &[PathBuf],
) -> Result<Vec<FormatSource>, CompilerError> {
    let mut directories = PendingDirectories::default();
    let mut candidates = Candidates::default();

    if paths.is_empty() {
        seed_default_roots(request, &mut directories)?;
    } else {
        for path in paths {
            request.work(1)?;
            seed_named_path(request, path, &mut directories, &mut candidates)?;
        }
    }

    while let Some((directory_path, follow)) = directories.pop(request)? {
        let result = scan_directory(
            request,
            &directory_path,
            follow,
            &mut directories,
            &mut candidates,
        );
        finish_owned(request.control(), directory_path, result, |_, _| {
            charge_path_retirement_walk(request)
        })?;
    }
    directories.finish(request)?;

    if candidates.values.is_empty() {
        let context = paths.first().map_or(Path::new("."), PathBuf::as_path);
        return Err(no_sources(request, context, paths.is_empty()));
    }

    let sorted = candidates.into_sorted(request)?;
    materialize_candidates(request, sorted)
}

pub(super) fn path_is_directory(
    request: &CompilerRequest,
    path: &Path,
) -> Result<bool, CompilerError> {
    match recover_entry(request, path, access::inspect_path_follow(request, path))? {
        Ok(kind) => Ok(kind == access::PathKind::Directory),
        Err(error) => Err(CompilerError::Load(error)),
    }
}

fn overflow(request: &CompilerRequest) -> CompilerError {
    request.fail(request.control().budget_error())
}

fn push_owned_value<T>(
    request: &CompilerRequest,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    request.work(u64::from(*capacity == 0))?;
    request.push_vec(values, capacity, value)
}

fn retire_text_owner(request: &CompilerRequest, text: String) -> Result<(), CompilerError> {
    let retirement = retire_text(request.control(), &text);
    drop(text);
    retirement
}

fn recover_entry<T>(
    request: &CompilerRequest,
    path: &Path,
    result: Result<T, access::EntryError>,
) -> Result<Result<T, LoadError>, CompilerError> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(access::EntryError::Compiler(error)) => Err(error),
        Err(access::EntryError::Io(error)) => Ok(Err(LoadError::unreadable_with_control(
            request.control(),
            path,
            &error,
        )?)),
    }
}

fn not_regular(request: &CompilerRequest, path: &Path) -> CompilerError {
    stop_load_error(request, not_regular_error(request, path))
}

#[cfg(windows)]
fn target_key(request: &CompilerRequest, target: &Path) -> Result<TargetKey, CompilerError> {
    let display = path_display_with_request(request, target)?;
    let key = file_key_with_request(request, &display)?;
    retire_text(request.control(), &display)?;
    drop(display);
    Ok(key)
}

#[cfg(unix)]
fn target_key(request: &CompilerRequest, target: &Path) -> Result<TargetKey, CompilerError> {
    copy_path_with_request(request, target)
}

fn retire_path_owner(request: &CompilerRequest, path: PathBuf) -> Result<(), CompilerError> {
    let retirement = charge_path_retirement_walk(request);
    drop(path);
    retirement
}

fn loaded_source(
    request: &CompilerRequest,
    display: String,
    target: PathBuf,
    text: String,
) -> Result<FormatSource, CompilerError> {
    admit_aggregate_owner(request.control())?;
    admit_aggregate_owner(request.control())?;
    Ok(FormatSource {
        display,
        file: Ok(FormatSourceFile { target, text }),
    })
}

fn failed_source(
    request: &CompilerRequest,
    display: String,
    error: LoadError,
) -> Result<FormatSource, CompilerError> {
    admit_aggregate_owner(request.control())?;
    Ok(FormatSource {
        display,
        file: Err(error),
    })
}

#[cfg(windows)]
fn target_key_bytes(request: &CompilerRequest, target: &TargetKey) -> Result<u64, CompilerError> {
    u64::try_from(target.len()).map_err(|_| overflow(request))
}

#[cfg(unix)]
fn target_key_bytes(request: &CompilerRequest, target: &TargetKey) -> Result<u64, CompilerError> {
    u64::try_from(target.as_os_str().len()).map_err(|_| overflow(request))
}

#[cfg(windows)]
fn retire_target_key(request: &CompilerRequest, target: TargetKey) -> Result<(), CompilerError> {
    retire_text_owner(request, target)
}

#[cfg(unix)]
fn retire_target_key(request: &CompilerRequest, target: TargetKey) -> Result<(), CompilerError> {
    retire_path_owner(request, target)
}

fn seed_default_roots(
    request: &CompilerRequest,
    directories: &mut PendingDirectories,
) -> Result<(), CompilerError> {
    for path in [Path::new("src"), Path::new("tests")] {
        match access::inspect_path(request, path) {
            Ok(access::PathKind::Directory) => {
                directories.push(request, copy_path_with_request(request, path)?, false)?;
            }
            Ok(access::PathKind::Regular | access::PathKind::Symlink | access::PathKind::Other) => {
            }
            Err(access::EntryError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(operation_entry(request, path, error)),
        }
    }
    Ok(())
}

fn seed_named_path(
    request: &CompilerRequest,
    path: &Path,
    directories: &mut PendingDirectories,
    candidates: &mut Candidates,
) -> Result<(), CompilerError> {
    let kind = access::inspect_path(request, path)
        .map_err(|error| operation_entry(request, path, error))?;
    if kind == access::PathKind::Directory {
        return directories.push(request, copy_path_with_request(request, path)?, false);
    }
    let source = path_extension_is_with_request(request, path, "wzi")?;
    match kind {
        access::PathKind::Regular | access::PathKind::Symlink if source => {
            candidates.push(request, copy_path_with_request(request, path)?, true)
        }
        access::PathKind::Symlink => seed_linked_directory(request, path, directories),
        access::PathKind::Other if source => Err(not_regular(request, path)),
        access::PathKind::Directory | access::PathKind::Regular | access::PathKind::Other => Ok(()),
    }
}

fn scan_directory(
    request: &CompilerRequest,
    path: &Path,
    follow: bool,
    directories: &mut PendingDirectories,
    candidates: &mut Candidates,
) -> Result<(), CompilerError> {
    let opened = if follow {
        access::open_directory_follow(request, path)
    } else {
        access::open_directory_nofollow(request, path)
    };
    let directory = opened.map_err(|error| operation_entry(request, path, error))?;
    access::for_each_discovery_entry(
        request,
        &directory,
        path,
        LoadFailureMode::Stop,
        &mut |entry| match entry {
            access::DiscoveryEntry::Directory(path) => directories.push(request, path, false),
            access::DiscoveryEntry::Source(path) => candidates.push(request, path, false),
        },
    )
    .map_err(|error| operation_entry(request, path, error))?;
    drop(directory);
    Ok(())
}

fn no_sources(request: &CompilerRequest, path: &Path, defaults: bool) -> CompilerError {
    stop_load_error(request, no_sources_error(request, path, defaults))
}

fn materialize_candidates(
    request: &CompilerRequest,
    candidates: Vec<Candidate>,
) -> Result<Vec<FormatSource>, CompilerError> {
    let mut materialized = MaterializedSources::default();
    retire_collection(
        request.control(),
        candidates.into_iter(),
        true,
        |_, candidate| materialized.add(request, candidate),
    )?;
    let has_targets = !materialized.targets.is_empty();
    retire_collection(
        request.control(),
        materialized.targets.into_iter(),
        has_targets,
        |_, target| retire_target_key(request, target),
    )?;
    Ok(materialized.sources)
}

fn not_regular_error(request: &CompilerRequest, path: &Path) -> Result<LoadError, CompilerError> {
    let control = request.control();
    LoadError::admit(control)?;
    let path = path_display_with_request(request, path)?;
    let message = format_owned_text(control, format_args!("{path} is not a regular source file"))?;
    LoadError::finish(control, "not-regular-file", path, message)
}

fn operation_entry(
    request: &CompilerRequest,
    path: &Path,
    error: access::EntryError,
) -> CompilerError {
    match error {
        access::EntryError::Compiler(error) => error,
        access::EntryError::Io(error) => operation_io(request, path, &error),
    }
}

fn seed_linked_directory(
    request: &CompilerRequest,
    path: &Path,
    directories: &mut PendingDirectories,
) -> Result<(), CompilerError> {
    match access::inspect_path_follow(request, path) {
        Ok(access::PathKind::Directory) => {
            directories.push(request, copy_path_with_request(request, path)?, true)
        }
        Ok(access::PathKind::Regular | access::PathKind::Symlink | access::PathKind::Other) => {
            Ok(())
        }
        Err(error) => Err(operation_entry(request, path, error)),
    }
}

fn no_sources_error(
    request: &CompilerRequest,
    path: &Path,
    defaults: bool,
) -> Result<LoadError, CompilerError> {
    let control = request.control();
    LoadError::admit(control)?;
    let path = path_display_with_request(request, path)?;
    let message = if defaults {
        format_owned_text(
            control,
            format_args!("no .wzi files under {path}/src or {path}/tests"),
        )?
    } else {
        format_owned_text(
            control,
            format_args!("no .wzi source files found under {path}"),
        )?
    };
    LoadError::finish(control, "no-sources", path, message)
}

#[cfg(test)]
mod tests;
