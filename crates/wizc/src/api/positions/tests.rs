use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use line_index::{LineIndex, TextSize, WideEncoding};

fn control(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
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
fn positions_preserve_scalar_and_utf16_columns_and_reject_partial_characters() {
    for source in ["", "a\nb", "\r\n", "éλ😀\n中🙂\r\nz", "\n\n", "\r"] {
        let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        let index = Index::new(&meter, source).unwrap();
        let original = LineIndex::new(source);
        for offset in 0..=source.len() as u32 + 1 {
            for (columns, encoding) in [
                (Columns::Scalar, WideEncoding::Utf32),
                (Columns::Utf16, WideEncoding::Utf16),
            ] {
                let expected = original
                    .try_line_col(TextSize::new(offset))
                    .and_then(|position| original.to_wide(encoding, position))
                    .map(|position| At {
                        line: position.line,
                        column: position.col,
                    });
                assert_eq!(
                    index.at(&meter, offset, columns).unwrap(),
                    expected,
                    "{source:?} at {offset}"
                );
            }
        }
    }
}

#[test]
fn index_construction_charges_scans_records_and_actual_sequence_growth() {
    for (source, work, storage) in [("", 1, 64), ("a\nβ😀", 12, 256)] {
        for (work_limit, storage_limit, succeeds) in [
            (work, storage, true),
            (work + 1, storage + 1, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let meter = control(work_limit, storage_limit);
            let result = Index::new(&meter, source);
            if succeeds {
                assert!(result.is_ok());
                assert_eq!(
                    meter.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                let error = result.err().expect("a refused complete index");
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(meter.try_publish(), Err(error));
            }
        }
    }
}

#[test]
fn position_answers_have_their_own_limits_and_observe_cancellation() {
    let construction = control(1, 64);
    let index = Index::new(&construction, "").unwrap();
    for (work, storage, succeeds) in [(2, 64, true), (1, 64, false), (2, 63, false)] {
        let meter = control(work, storage);
        let answer = index.at(&meter, 0, Columns::Scalar);
        if succeeds {
            assert_eq!(answer.unwrap(), Some(At { line: 0, column: 0 }));
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 64,
                    ..CompilerUsage::default()
                }
            );
        } else {
            let error = answer.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.try_publish(), Err(error));
        }
    }
    let invalid = control(1, 0);
    assert_eq!(index.at(&invalid, 1, Columns::Scalar).unwrap(), None);
    assert_eq!(
        invalid.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );

    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        index.at(&cancelled, 0, Columns::Utf16),
        Err(CompilerError::Cancelled)
    );
    assert!(matches!(
        Index::new(&cancelled, "a"),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    let fresh = control(2, 64);
    assert_eq!(
        index.at(&fresh, 0, Columns::Scalar).unwrap(),
        Some(At { line: 0, column: 0 })
    );
}
