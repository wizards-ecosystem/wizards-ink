use std::io::{self, Read};
use std::path::Path;

use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerRequest, CompilerUsage, logical_capacity_growth,
};

use super::LoadError;

const CHUNK_BYTES: usize = 4_096;

pub fn read_source_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    read_source(request, path, true)
}

/// Reads one source in a batch while leaving ordinary load errors recoverable.
pub fn read_source_in_batch_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<String, CompilerError> {
    read_source(request, path, false)
}

fn read_source(
    request: &CompilerRequest,
    path: &Path,
    stop_on_load_error: bool,
) -> Result<String, CompilerError> {
    let control = request.control();
    control.poll()?;
    precharge_file_open_and_retirement(request)?;
    let file = std::fs::File::open(path)
        .map_err(|error| unreadable(control, path, error, stop_on_load_error))?;
    control.poll()?;
    source_with_policy(control, file, path, stop_on_load_error)
}

pub(in crate::project) fn precharge_file_open_and_retirement(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.control().charge_work(2)
}

#[cfg(any(test, not(target_family = "wasm")))]
pub(super) fn source(
    control: &CompilerControl,
    input: impl Read,
    path: &Path,
) -> Result<String, CompilerError> {
    source_with_policy(control, input, path, true)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn source_in_batch(
    control: &CompilerControl,
    input: impl Read,
    path: &Path,
) -> Result<String, CompilerError> {
    source_with_policy(control, input, path, false)
}

fn source_with_policy(
    control: &CompilerControl,
    mut input: impl Read,
    path: &Path,
    stop_on_load_error: bool,
) -> Result<String, CompilerError> {
    let mut bytes = Vec::new();
    let mut capacity = 0_u64;
    let mut chunk = [0_u8; CHUNK_BYTES];
    loop {
        let remaining = control.limits().source_bytes - bytes.len() as u64;
        let requested = (remaining.min(CHUNK_BYTES as u64 - 1) + 1) as usize;
        let count = fill(
            control,
            &mut input,
            &mut chunk[..requested],
            path,
            stop_on_load_error,
        )?;
        if count == 0 {
            break;
        }
        let length = bytes.len() as u64 + count as u64;
        control.check_source_bytes(length)?;
        let next_capacity = logical_capacity_growth(capacity, length)
            .ok_or_else(|| stop(control, control.budget_error()))?;
        let moved = if next_capacity > capacity {
            bytes.len() as u64
        } else {
            0
        };
        let work = moved
            .checked_add(count as u64)
            .and_then(|work| work.checked_add(u64::from(capacity == 0)))
            .ok_or_else(|| stop(control, control.budget_error()))?;
        control.charge(CompilerUsage {
            work,
            storage: next_capacity - capacity,
            ..CompilerUsage::default()
        })?;
        let requested_capacity = usize::try_from(next_capacity)
            .map_err(|_| stop(control, CompilerError::AllocationFailed))?;
        bytes
            .try_reserve_exact(requested_capacity - bytes.len())
            .map_err(|_| stop(control, CompilerError::AllocationFailed))?;
        capacity = next_capacity;
        bytes.extend_from_slice(&chunk[..count]);
    }
    control.charge_work(bytes.len() as u64)?;
    String::from_utf8(bytes).map_err(|_| {
        unreadable(
            control,
            path,
            io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            ),
            stop_on_load_error,
        )
    })
}

fn fill(
    control: &CompilerControl,
    input: &mut impl Read,
    chunk: &mut [u8],
    path: &Path,
    stop_on_load_error: bool,
) -> Result<usize, CompilerError> {
    let mut filled = 0;
    while filled < chunk.len() {
        control.poll()?;
        match input.read(&mut chunk[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                control.charge_work(1)?;
                continue;
            }
            Err(error) => return Err(unreadable(control, path, error, stop_on_load_error)),
        }
    }
    Ok(filled)
}

fn unreadable(
    control: &CompilerControl,
    path: &Path,
    error: io::Error,
    stop_on_load_error: bool,
) -> CompilerError {
    match LoadError::unreadable_with_control(control, path, &error) {
        Ok(error) => {
            let error = CompilerError::Load(error);
            if stop_on_load_error {
                stop(control, error)
            } else {
                error
            }
        }
        Err(error) => stop(control, error),
    }
}

fn stop(control: &CompilerControl, error: CompilerError) -> CompilerError {
    control.stop(error.clone());
    control.stop_reason().unwrap_or(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::CompilerLimits;

    const SOURCE: &[u8] = b"// \xc3\xa9\n";

    struct Observed<'a> {
        bytes: &'a [u8],
        fragment: usize,
        consumed: usize,
    }

    struct Interrupted<'a> {
        bytes: &'a [u8],
        interrupted: bool,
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
            source(&operation, &mut input, Path::new("main.wzi")).unwrap(),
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
            source(&operation, &mut input, Path::new("main.wzi")),
            Err(CompilerError::BudgetExceeded {
                accounting_version: 1,
                limits: operation.limits(),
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
            let result = source(&operation, &mut input, Path::new("main.wzi")).unwrap();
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
            source(&measured, input, Path::new("main.wzi")).unwrap(),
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
            source(&exact, input, Path::new("main.wzi")).unwrap(),
            "// é\n"
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let limited = bounded_control(6, usage.work - 1, usage.storage);
        let input = Interrupted {
            bytes: SOURCE,
            interrupted: false,
        };
        let error = source(&limited, input, Path::new("main.wzi")).unwrap_err();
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
            source(&operation, &[][..], Path::new("empty.wzi")),
            Ok(String::new())
        );
        assert_eq!(operation.usage(), CompilerUsage::default());
        let mut input = Observed {
            bytes: SOURCE,
            fragment: usize::MAX,
            consumed: 0,
        };
        assert!(matches!(
            source(&operation, &mut input, Path::new("main.wzi")),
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
            source(&operation, Failed, Path::new("main.wzi")),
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
            source_with_policy(&batch, Failed, Path::new("main.wzi"), false),
            Err(CompilerError::Load(LoadError {
                code: "cannot-read",
                ..
            }))
        ));
        assert_eq!(batch.stop_reason(), None);
        assert_eq!(
            source(&batch, &b""[..], Path::new("main.wzi")),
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
            source(&operation, &mut input, Path::new("main.wzi")),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(input.consumed, 0);
        let operation = control(1);
        let error = source(&operation, &[0xff][..], Path::new("invalid.wzi")).unwrap_err();
        let CompilerError::Load(error) = error else {
            panic!("invalid UTF-8 is a load failure")
        };
        assert_eq!(error.code, "cannot-read");
        assert_eq!(error.path, "invalid.wzi");
    }
}
