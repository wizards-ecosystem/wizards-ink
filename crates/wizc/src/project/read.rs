use std::io::{self, Read};
use std::path::Path;

use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerUsage, logical_capacity_growth,
};

use super::LoadError;

const CHUNK_BYTES: usize = 4_096;

pub(super) fn source(
    control: &CompilerControl,
    mut input: impl Read,
    path: &Path,
) -> Result<String, CompilerError> {
    let mut bytes = Vec::new();
    let mut capacity = 0_u64;
    let mut chunk = [0_u8; CHUNK_BYTES];
    loop {
        let remaining = control.limits().source_bytes - bytes.len() as u64;
        let requested = (remaining.min(CHUNK_BYTES as u64 - 1) + 1) as usize;
        let count = fill(control, &mut input, &mut chunk[..requested], path)?;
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
        )
    })
}

fn fill(
    control: &CompilerControl,
    input: &mut impl Read,
    chunk: &mut [u8],
    path: &Path,
) -> Result<usize, CompilerError> {
    let mut filled = 0;
    while filled < chunk.len() {
        control.poll()?;
        match input.read(&mut chunk[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(unreadable(control, path, error)),
        }
    }
    Ok(filled)
}

fn unreadable(control: &CompilerControl, path: &Path, error: io::Error) -> CompilerError {
    stop(
        control,
        CompilerError::Load(LoadError::unreadable(path, error)),
    )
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

    impl Read for Observed<'_> {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let count = output.len().min(self.fragment).min(self.bytes.len());
            output[..count].copy_from_slice(&self.bytes[..count]);
            self.bytes = &self.bytes[count..];
            self.consumed += count;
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
        assert_eq!(operation.usage().work, 12);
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
        assert_eq!(results[0].1.work, 12);
        assert_eq!(results[0].1.storage, 6);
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
            message: "cannot read main.wzi: fixture denied".into(),
        });
        assert_eq!(
            source(&operation, Failed, Path::new("main.wzi")),
            Err(expected.clone())
        );
        assert_eq!(operation.stop_reason(), Some(expected));
        assert_eq!(operation.usage(), CompilerUsage::default());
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
