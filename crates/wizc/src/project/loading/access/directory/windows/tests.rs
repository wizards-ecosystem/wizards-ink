use super::*;

use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use cap_std::ambient_authority;

use crate::compiler_control::{CompilerLimits, CompilerProfile};

static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::single();
        fs::write(fixture.path.join(format!("{}.wzi", "long".repeat(48))), "").unwrap();
        fs::write(fixture.path.join("astral_🧙.wzi"), "").unwrap();
        fixture
    }

    fn single() -> Self {
        let fixture = Self::empty();
        fs::write(fixture.path.join("short.wzi"), "").unwrap();
        fs::write(fixture.path.join("ignored.txt"), "").unwrap();
        fixture
    }

    fn empty() -> Self {
        let id = FIXTURE_ID.fetch_add(1, AtomicOrdering::Relaxed);
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "windows-directory-enumeration-{}-{id}",
                std::process::id()
            ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn open(&self) -> cap_std::fs::Dir {
        cap_std::fs::Dir::open_ambient_dir(&self.path, ambient_authority()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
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

fn grow_and_admit_twice(
    request: &CompilerRequest,
    scratch: &mut Scratch,
) -> Result<(), CompilerError> {
    scratch.grow(request)?;
    scratch.admit_native_write(request)?;
    scratch.admit_native_write(request)?;
    scratch.grow(request)?;
    scratch.admit_native_write(request)?;
    Ok(())
}

fn assert_invalid(request: &CompilerRequest, bytes: Vec<u8>) {
    let mut invalid_candidates = InvalidCandidates::default();
    let result = parse_batch(
        request,
        &bytes,
        Path::new("src"),
        InvalidSource::Reject,
        &mut invalid_candidates,
        &mut |_| Ok(()),
    );
    let Err(EntryError::Io(error)) = result else {
        panic!("malformed record was accepted")
    };
    assert_eq!(error.raw_os_error(), Some(ERROR_INVALID_DATA as i32));
}

fn collect_invalid_candidate(
    request: &CompilerRequest,
    candidates: &mut InvalidCandidates,
    name: &[u8],
) -> Result<(), CompilerError> {
    let decoded = decoded_name(request, name)?;
    assert!(!decoded.valid);
    candidates.push(request, name, decoded.utf8_bytes)
}

fn batch(names: &[&[u16]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let start = bytes.len();
        let unaligned = NAME_OFFSET + size_of_val(*name);
        let record_bytes = unaligned.next_multiple_of(WORD_BYTES);
        bytes.resize(start + record_bytes, 0);
        if index + 1 < names.len() {
            write_u32(&mut bytes, start, record_bytes as u32);
        }
        write_u32(
            &mut bytes,
            start + NAME_LENGTH_OFFSET,
            size_of_val(*name) as u32,
        );
        for (unit, output) in name
            .iter()
            .zip(bytes[start + NAME_OFFSET..start + unaligned].chunks_exact_mut(2))
        {
            output.copy_from_slice(&unit.to_le_bytes());
        }
    }
    bytes
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + size_of::<u32>()].copy_from_slice(&value.to_le_bytes());
}

fn wide_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

#[test]
fn native_retry_admits_only_the_evolving_high_water() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut scratch = Scratch::new();
    grow_and_admit_twice(&measured, &mut scratch).unwrap();
    let usage = measured.usage();
    let bytes = u64::try_from(scratch.byte_len().unwrap()).unwrap();
    assert_eq!(usage.work, bytes.checked_mul(5).unwrap() / 2 + 1);
    assert_eq!(usage.storage, bytes);
    measured.try_publish().unwrap();

    let exact = request(usage.work, usage.storage);
    grow_and_admit_twice(&exact, &mut Scratch::new()).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let limited = request(usage.work - 1, usage.storage);
    let error = grow_and_admit_twice(&limited, &mut Scratch::new()).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited.poll(), Err(error));
}

