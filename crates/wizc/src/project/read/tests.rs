use super::*;

use crate::compiler_control::CompilerLimits;

const SOURCE: &[u8] = b"// \xc3\xa9\n";

struct Observed<'bytes> {
    bytes: &'bytes [u8],
    fragment: usize,
    consumed: usize,
}

impl Read for Observed<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = output.len().min(self.fragment).min(self.bytes.len());
        output[..count].copy_from_slice(&self.bytes[..count]);
        self.bytes = &self.bytes[count..];
        self.consumed += count;
        Ok(count)
    }
}

struct Interrupted<'bytes> {
    bytes: &'bytes [u8],
    interrupted: bool,
}

impl Read for Interrupted<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        let count = output.len().min(self.bytes.len());
        output[..count].copy_from_slice(&self.bytes[..count]);
        self.bytes = &self.bytes[count..];
        Ok(count)
    }
}

fn control(limit: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            source_bytes: limit,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    )
}

fn bounded_control(source_bytes: u64, work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            source_bytes,
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn bounded_request(source_bytes: u64, work: u64, storage: u64) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            source_bytes,
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn raw_utf8_bytes_have_an_exact_boundary_and_one_byte_lookahead() {
    assert_eq!(SOURCE.len(), 6);
    let operation = control(6);
    let mut input = Observed {
        bytes: SOURCE,
        fragment: usize::MAX,
        consumed: 0,
    };
    assert_eq!(
        read_stream(
            &operation,
            &mut input,
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        )
        .unwrap(),
        "// é\n"
    );
    assert_eq!(input.consumed, 6);
    assert_eq!(operation.usage().work, 13);
    assert_eq!(operation.usage().storage, 6);
    assert_eq!(operation.usage().operation_source_bytes, 0);

    let operation = control(5);
    let mut input = Observed {
        bytes: SOURCE,
        fragment: 2,
        consumed: 0,
    };
    assert_eq!(
        read_stream(
            &operation,
            &mut input,
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        ),
        Err(CompilerError::BudgetExceeded {
            accounting_version: 1,
            limits: operation.limits(),
            field: crate::compiler_control::LimitField::SourceBytes,
        })
    );
    assert_eq!(input.consumed, 6);
    assert_eq!(operation.usage(), CompilerUsage::default());
}

#[test]
fn fragmented_reads_have_the_same_bill_and_result() {
    let mut results = Vec::new();
    for fragment in [1, 2, 5, usize::MAX] {
        let operation = control(6);
        let mut input = Observed {
            bytes: SOURCE,
            fragment,
            consumed: 0,
        };
        let result = read_stream(
            &operation,
            &mut input,
            Path::new("main.wzi"),
            LoadFailureMode::Stop,
        )
        .unwrap();
        assert_eq!(input.consumed, 6);
        results.push((result, operation.usage()));
    }
    assert!(results.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(results[0].1.work, 13);
    assert_eq!(results[0].1.storage, 6);
}

#[test]
fn interrupted_reads_and_buffer_retirement_have_exact_work_limits() {
    let measured = control(6);
    let input = Interrupted {
        bytes: SOURCE,
        interrupted: false,
    };
    assert_eq!(
        read_stream(
            &measured,
            input,
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        )
        .unwrap(),
        "// é\n"
    );
    let usage = measured.usage();
    assert_eq!(usage.work, 14);
    assert_eq!(usage.storage, 6);
    measured.try_publish().unwrap();

    let exact = bounded_control(6, usage.work, usage.storage);
    let input = Interrupted {
        bytes: SOURCE,
        interrupted: false,
    };
    assert_eq!(
        read_stream(&exact, input, Path::new("main.wzi"), LoadFailureMode::Stop).unwrap(),
        "// é\n"
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let limited = bounded_control(6, usage.work - 1, usage.storage);
    let input = Interrupted {
        bytes: SOURCE,
        interrupted: false,
    };
    let error = read_stream(
        &limited,
        input,
        Path::new("main.wzi"),
        LoadFailureMode::Stop,
    )
    .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited.usage().work, 8);
    assert_eq!(limited.usage().storage, 6);
    assert_eq!(limited.poll(), Err(error));
}

#[test]
fn file_open_and_handle_retirement_are_admitted_before_opening() {
    let path = std::env::temp_dir().join(format!(
        "wizzy-source-open-accounting-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, []).unwrap();

    let exact = bounded_request(0, 2, 0);
    assert_eq!(read_source_with_request(&exact, &path).unwrap(), "");
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 2,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let missing = path.with_extension("missing");
    let limited = bounded_request(0, 1, 0);
    let error = read_source_with_request(&limited, &missing).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited.usage(), CompilerUsage::default());
    assert_eq!(limited.poll(), Err(error));

    std::fs::remove_file(path).unwrap();
}

#[test]
fn zero_source_allowance_distinguishes_empty_input_without_copying() {
    let operation = control(0);
    assert_eq!(
        read_stream(
            &operation,
            &[][..],
            Path::new("empty.wzi"),
            LoadFailureMode::Stop
        ),
        Ok(String::new())
    );
    assert_eq!(operation.usage(), CompilerUsage::default());
    let mut input = Observed {
        bytes: SOURCE,
        fragment: usize::MAX,
        consumed: 0,
    };
    assert!(matches!(
        read_stream(
            &operation,
            &mut input,
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        ),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(input.consumed, 1);
    assert_eq!(operation.usage(), CompilerUsage::default());
}

#[test]
fn existing_io_failure_is_a_load_failure_with_its_path() {
    struct Failed;
    impl Read for Failed {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "fixture denied",
            ))
        }
    }
    let operation = control(6);
    let expected = CompilerError::Load(LoadError {
        code: "cannot-read",
        path: "main.wzi".into(),
        message: "cannot read main.wzi: permission denied".into(),
    });
    assert_eq!(
        read_stream(
            &operation,
            Failed,
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        ),
        Err(expected.clone())
    );
    assert_eq!(operation.stop_reason(), Some(expected));
    assert_eq!(
        operation.usage(),
        CompilerUsage {
            work: 93,
            storage: 120,
            ..CompilerUsage::default()
        }
    );

    let batch = control(6);
    assert!(matches!(
        read_stream(
            &batch,
            Failed,
            Path::new("main.wzi"),
            LoadFailureMode::Recover
        ),
        Err(CompilerError::Load(LoadError {
            code: "cannot-read",
            ..
        }))
    ));
    assert_eq!(batch.stop_reason(), None);
    assert_eq!(
        read_stream(
            &batch,
            &b""[..],
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        ),
        Ok(String::new())
    );
}

#[test]
fn cancelled_input_is_not_read_and_invalid_utf8_keeps_the_load_error() {
    let operation = control(6);
    operation.cancel_handle().cancel();
    let mut input = Observed {
        bytes: SOURCE,
        fragment: 1,
        consumed: 0,
    };
    assert_eq!(
        read_stream(
            &operation,
            &mut input,
            Path::new("main.wzi"),
            LoadFailureMode::Stop
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(input.consumed, 0);
    let operation = control(1);
    let error = read_stream(
        &operation,
        &[0xff][..],
        Path::new("invalid.wzi"),
        LoadFailureMode::Stop,
    )
    .unwrap_err();
    let CompilerError::Load(error) = error else {
        panic!("invalid UTF-8 is a load failure")
    };
    assert_eq!(error.code, "cannot-read");
    assert_eq!(error.path, "invalid.wzi");
}
