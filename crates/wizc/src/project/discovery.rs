use std::path::{Path, PathBuf};

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
use std::collections::HashSet;

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
use crate::compiler_control::materialize::{
    admit_aggregate_owner, finish_owned, retire_collection_element_owner,
    retire_collection_shell_owner, retire_text,
};
use crate::compiler_control::materialize::{retire_aggregate_owner, retire_collection};
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::{LoadError, stop_load_error};
#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
use super::{format_owned_text, path_display_with_request};

#[cfg(all(not(target_family = "wasm"), windows))]
use super::charge_text_retirement_walk;
#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
use super::loading::{LoadFailure, access};
#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
use super::{
    file_key_with_request, module_path_text_with_request, path_extension_is_with_request, read,
};

#[cfg(all(not(target_family = "wasm"), windows))]
type TargetKey = String;
#[cfg(all(not(target_family = "wasm"), unix))]
type TargetKey = PathBuf;

#[derive(Debug)]
pub struct FormatSource {
    pub display: String,
    pub file: Result<FormatSourceFile, LoadError>,
}

impl FormatSource {
    #[doc(hidden)]
    pub fn transfer_collection_with_request(
        request: &CompilerRequest,
        sources: Vec<Self>,
    ) -> Result<Vec<Self>, CompilerError> {
        let has_shell = !sources.is_empty();
        retire_collection(request.control(), sources.iter(), has_shell, |_, _| Ok(()))?;
        Ok(sources)
    }

    #[doc(hidden)]
    pub fn into_parts_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(String, Result<FormatSourceFile, LoadError>), CompilerError> {
        let Self { display, file } = self;
        retire_aggregate_owner(request.control())?;
        Ok((display, file))
    }
}

#[derive(Debug)]
pub struct FormatSourceFile {
    pub target: PathBuf,
    pub text: String,
}

impl FormatSourceFile {
    #[doc(hidden)]
    pub fn into_parts_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(PathBuf, String), CompilerError> {
        let Self { target, text } = self;
        retire_aggregate_owner(request.control())?;
        Ok((target, text))
    }
}

pub fn discover_format_sources_with_request(
    request: &CompilerRequest,
    paths: &[PathBuf],
) -> Result<Vec<FormatSource>, CompilerError> {
    request.poll()?;

    #[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
    {
        discover_native(request, paths)
    }

    #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
    {
        let path = paths.first().map_or(Path::new("."), PathBuf::as_path);
        Err(operation_io(
            request,
            path,
            std::io::ErrorKind::Unsupported.into(),
        ))
    }
}