#[test]
fn entry_creation_order_does_not_change_the_directory_bill() {
    let forward = Fixture::empty();
    let reverse = Fixture::empty();
    let short = "short";
    let long = "l".repeat(240);
    fs::write(forward.path.join(short), "").unwrap();
    fs::write(forward.path.join(&long), "").unwrap();
    fs::write(reverse.path.join(&long), "").unwrap();
    fs::write(reverse.path.join(short), "").unwrap();

    let forward_request = CompilerRequest::new(CompilerProfile::default());
    for_each_path(
        &forward_request,
        &forward.open(),
        &forward.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |_| panic!("a non-source entry reached the visitor"),
    )
    .unwrap();
    let usage = forward_request.usage();
    forward_request.try_publish().unwrap();

    let reverse_request = CompilerRequest::new(CompilerProfile::default());
    for_each_path(
        &reverse_request,
        &reverse.open(),
        &reverse.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |_| panic!("a non-source entry reached the visitor"),
    )
    .unwrap();
    assert_eq!(reverse_request.usage(), usage);
    reverse_request.try_publish().unwrap();
}

#[test]
fn native_batch_packing_does_not_change_the_record_bill() {
    let short: Vec<u16> = "short".encode_utf16().collect();
    let long: Vec<u16> = "l".repeat(240).encode_utf16().collect();

    let together = CompilerRequest::new(CompilerProfile::default());
    let mut candidates = InvalidCandidates::default();
    parse_batch(
        &together,
        &batch(&[&short, &long]),
        Path::new("src"),
        InvalidSource::Reject,
        &mut candidates,
        &mut |_| panic!("a non-source entry reached the visitor"),
    )
    .unwrap();
    let usage = together.usage();
    together.try_publish().unwrap();

    let separate = CompilerRequest::new(CompilerProfile::default());
    let mut candidates = InvalidCandidates::default();
    for name in [&short[..], &long[..]] {
        parse_batch(
            &separate,
            &batch(&[name]),
            Path::new("src"),
            InvalidSource::Reject,
            &mut candidates,
            &mut |_| panic!("a non-source entry reached the visitor"),
        )
        .unwrap();
    }
    assert_eq!(separate.usage(), usage);
    separate.try_publish().unwrap();
}

