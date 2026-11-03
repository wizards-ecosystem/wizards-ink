use super::*;

use line_index::{LineIndex, TextSize, WideEncoding, WideLineCol};

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

struct IndexBoundary<'control> {
    control: &'control CompilerControl,
    calls: std::cell::Cell<usize>,
    stop: Option<(usize, u8)>,
}

impl IndexBoundary<'_> {
    fn step(&self) -> Result<(), CompilerError> {
        let at = self.calls.get() + 1;
        self.calls.set(at);
        if let Some((stop, mode)) = self.stop
            && at == stop
        {
            match mode {
                0 => return Err(self.control.stop_error(CompilerError::Invalidated)),
                1 => {
                    self.control.cancel_handle().cancel();
                }
                _ => panic!("index owner boundary"),
            }
        }
        self.control.poll()
    }
}

impl Budget for IndexBoundary<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.step()?;
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.step()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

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
fn a_lone_carriage_return_ends_a_line() {
    let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let index = SourceIndex::new(&meter, "a\rb\r\nc\r").unwrap();
    for (offset, line, column) in [
        (0, 0, 0),
        (1, 0, 1),
        (2, 1, 0),
        (3, 1, 1),
        (5, 2, 0),
        (7, 3, 0),
    ] {
        assert_eq!(
            index.at(&meter, offset, PositionColumns::Scalar).unwrap(),
            Some(At { line, column }),
            "at {offset}"
        );
        assert_eq!(
            index
                .offset(&meter, line, column, PositionColumns::Scalar)
                .unwrap(),
            Some(offset),
            "of {line}:{column}"
        );
    }
}

