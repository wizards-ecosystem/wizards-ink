use super::*;

use crate::compiler_control::{CompilerLimits, CompilerProfile};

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
    scratch.grow(request)?;
    scratch.admit_native_write(request)
}

#[test]
fn native_retry_admits_the_evolving_scratch_capacity() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut scratch = Scratch::new();
    grow_and_admit_twice(&measured, &mut scratch).unwrap();
    let usage = measured.usage();
    assert_eq!(scratch.byte_len(), 16);
    assert_eq!(usage.work, 42);
    assert_eq!(usage.storage, 16);
    scratch.admit_native_write(&measured).unwrap();
    assert_eq!(measured.usage(), usage);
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