#[test]
fn native_enumeration_grows_and_preserves_unicode_names() {
    let fixture = Fixture::new();
    let opened = fixture.open();
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut paths = Vec::new();
    for_each_path(
        &request,
        &opened,
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |path| {
            paths.push(path);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(paths.len(), 3);
    assert!(paths.contains(&fixture.path.join("short.wzi")));
    assert!(paths.contains(&fixture.path.join("astral_🧙.wzi")));
    assert!(paths.iter().any(|path| {
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("longlonglong")
    }));
    request.try_publish().unwrap();
}

#[test]
fn native_ill_formed_source_names_do_not_alias_lossy_unicode() {
    let fixture = Fixture::single();
    let invalid_name = OsString::from_wide(&[
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ]);
    fs::write(fixture.path.join(invalid_name), "").unwrap();
    fs::write(fixture.path.join("�.wzi"), "").unwrap();

    let skipped = CompilerRequest::new(CompilerProfile::default());
    let mut skipped_paths = Vec::new();
    for_each_path(
        &skipped,
        &fixture.open(),
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Skip,
        &mut |path| {
            skipped_paths.push(path);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(skipped_paths.len(), 2);
    assert!(skipped_paths.contains(&fixture.path.join("short.wzi")));
    assert!(skipped_paths.contains(&fixture.path.join("�.wzi")));
    skipped.try_publish().unwrap();

    let rejected = CompilerRequest::new(CompilerProfile::default());
    let mut rejected_paths = Vec::new();
    let result = for_each_path(
        &rejected,
        &fixture.open(),
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |path| {
            rejected_paths.push(path);
            Ok(())
        },
    );
    assert_eq!(rejected_paths.len(), 2);
    let Err(EntryError::Compiler(CompilerError::Load(error))) = result else {
        panic!("ill-formed source did not use invalid-module-path")
    };
    assert_eq!(error.code, "invalid-module-path");
    assert!(error.path.ends_with("�.wzi"));
    assert_eq!(rejected.poll(), Err(CompilerError::Load(error.clone())));
    assert_eq!(rejected.try_publish(), Err(CompilerError::Load(error)));
}

#[test]
fn native_enumeration_has_exact_limits_and_prepays_abnormal_retirement() {
    let fixture = Fixture::single();
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut measured_count = 0;
    for_each_path(
        &measured,
        &fixture.open(),
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |_| {
            measured_count += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(measured_count, 1);
    let usage = measured.usage();

    let exact = request(usage.work, usage.storage);
    let mut exact_count = 0;
    for_each_path(
        &exact,
        &fixture.open(),
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |_| {
            exact_count += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(exact_count, 1);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let error = for_each_path(
            &limited,
            &fixture.open(),
            &fixture.path,
            LoadFailureMode::Stop,
            InvalidSource::Reject,
            &mut |_| Ok(()),
        )
        .unwrap_err();
        let EntryError::Compiler(error) = error else {
            panic!("limit refusal was not a compiler error")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let cancel = cancelled.cancel_handle();
    let mut cancelled_count = 0;
    let result = for_each_path(
        &cancelled,
        &fixture.open(),
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |_| {
            cancelled_count += 1;
            assert!(cancel.cancel());
            cancelled.poll()?;
            Ok(())
        },
    );
    assert_eq!(cancelled_count, 1);
    let Err(EntryError::Compiler(error)) = result else {
        panic!("callback cancellation was not propagated")
    };
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(cancelled.poll(), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let invalidated = CompilerRequest::new(CompilerProfile::default());
    let mut invalidated_count = 0;
    let result = for_each_path(
        &invalidated,
        &fixture.open(),
        &fixture.path,
        LoadFailureMode::Stop,
        InvalidSource::Reject,
        &mut |_| {
            invalidated_count += 1;
            Err(invalidated.fail(CompilerError::Invalidated))
        },
    );
    assert_eq!(invalidated_count, 1);
    let Err(EntryError::Compiler(error)) = result else {
        panic!("callback invalidation was not propagated")
    };
    assert_eq!(error, CompilerError::Invalidated);
    assert_eq!(invalidated.poll(), Err(CompilerError::Invalidated));
    assert_eq!(invalidated.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn parser_filters_exact_extensions_and_handles_astral_utf16() {
    let not_source: Vec<u16> = "ignored.txt".encode_utf16().collect();
    let dot_file: Vec<u16> = ".wzi".encode_utf16().collect();
    let wrong_case: Vec<u16> = "wrong.WZI".encode_utf16().collect();
    let source: Vec<u16> = "astral_🧙.wzi".encode_utf16().collect();
    let batch = batch(&[&not_source, &dot_file, &wrong_case, &source]);
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut paths = Vec::new();
    let mut invalid_candidates = InvalidCandidates::default();
    assert!(matches!(
        parse_batch(
            &request,
            &batch,
            Path::new("src"),
            InvalidSource::Reject,
            &mut invalid_candidates,
            &mut |path| {
                paths.push(path);
                Ok(())
            },
        ),
        Ok(())
    ));
    assert_eq!(paths, [PathBuf::from("src/astral_🧙.wzi")]);
    assert!(invalid_candidates.names.is_empty());
}

#[test]
fn invalid_utf16_keeps_skip_and_reject_semantics_distinct() {
    let name = [
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ];
    let batch = batch(&[&name]);
    let skipped = CompilerRequest::new(CompilerProfile::default());
    let mut visits = 0;
    let mut skipped_candidates = InvalidCandidates::default();
    assert!(matches!(
        parse_batch(
            &skipped,
            &batch,
            Path::new("src"),
            InvalidSource::Skip,
            &mut skipped_candidates,
            &mut |_| {
                visits += 1;
                Ok(())
            },
        ),
        Ok(())
    ));
    assert_eq!(visits, 0);
    assert!(skipped_candidates.names.is_empty());
    skipped.try_publish().unwrap();

    let rejected = CompilerRequest::new(CompilerProfile::default());
    let mut rejected_candidates = InvalidCandidates::default();
    assert!(matches!(
        parse_batch(
            &rejected,
            &batch,
            Path::new("src"),
            InvalidSource::Reject,
            &mut rejected_candidates,
            &mut |_| panic!("an invalid name must not reach the path visitor"),
        ),
        Ok(())
    ));
    let result = reject_invalid_candidates(
        &rejected,
        Path::new("src"),
        LoadFailureMode::Stop,
        &rejected_candidates,
    );
    let Err(EntryError::Compiler(error)) = result else {
        panic!("invalid UTF-16 did not become a compiler error")
    };
    let CompilerError::Load(load) = &error else {
        panic!("invalid UTF-16 did not use the module-path boundary")
    };
    assert_eq!(load.code, "invalid-module-path");
    assert!(load.path.ends_with("�.wzi"));
    assert_eq!(rejected.poll(), Err(error.clone()));
    assert_eq!(rejected.try_publish(), Err(error));
}

#[test]
fn invalid_utf16_selection_is_stable_across_enumeration_order() {
    let upper = [
        u16::from(b'A'),
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ];
    let lower = [
        u16::from(b'a'),
        0xd801,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ];
    let later = [
        u16::from(b'b'),
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ];
    let mut outcomes = Vec::new();
    for names in [
        [&later[..], &lower[..], &upper[..]],
        [&upper[..], &lower[..], &later[..]],
    ] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut candidates = InvalidCandidates::default();
        for name in names {
            let bytes = batch(&[name]);
            assert!(matches!(
                parse_batch(
                    &request,
                    &bytes,
                    Path::new("src"),
                    InvalidSource::Reject,
                    &mut candidates,
                    &mut |_| panic!("invalid names do not reach the visitor"),
                ),
                Ok(())
            ));
        }
        let result = reject_invalid_candidates(
            &request,
            Path::new("src"),
            LoadFailureMode::Stop,
            &candidates,
        );
        let Err(EntryError::Compiler(error @ CompilerError::Load(_))) = result else {
            panic!("candidate did not use the invalid-module-path boundary")
        };
        outcomes.push((error, request.usage()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    let CompilerError::Load(error) = &outcomes[0].0 else {
        unreachable!()
    };
    assert!(error.path.ends_with("A�.wzi"));

    let dotted_i = wide_bytes(&[
        '\u{130}' as u16,
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ]);
    let zed = wide_bytes(&[
        u16::from(b'z'),
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ]);
    assert_eq!(compare_invalid_names(&dotted_i, &zed), Ordering::Greater);
}

#[test]
fn invalid_candidate_collection_has_exact_abnormal_boundaries() {
    let later = wide_bytes(&[
        u16::from(b'b'),
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ]);
    let earlier = wide_bytes(&[
        u16::from(b'a'),
        0xd800,
        u16::from(b'.'),
        u16::from(b'w'),
        u16::from(b'z'),
        u16::from(b'i'),
    ]);

    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut candidates = InvalidCandidates::default();
    collect_invalid_candidate(&measured, &mut candidates, &later).unwrap();
    collect_invalid_candidate(&measured, &mut candidates, &earlier).unwrap();
    assert_eq!(
        candidates.canonical(&measured).unwrap().unwrap().name,
        earlier
    );
    let usage = measured.usage();

    let exact = request(usage.work, usage.storage);
    let mut candidates = InvalidCandidates::default();
    collect_invalid_candidate(&exact, &mut candidates, &later).unwrap();
    collect_invalid_candidate(&exact, &mut candidates, &earlier).unwrap();
    assert_eq!(candidates.canonical(&exact).unwrap().unwrap().name, earlier);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limited in [
        request(usage.work - 1, usage.storage),
        request(usage.work, usage.storage - 1),
    ] {
        let mut candidates = InvalidCandidates::default();
        let result = (|| {
            collect_invalid_candidate(&limited, &mut candidates, &later)?;
            collect_invalid_candidate(&limited, &mut candidates, &earlier)?;
            candidates.canonical(&limited)?;
            Ok::<_, CompilerError>(())
        })();
        let error = result.unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(!candidates.names.is_empty());
        assert_eq!(candidates.names[0].name, later);
        if candidates.names.len() == 2 {
            assert_eq!(candidates.names[1].name, earlier);
        }
        assert_eq!(limited.poll(), Err(error.clone()));
        assert_eq!(limited.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let mut candidates = InvalidCandidates::default();
    collect_invalid_candidate(&cancelled, &mut candidates, &later).unwrap();
    collect_invalid_candidate(&cancelled, &mut candidates, &earlier).unwrap();
    assert!(cancelled.cancel_handle().cancel());
    let Err(error) = candidates.canonical(&cancelled) else {
        panic!("cancelled selection succeeded")
    };
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(candidates.names.len(), 2);
    assert_eq!(candidates.names[0].name, later);
    assert_eq!(candidates.names[1].name, earlier);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn parser_rejects_truncation_odd_names_and_invalid_offsets() {
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_invalid(&request, vec![0; NAME_OFFSET - 1]);

    let source: Vec<u16> = "a.wzi".encode_utf16().collect();
    let mut odd = batch(&[&source]);
    write_u32(&mut odd, NAME_LENGTH_OFFSET, 1);
    assert_invalid(&request, odd);

    let mut truncated = batch(&[&source]);
    write_u32(&mut truncated, NAME_LENGTH_OFFSET, u32::MAX);
    assert_invalid(&request, truncated);

    let mut overlapping = batch(&[&source]);
    write_u32(&mut overlapping, 0, 1);
    assert_invalid(&request, overlapping);

    let mut outside = batch(&[&source]);
    write_u32(&mut outside, 0, u32::MAX);
    assert_invalid(&request, outside);
}

#[test]
fn callback_error_stops_before_a_later_record() {
    let source: Vec<u16> = "a.wzi".encode_utf16().collect();
    let mut bytes = batch(&[&source]);
    let next = bytes.len() as u32;
    write_u32(&mut bytes, 0, next);
    bytes.push(0);
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut invalid_candidates = InvalidCandidates::default();
    let result = parse_batch(
        &request,
        &bytes,
        Path::new("src"),
        InvalidSource::Reject,
        &mut invalid_candidates,
        &mut |_| Err(request.fail(CompilerError::Invalidated)),
    );
    assert!(matches!(
        result,
        Err(EntryError::Compiler(CompilerError::Invalidated))
    ));
}

#[test]
fn only_a_name_surrogate_reparse_tag_is_a_link() {
    const SYMLINK: u32 = 0xA000_000C;
    const MOUNT_POINT: u32 = 0xA000_0003;
    const CLOUD: u32 = 0x9000_001A;
    const DEDUP: u32 = 0x8000_0013;
    for tag in [SYMLINK, MOUNT_POINT] {
        assert_eq!(
            kind_from_attributes(FILE_ATTRIBUTE_REPARSE_POINT, tag),
            PathKind::Symlink
        );
    }
    for tag in [CLOUD, DEDUP] {
        assert_eq!(
            kind_from_attributes(FILE_ATTRIBUTE_REPARSE_POINT, tag),
            PathKind::Regular
        );
        assert_eq!(
            kind_from_attributes(FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY, tag),
            PathKind::Directory
        );
    }
    for tag in [
        REPARSE_TAG_APPEXECLINK,
        REPARSE_TAG_AF_UNIX,
        REPARSE_TAG_LX_FIFO,
        REPARSE_TAG_LX_CHR,
        REPARSE_TAG_LX_BLK,
    ] {
        assert_eq!(
            kind_from_attributes(FILE_ATTRIBUTE_REPARSE_POINT, tag),
            PathKind::Other
        );
    }
}
