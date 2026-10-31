use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

#[test]
fn request_arithmetic_overflow_is_a_sticky_compiler_failure() {
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        crate::lsp::metering::request_capacity(&request, usize::MAX, 1),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));

    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        crate::lsp::metering::request_work_sum(&request, u64::MAX, 1),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));

    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        crate::lsp::metering::request_work_product(&request, u64::MAX, 2),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));
}