pub fn path_is_directory_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<bool, CompilerError> {
    request.poll()?;
    #[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
    {
        match recover_entry(request, path, access::inspect_path_follow(request, path))? {
            Ok(kind) => Ok(kind == access::PathKind::Directory),
            Err(error) => Err(CompilerError::Load(error)),
        }
    }
    #[cfg(not(all(not(target_family = "wasm"), any(unix, windows))))]
    {
        let error = LoadError::unreadable_with_control(
            request.control(),
            path,
            &std::io::Error::from(std::io::ErrorKind::Unsupported),
        )?;
        Err(CompilerError::Load(error))
    }
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
struct Candidate {
    spelling: PathBuf,
    display: String,
    key: String,
    explicit: bool,
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
impl Candidate {
    fn into_parts_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(PathBuf, String, bool), CompilerError> {
        let Self {
            spelling,
            display,
            key,
            explicit,
        } = self;
        retire_aggregate_owner(request.control())?;
        let retirement = retire_text(request.control(), &key);
        drop(key);
        retirement?;
        Ok((spelling, display, explicit))
    }
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
struct PendingDirectory {
    path: PathBuf,
    follow: bool,
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
#[derive(Default)]
struct PendingDirectories {
    values: Vec<PendingDirectory>,
    capacity: u64,
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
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

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn discover_native(
    request: &CompilerRequest,
    paths: &[PathBuf],
) -> Result<Vec<FormatSource>, CompilerError> {
    let mut directories = PendingDirectories::default();
    let mut candidates = Vec::new();
    let mut candidate_capacity = 0;
    let mut sort_key_bytes = 0_u64;

    if paths.is_empty() {
        for path in [Path::new("src"), Path::new("tests")] {
            match access::inspect_path(request, path) {
                Ok(access::PathKind::Directory) => {
                    directories.push(
                        request,
                        super::copy_path_with_request(request, path)?,
                        false,
                    )?;
                }
                Ok(
                    access::PathKind::Regular | access::PathKind::Symlink | access::PathKind::Other,
                ) => {}
                Err(access::EntryError::Io(error))
                    if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(operation_entry(request, path, error)),
            }
        }
    } else {
        for path in paths {
            request.work(1)?;
            match access::inspect_path(request, path) {
                Ok(access::PathKind::Directory) => {
                    directories.push(
                        request,
                        super::copy_path_with_request(request, path)?,
                        false,
                    )?;
                }
                Ok(access::PathKind::Regular) => {
                    if path_extension_is_with_request(request, path, "wzi")? {
                        push_candidate(
                            request,
                            &mut candidates,
                            &mut candidate_capacity,
                            &mut sort_key_bytes,
                            super::copy_path_with_request(request, path)?,
                            true,
                        )?;
                    }
                }
                Ok(access::PathKind::Symlink) => {
                    if path_extension_is_with_request(request, path, "wzi")? {
                        push_candidate(
                            request,
                            &mut candidates,
                            &mut candidate_capacity,
                            &mut sort_key_bytes,
                            super::copy_path_with_request(request, path)?,
                            true,
                        )?;
                    } else {
                        match access::inspect_path_follow(request, path) {
                            Ok(access::PathKind::Directory) => directories.push(
                                request,
                                super::copy_path_with_request(request, path)?,
                                true,
                            )?,
                            Ok(
                                access::PathKind::Regular
                                | access::PathKind::Symlink
                                | access::PathKind::Other,
                            ) => {}
                            Err(error) => return Err(operation_entry(request, path, error)),
                        }
                    }
                }
                Ok(access::PathKind::Other) => {
                    if path_extension_is_with_request(request, path, "wzi")? {
                        return Err(not_regular(request, path));
                    }
                }
                Err(error) => return Err(operation_entry(request, path, error)),
            }
        }
    }

    while let Some((directory_path, follow)) = directories.pop(request)? {
        let result: Result<(), CompilerError> = (|| {
            let opened = if follow {
                access::open_directory_follow(request, &directory_path)
            } else {
                access::open_directory_nofollow(request, &directory_path)
            };
            let directory =
                opened.map_err(|error| operation_entry(request, &directory_path, error))?;
            access::for_each_discovery_entry(
                request,
                &directory,
                &directory_path,
                LoadFailure::Stop,
                &mut |entry| match entry {
                    access::DiscoveryEntry::Directory(path) => {
                        directories.push(request, path, false)
                    }
                    access::DiscoveryEntry::Source(path) => push_candidate(
                        request,
                        &mut candidates,
                        &mut candidate_capacity,
                        &mut sort_key_bytes,
                        path,
                        false,
                    ),
                },
            )
            .map_err(|error| operation_entry(request, &directory_path, error))?;
            drop(directory);
            Ok(())
        })();
        finish_owned(request.control(), directory_path, result, |_, _| {
            super::charge_path_retirement_walk(request)
        })?;
    }
    directories.finish(request)?;

    if candidates.is_empty() {
        let context = paths.first().map_or(Path::new("."), PathBuf::as_path);
        return Err(no_sources(request, context, paths.is_empty()));
    }

    request.sort(
        u64::try_from(candidates.len()).map_err(|_| overflow(request))?,
        sort_key_bytes,
    )?;
    candidates.sort_unstable_by(|left, right| {
        right
            .explicit
            .cmp(&left.explicit)
            .then_with(|| left.key.cmp(&right.key))
            .then_with(|| left.spelling.as_os_str().cmp(right.spelling.as_os_str()))
    });
    request.poll()?;

    materialize_candidates(request, candidates)
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn push_owned_value<T>(
    request: &CompilerRequest,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    request.work(u64::from(*capacity == 0))?;
    request.push_vec(values, capacity, value)
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn push_candidate(
    request: &CompilerRequest,
    candidates: &mut Vec<Candidate>,
    capacity: &mut u64,
    sort_key_bytes: &mut u64,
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
    *sort_key_bytes = sort_key_bytes
        .checked_add(u64::try_from(bytes).map_err(|_| overflow(request))?)
        .ok_or_else(|| overflow(request))?;
    admit_aggregate_owner(request.control())?;
    push_owned_value(
        request,
        candidates,
        capacity,
        Candidate {
            spelling,
            display,
            key,
            explicit,
        },
    )
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn materialize_candidates(
    request: &CompilerRequest,
    candidates: Vec<Candidate>,
) -> Result<Vec<FormatSource>, CompilerError> {
    let mut sources = Vec::new();
    let mut source_capacity = 0;
    let mut targets = HashSet::new();
    let mut target_capacity = 0;

    retire_collection(
        request.control(),
        candidates.into_iter(),
        true,
        |_, candidate| {
            materialize_candidate(
                request,
                candidate,
                &mut sources,
                &mut source_capacity,
                &mut targets,
                &mut target_capacity,
            )
        },
    )?;
    let has_targets = !targets.is_empty();
    retire_collection(
        request.control(),
        targets.into_iter(),
        has_targets,
        |_, target| retire_target_key(request, target),
    )?;
    Ok(sources)
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn materialize_candidate(
    request: &CompilerRequest,
    candidate: Candidate,
    sources: &mut Vec<FormatSource>,
    source_capacity: &mut u64,
    targets: &mut HashSet<TargetKey>,
    target_capacity: &mut u64,
) -> Result<(), CompilerError> {
    let (spelling, display, explicit) = candidate.into_parts_with_request(request)?;
    let result = (|| {
        let opened = if explicit {
            access::open_file_follow(request, &spelling)
        } else {
            access::open_file_nofollow(request, &spelling)
        };
        let file = match recover_entry(request, &spelling, opened)? {
            Ok(file) => file,
            Err(error) => {
                let source = failed_source(request, display, error)?;
                return push_owned_value(request, sources, source_capacity, source);
            }
        };

        let regular =
            match recover_entry(request, &spelling, access::file_is_regular(request, &file))? {
                Ok(regular) => regular,
                Err(error) => {
                    let source = failed_source(request, display, error)?;
                    return push_owned_value(request, sources, source_capacity, source);
                }
            };
        if !regular {
            if explicit {
                return Err(not_regular(request, &spelling));
            }
            let error = LoadError::unreadable_with_control(
                request.control(),
                &spelling,
                &std::io::Error::from(std::io::ErrorKind::InvalidInput),
            )?;
            let source = failed_source(request, display, error)?;
            return push_owned_value(request, sources, source_capacity, source);
        }

        let target = match recover_entry(
            request,
            &spelling,
            access::canonical_file_path(request, &file),
        )? {
            Ok(target) => target,
            Err(error) => {
                let source = failed_source(request, display, error)?;
                return push_owned_value(request, sources, source_capacity, source);
            }
        };
        let target_key = target_key(request, &target)?;
        request.lookup(target_key_bytes(request, &target_key)?)?;
        if targets.contains(&target_key) {
            retire_target_key(request, target_key)?;
            retire_path_owner(request, target)?;
            return retire_text_owner(request, display);
        }
        request.work(1 + u64::from(targets.is_empty()))?;
        let required = targets
            .len()
            .checked_add(1)
            .ok_or_else(|| overflow(request))?;
        request.reserve_set(targets, target_capacity, required)?;
        if !targets.insert(target_key) {
            return Err(request.fail(CompilerError::Invalidated));
        }
        request.poll()?;

        let text = match read::source_in_batch(request.control(), file, &spelling) {
            Ok(text) => text,
            Err(CompilerError::Load(error)) => {
                retire_path_owner(request, target)?;
                let source = failed_source(request, display, error)?;
                return push_owned_value(request, sources, source_capacity, source);
            }
            Err(error) => return Err(error),
        };
        let source = loaded_source(request, display, target, text)?;
        push_owned_value(request, sources, source_capacity, source)
    })();
    finish_owned(request.control(), spelling, result, |_, _| {
        super::charge_path_retirement_walk(request)
    })
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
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

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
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

#[cfg(all(not(target_family = "wasm"), windows))]
fn target_key(request: &CompilerRequest, target: &Path) -> Result<TargetKey, CompilerError> {
    let display = path_display_with_request(request, target)?;
    let key = file_key_with_request(request, &display)?;
    charge_text_retirement_walk(request.control(), &display)?;
    drop(display);
    Ok(key)
}

#[cfg(all(not(target_family = "wasm"), unix))]
fn target_key(request: &CompilerRequest, target: &Path) -> Result<TargetKey, CompilerError> {
    super::copy_path_with_request(request, target)
}

#[cfg(all(not(target_family = "wasm"), windows))]
fn target_key_bytes(request: &CompilerRequest, target: &TargetKey) -> Result<u64, CompilerError> {
    u64::try_from(target.len()).map_err(|_| overflow(request))
}

#[cfg(all(not(target_family = "wasm"), unix))]
fn target_key_bytes(request: &CompilerRequest, target: &TargetKey) -> Result<u64, CompilerError> {
    u64::try_from(target.as_os_str().len()).map_err(|_| overflow(request))
}

#[cfg(all(not(target_family = "wasm"), windows))]
fn retire_target_key(request: &CompilerRequest, target: TargetKey) -> Result<(), CompilerError> {
    retire_text_owner(request, target)
}

#[cfg(all(not(target_family = "wasm"), unix))]
fn retire_target_key(request: &CompilerRequest, target: TargetKey) -> Result<(), CompilerError> {
    retire_path_owner(request, target)
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn retire_path_owner(request: &CompilerRequest, path: PathBuf) -> Result<(), CompilerError> {
    let retirement = super::charge_path_retirement_walk(request);
    drop(path);
    retirement
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn retire_text_owner(request: &CompilerRequest, text: String) -> Result<(), CompilerError> {
    let retirement = retire_text(request.control(), &text);
    drop(text);
    retirement
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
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

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn operation_entry(
    request: &CompilerRequest,
    path: &Path,
    error: access::EntryError,
) -> CompilerError {
    match error {
        access::EntryError::Compiler(error) => error,
        access::EntryError::Io(error) => operation_io(request, path, error),
    }
}

fn operation_io(request: &CompilerRequest, path: &Path, error: std::io::Error) -> CompilerError {
    stop_load_error(
        request,
        LoadError::unreadable_with_control(request.control(), path, &error),
    )
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn not_regular(request: &CompilerRequest, path: &Path) -> CompilerError {
    stop_load_error(request, not_regular_error(request, path))
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn not_regular_error(request: &CompilerRequest, path: &Path) -> Result<LoadError, CompilerError> {
    let control = request.control();
    LoadError::admit(control)?;
    let path = path_display_with_request(request, path)?;
    let message = format_owned_text(control, format_args!("{path} is not a regular source file"))?;
    LoadError::finish(control, "not-regular-file", path, message)
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn no_sources(request: &CompilerRequest, path: &Path, defaults: bool) -> CompilerError {
    stop_load_error(request, no_sources_error(request, path, defaults))
}

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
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

#[cfg(all(not(target_family = "wasm"), any(unix, windows)))]
fn overflow(request: &CompilerRequest) -> CompilerError {
    request.fail(request.control().budget_error())
}

#[cfg(all(test, not(target_family = "wasm"), any(unix, windows)))]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::api::RetireWithRequest;
    use crate::compiler_control::{CompilerLimits, CompilerProfile};

    use super::*;

    static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        path: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let id = FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::current_dir()
                .unwrap()
                .join("target")
                .join(format!(
                    "format-discovery-{label}-{}-{id}",
                    std::process::id()
                ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn request(work: u64, storage: u64) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    #[test]
    fn recursive_sources_are_sorted_and_overlapping_roots_are_deduplicated() {
        let fixture = Fixture::new("recursive");
        let nested = fixture.path.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(fixture.path.join("z.wzi"), "z").unwrap();
        fs::write(nested.join("a.wzi"), "a").unwrap();
        fs::write(nested.join("ignored.txt"), "ignored").unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, &[fixture.path.clone(), nested.clone()])
                .unwrap();
        assert_eq!(sources.len(), 2);
        assert!(sources[0].display.ends_with("a.wzi"));
        assert!(sources[1].display.ends_with("z.wzi"));
        assert_eq!(sources[0].file.as_ref().unwrap().text, "a");
        assert_eq!(sources[1].file.as_ref().unwrap().text, "z");
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn hard_links_keep_both_source_spellings() {
        let fixture = Fixture::new("hard-links");
        let first = fixture.path.join("a.wzi");
        let second = fixture.path.join("b.wzi");
        fs::write(&first, "same").unwrap();
        fs::hard_link(&first, &second).unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
                .unwrap();
        assert_eq!(sources.len(), 2);
        assert!(sources[0].display.ends_with("a.wzi"));
        assert!(sources[1].display.ends_with("b.wzi"));
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn unreadable_source_is_local_to_its_result() {
        let fixture = Fixture::new("unreadable");
        fs::write(fixture.path.join("a.wzi"), [0xff]).unwrap();
        fs::write(fixture.path.join("b.wzi"), "good").unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
                .unwrap();
        assert_eq!(sources.len(), 2);
        let error = sources[0].file.as_ref().unwrap_err();
        assert_eq!(error.code, "cannot-read");
        assert_eq!(sources[1].file.as_ref().unwrap().text, "good");
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn empty_discovery_is_a_sticky_operation_failure() {
        let fixture = Fixture::new("empty");
        let request = CompilerRequest::new(CompilerProfile::default());
        let error =
            discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
                .unwrap_err();
        let CompilerError::Load(load) = &error else {
            panic!("empty discovery did not use the load boundary")
        };
        assert_eq!(load.code, "no-sources");
        assert_eq!(request.poll(), Err(error.clone()));
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn discovery_has_exact_limits_and_prepays_cancelled_candidates() {
        let fixture = Fixture::new("accounting");
        let path = fixture.path.join("main.wzi");
        fs::write(&path, "main").unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        let measured_sources =
            discover_format_sources_with_request(&measured, std::slice::from_ref(&fixture.path))
                .unwrap();
        assert_eq!(measured_sources.len(), 1);
        measured_sources.retire_with_request(&measured).unwrap();
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = request(usage.work, usage.storage);
        let exact_sources =
            discover_format_sources_with_request(&exact, std::slice::from_ref(&fixture.path))
                .unwrap();
        assert_eq!(exact_sources.len(), 1);
        exact_sources.retire_with_request(&exact).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let error =
                discover_format_sources_with_request(&limited, std::slice::from_ref(&fixture.path))
                    .and_then(|sources| sources.retire_with_request(&limited))
                    .unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let mut candidates = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0;
        push_candidate(
            &cancelled,
            &mut candidates,
            &mut capacity,
            &mut key_bytes,
            super::super::copy_path_with_request(&cancelled, &path).unwrap(),
            true,
        )
        .unwrap();
        assert!(cancelled.cancel_handle().cancel());
        let error = materialize_candidates(&cancelled, candidates).unwrap_err();
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(cancelled.poll(), Err(CompilerError::Cancelled));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn recoverable_load_error_graph_retires_at_the_exact_limit() {
        let fixture = Fixture::new("load-error-accounting");
        let path = fixture.path.join("main.wzi");
        fs::write(&path, [0xff]).unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&measured, std::slice::from_ref(&path)).unwrap();
        assert_eq!(sources[0].file.as_ref().unwrap_err().code, "cannot-read");
        sources.retire_with_request(&measured).unwrap();
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = request(usage.work, usage.storage);
        discover_format_sources_with_request(&exact, std::slice::from_ref(&path))
            .unwrap()
            .retire_with_request(&exact)
            .unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let one_under = request(usage.work - 1, usage.storage);
        let error = discover_format_sources_with_request(&one_under, std::slice::from_ref(&path))
            .and_then(|sources| sources.retire_with_request(&one_under))
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));
    }

    #[test]
    fn explicitly_named_source_link_keeps_its_spelling() {
        let fixture = Fixture::new("source-link");
        let target = fixture.path.join("target.wzi");
        let link = fixture.path.join("alias.wzi");
        fs::write(&target, "linked").unwrap();
        if create_file_symlink(&target, &link).is_err() {
            return;
        }

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, std::slice::from_ref(&link)).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].display, link.display().to_string());
        assert_eq!(sources[0].file.as_ref().unwrap().text, "linked");
        assert_ne!(sources[0].file.as_ref().unwrap().target, link);
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn explicit_spelling_wins_over_a_lexically_earlier_recursive_alias() {
        let fixture = Fixture::new("explicit-priority");
        let target = fixture.path.join("a_target.wzi");
        let link = fixture.path.join("z_alias.wzi");
        fs::write(&target, "linked").unwrap();
        if create_file_symlink(&target, &link).is_err() {
            return;
        }

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, &[fixture.path.clone(), link.clone()])
                .unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].display, link.display().to_string());
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn explicitly_named_directory_link_is_traversed_once() {
        let fixture = Fixture::new("explicit-directory-link");
        let real = fixture.path.join("real");
        let link = fixture.path.join("linked_sources");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("main.wzi"), "main").unwrap();
        if create_directory_symlink(&real, &link).is_err() {
            return;
        }

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, std::slice::from_ref(&link)).unwrap();
        assert_eq!(sources.len(), 1);
        assert!(sources[0].display.contains("linked_sources"));
        assert!(sources[0].display.ends_with("main.wzi"));
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn recursive_directory_links_are_not_followed() {
        let fixture = Fixture::new("directory-link");
        let real = fixture.path.join("real");
        let link = fixture.path.join("alias");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("main.wzi"), "main").unwrap();
        if create_directory_symlink(&real, &link).is_err() {
            return;
        }

        let request = CompilerRequest::new(CompilerProfile::default());
        let sources =
            discover_format_sources_with_request(&request, std::slice::from_ref(&fixture.path))
                .unwrap();
        assert_eq!(sources.len(), 1);
        assert!(sources[0].display.contains("real"));
        sources.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }

    #[cfg(unix)]
    fn create_file_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_file_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    #[cfg(unix)]
    fn create_directory_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_directory_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_dir(target, link)
    }
}