#[test]
fn positions_preserve_scalar_and_utf16_columns_and_reject_partial_characters() {
    for source in ["", "a\nb", "\r\n", "éλ😀\n中🙂\r\nz", "\n\n"] {
        let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        let index = SourceIndex::new(&meter, source).unwrap();
        let original = LineIndex::new(source);
        for offset in 0..=source.len() as u32 + 1 {
            for (columns, encoding) in [
                (PositionColumns::Scalar, WideEncoding::Utf32),
                (PositionColumns::Utf16, WideEncoding::Utf16),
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
                    (PositionColumns::Scalar, WideEncoding::Utf32),
                    (PositionColumns::Utf16, WideEncoding::Utf16),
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
            let result = SourceIndex::new(&meter, source);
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
                let error = result.expect_err("a refused complete index");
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
        let index = SourceIndex::new(&exact, source).unwrap();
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
        let index = SourceIndex::new(&refused, source).unwrap();
        let error = index.retire(&refused).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }

    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let index = SourceIndex::new(&cancelled, "a\nβ😀").unwrap();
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
    let index = SourceIndex::new(&construction, "").unwrap();
    for (work, storage, succeeds) in [(2, 64, true), (1, 64, false), (2, 63, false)] {
        let meter = control(work, storage);
        let answer = index.at(&meter, 0, PositionColumns::Scalar);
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
    assert_eq!(
        index.at(&invalid, 1, PositionColumns::Scalar).unwrap(),
        None
    );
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
        index.at(&cancelled, 0, PositionColumns::Utf16),
        Err(CompilerError::Cancelled)
    );
    assert!(matches!(
        SourceIndex::new(&cancelled, "a"),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    let fresh = control(2, 64);
    assert_eq!(
        index.at(&fresh, 0, PositionColumns::Scalar).unwrap(),
        Some(At { line: 0, column: 0 })
    );
    assert!(construction.cancel_handle().cancel());
    assert_eq!(index.retire(&construction), Err(CompilerError::Cancelled));
    assert_eq!(construction.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn inverse_position_answers_stop_exactly_before_unadmitted_work() {
    let construction = control(1, 64);
    let index = SourceIndex::new(&construction, "").unwrap();

    let exact = control(1, 0);
    assert_eq!(
        index.offset(&exact, 0, 0, PositionColumns::Utf16).unwrap(),
        Some(0)
    );
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let refused = control(0, 0);
    let error = index
        .offset(&refused, 0, 0, PositionColumns::Utf16)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.poll(), Err(error.clone()));
    assert_eq!(refused.try_publish(), Err(error));
    assert_eq!(refused.usage(), CompilerUsage::default());

    let cancelled = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        index.offset(&cancelled, 0, 0, PositionColumns::Scalar),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert!(construction.cancel_handle().cancel());
    assert_eq!(index.retire(&construction), Err(CompilerError::Cancelled));
    assert_eq!(construction.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn interval_indices_match_exhaustive_inclusive_smallest_and_later_ties() {
    let control = control(1_000_000, 1_000_000);
    let mut spans = vec![
        Span::new(0, 1000),
        Span::new(7, 7),
        Span::new(10, 20),
        Span::new(10, 20),
    ];
    for item in 0..200 {
        spans.push(Span::new(item * 5, item * 5 + 3));
    }
    let index = Ranges::new(&control, spans.iter().copied(), 1000).unwrap();
    for offset in 0..=1001 {
        let expected = spans
            .iter()
            .enumerate()
            .filter(|(_, span)| span.start < span.end && span.start <= offset && offset <= span.end)
            .min_by_key(|(item, span)| (span.end - span.start, std::cmp::Reverse(*item)))
            .map(|(item, _)| item as u32);
        assert_eq!(
            index.at(&control, offset).unwrap(),
            expected,
            "offset {offset}"
        );
    }
    assert_eq!(index.at(&control, 7).unwrap(), Some(5));
}

#[test]
fn persistent_index_owners_have_exact_limits_and_all_publication_stops() {
    let request = CompilerRequest::new(crate::compiler_control::CompilerProfile::default());
    let session = crate::api::Session::from_buffer_with_request(
        &request,
        "main.wzi",
        "fn main() { let n = 1 }\n",
    )
    .unwrap();
    request.try_publish().unwrap();
    let modules = &session.modules[..1];
    let owners = std::sync::Arc::strong_count(&modules[0].lowered);
    let meter = control(1_000_000, 1_000_000);
    let measured = IndexBoundary {
        control: &meter,
        calls: std::cell::Cell::new(0),
        stop: None,
    };
    let built = ProgramIndices::new(&measured, modules, &[], &session.checked).unwrap();
    let usage = meter.usage();
    drop(built);
    assert_eq!(std::sync::Arc::strong_count(&modules[0].lowered), owners);
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let meter = control(work, storage);
        assert_eq!(
            ProgramIndices::new(&meter, modules, &[], &session.checked).is_ok(),
            success
        );
        assert_eq!(std::sync::Arc::strong_count(&modules[0].lowered), owners);
    }
    for call in 1..=measured.calls.get() {
        for mode in 0..=2 {
            let meter = control(1_000_000, 1_000_000);
            let boundary = IndexBoundary {
                control: &meter,
                calls: std::cell::Cell::new(0),
                stop: Some((call, mode)),
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ProgramIndices::new(&boundary, modules, &[], &session.checked)
            }));
            if mode == 2 {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().is_err());
            }
            assert_eq!(
                std::sync::Arc::strong_count(&modules[0].lowered),
                owners,
                "at {call}, mode {mode}"
            );
        }
    }
}

#[test]
fn mutable_snapshot_equality_reads_bounded_complete_chunks() {
    let source = "x".repeat(130);
    let meter = control(261, 0);
    assert!(snapshot_text_eq(&meter, &source, &source).unwrap());
    assert_eq!(meter.usage().work, 261);
    let meter = control(260, 0);
    assert!(snapshot_text_eq(&meter, &source, &source).is_err());
    for offset in [0, 63, 64, 127, 128, 129] {
        let mut changed = source.clone().into_bytes();
        changed[offset] = b'y';
        let changed = String::from_utf8(changed).unwrap();
        let meter = control(261, 0);
        assert!(!snapshot_text_eq(&meter, &source, &changed).unwrap());
        assert_eq!(
            meter.usage().work,
            1 + 2 * ((offset / 64 + 1) * 64).min(130) as u64
        );
    }
    let meter = control(261, 0);
    let measured = IndexBoundary {
        control: &meter,
        calls: std::cell::Cell::new(0),
        stop: None,
    };
    assert!(snapshot_text_eq(&measured, &source, &source).unwrap());
    for call in 1..=measured.calls.get() {
        for mode in 0..=2 {
            let meter = control(261, 0);
            let boundary = IndexBoundary {
                control: &meter,
                calls: std::cell::Cell::new(0),
                stop: Some((call, mode)),
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                snapshot_text_eq(&boundary, &source, &source)
            }));
            if mode == 2 {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().is_err());
            }
        }
    }
}
