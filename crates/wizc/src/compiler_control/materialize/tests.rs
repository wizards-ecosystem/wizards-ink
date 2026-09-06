use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[test]
fn appending_formatted_text_keeps_one_capacity_owner_across_refusal() {
    let meter = CompilerControl::new(
        CompilerLimits {
            work: 9,
            storage: 8,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut output = String::new();
    let mut capacity = 0;
    append_format(&meter, &mut output, &mut capacity, format_args!("ab")).unwrap();
    assert_eq!((output.as_str(), capacity), ("ab", 4));
    append_format(&meter, &mut output, &mut capacity, format_args!("cd")).unwrap();
    assert_eq!((output.as_str(), capacity), ("abcd", 4));
    append_format(&meter, &mut output, &mut capacity, format_args!("e")).unwrap();
    assert_eq!((output.as_str(), capacity), ("abcde", 8));
    assert_eq!(meter.usage().work, 9);
    assert_eq!(meter.usage().storage, 8);
    let error = append_format(&meter, &mut output, &mut capacity, format_args!("f")).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!((output.as_str(), capacity), ("abcde", 8));
    assert_eq!(
        append_format(&meter, &mut output, &mut capacity, format_args!("")),
        Err(error)
    );
}

#[test]
fn formatted_append_preserves_partial_progress_and_first_error() {
    struct Chunks;
    impl fmt::Display for Chunks {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("ab")?;
            formatter.write_str("cde")?;
            panic!("formatting must stop at its first refused write");
        }
    }
    let meter = CompilerControl::new(
        CompilerLimits {
            work: 2,
            storage: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut output = String::new();
    let mut capacity = 0;
    let error =
        append_format(&meter, &mut output, &mut capacity, format_args!("{Chunks}")).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(meter.poll(), Err(error));
    assert_eq!((output.as_str(), capacity), ("ab", 4));

    struct MustNotRender;
    impl fmt::Display for MustNotRender {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("a cancelled formatter must not start");
        }
    }
    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        append_format(
            &cancelled,
            &mut output,
            &mut capacity,
            format_args!("{MustNotRender}")
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!((output.as_str(), capacity), ("ab", 4));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}
