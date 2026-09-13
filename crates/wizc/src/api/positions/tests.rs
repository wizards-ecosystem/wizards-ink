use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use line_index::{LineIndex, TextSize, WideEncoding, WideLineCol};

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
        for line in 0..=source.lines().count() as u32 + 1 {
            for column in 0..=source.len() as u32 + 1 {
                for (columns, encoding) in [
                    (Columns::Scalar, WideEncoding::Utf32),
                    (Columns::Utf16, WideEncoding::Utf16),
                ] {
                    let expected = original
                        .to_utf8(encoding, WideLineCol { line, col: column })
                        .and_then(|position| original.offset(position))
                        .and_then(|offset| {
                            original
                                .try_line_col(offset)
                                .filter(|position| position.line == line)
                                .map(|_| u32::from(offset))
                        });
                    assert_eq!(
                        index.offset(&meter, line, column, columns).unwrap(),
                        expected,
                        "{source:?} at {line}:{column}"
                    );
                }
            }
        }
        index.retire(&meter).unwrap();
        meter.try_publish().unwrap();
    }
}

#[test]
fn index_construction_charges_scans_records_and_actual_sequence_growth() {
    for (source, work, storage) in [("", 1, 64), ("a\nβ😀", 14, 256)] {
        for (work_limit, storage_limit, succeeds) in [
            (work, storage, true),
            (work + 1, storage + 1, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let meter = control(work_limit, storage_limit);
            let result = Index::new(&meter, source);
            if succeeds {
                let index = result.unwrap();
                assert_eq!(
                    meter.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
                let before = meter.usage();
                assert!(meter.cancel_handle().cancel());
                assert_eq!(index.retire(&meter), Err(CompilerError::Cancelled));
                assert_eq!(meter.usage(), before);
                assert_eq!(meter.try_publish(), Err(CompilerError::Cancelled));
            } else {
                let error = result.err().expect("a refused complete index");
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(meter.try_publish(), Err(error));
            }
        }
    }
}

#[test]
fn index_retirement_is_exact_and_stops_before_an_unadmitted_drop_walk() {
    for (source, construction, retirement, storage) in [("", 1, 1, 64), ("a\nβ😀", 14, 6, 256)] {
        let complete = construction + retirement;
        let exact = control(complete, storage);
        let index = Index::new(&exact, source).unwrap();
        index.retire(&exact).unwrap();
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: complete,
                storage,
                ..CompilerUsage::default()
            }
        );
        exact.try_publish().unwrap();

        let refused = control(complete - 1, storage);
        let index = Index::new(&refused, source).unwrap();
        let error = index.retire(&refused).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }

    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let index = Index::new(&cancelled, "a\nβ😀").unwrap();
    let before = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(index.retire(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn source_positions_retire_the_wrapper_and_index_exactly() {
    let exact = CompilerRequest::new(
        CompilerLimits {
            work: 4,
            storage: 128,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    SourcePositions::new(&exact, "")
        .unwrap()
        .retire_with_request(&exact)
        .unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 4,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let refused = CompilerRequest::new(
        CompilerLimits {
            work: 3,
            storage: 128,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let positions = SourcePositions::new(&refused, "").unwrap();
    let error = positions.retire_with_request(&refused).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.try_publish(), Err(error));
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
    assert!(construction.cancel_handle().cancel());
    assert_eq!(index.retire(&construction), Err(CompilerError::Cancelled));
    assert_eq!(construction.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn inverse_position_answers_stop_exactly_before_unadmitted_work() {
    let construction = control(1, 64);
    let index = Index::new(&construction, "").unwrap();

    let exact = control(1, 0);
    assert_eq!(index.offset(&exact, 0, 0, Columns::Utf16).unwrap(), Some(0));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let refused = control(0, 0);
    let error = index.offset(&refused, 0, 0, Columns::Utf16).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.poll(), Err(error.clone()));
    assert_eq!(refused.try_publish(), Err(error));
    assert_eq!(refused.usage(), CompilerUsage::default());

    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        index.offset(&cancelled, 0, 0, Columns::Scalar),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert!(construction.cancel_handle().cancel());
    assert_eq!(index.retire(&construction), Err(CompilerError::Cancelled));
    assert_eq!(construction.try_publish(), Err(CompilerError::Cancelled));
}
