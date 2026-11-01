use super::*;

use crate::api::RetireWithRequest;
use crate::compiler_control::CompilerUsage;
use crate::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
use crate::diagnostics::Diagnostic;

fn unstable(request: &CompilerRequest) -> Result<Vec<Diagnostic>, FormatError> {
    let source = "fn main() {}\n";
    let output = "fn other() {}\n";
    let source_lexed = crate::syntax::lex(source).unwrap();
    let source_parsed = crate::syntax::parse(source).unwrap();
    let output_lexed = crate::syntax::lex(output).unwrap();
    let output_parsed = crate::syntax::parse(output).unwrap();
    match verify(
        request.control(),
        &ParsedText {
            source,
            lexed: &source_lexed,
            parsed: &source_parsed,
        },
        &ParsedText {
            source: output,
            lexed: &output_lexed,
            parsed: &output_parsed,
        },
    ) {
        Err(FormatError::Diagnostics(diagnostics)) => Ok(diagnostics),
        Err(error) => Err(error),
        Ok(()) => panic!("different syntax unexpectedly verified"),
    }
}

#[test]
fn unstable_diagnostic_collection_has_exact_shell_slot_and_nested_retirement() {
    const RETIREMENT_WORK: u64 = 4;
    let measured = CompilerRequest::new(CompilerProfile::default());
    let diagnostics = unstable(&measured).unwrap();
    assert_eq!(diagnostics.len(), 1);
    let construction = measured.usage();
    diagnostics.retire_with_request(&measured).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + RETIREMENT_WORK);
    assert_eq!(complete.storage, construction.storage);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: complete.work,
            storage: complete.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let diagnostics = unstable(&exact).unwrap();
    assert_eq!(exact.usage(), construction);
    diagnostics.retire_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: complete.work - 1,
            storage: complete.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let diagnostics = unstable(&one_under).unwrap();
    assert_eq!(one_under.usage(), construction);
    let error = diagnostics.retire_with_request(&one_under).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        unstable(&cancelled),
        Err(FormatError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}
