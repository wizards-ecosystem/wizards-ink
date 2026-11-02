use super::*;

use std::cell::Cell;
use std::fmt::Write as _;
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{
    ACCOUNTING_VERSION, CompilerLimits, CompilerRequest, CompilerUsage, LimitField,
};

fn control(limits: CompilerLimits) -> CompilerControl {
    CompilerControl::new(limits.validate().unwrap())
}

fn budget(limits: CompilerLimits, field: LimitField) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits,
        field,
    }
}

#[test]
fn null_has_a_hand_enumerated_complete_bill() {
    let expected = CompilerUsage {
        work: 8,
        storage: 100,
        answer_bytes: 4,
        ..CompilerUsage::default()
    };
    for (work, storage, answer_bytes) in [(8, 100, 4), (9, 101, 5)] {
        let operation = control(CompilerLimits {
            work,
            storage,
            answer_bytes,
            ..CompilerLimits::V1
        });
        assert_eq!(prepare(&operation, &Value::Null), Ok("null".to_owned()));
        assert_eq!(operation.usage(), expected);
    }
    for (limits, field) in [
        (
            CompilerLimits {
                work: 7,
                ..CompilerLimits::V1
            },
            LimitField::Work,
        ),
        (
            CompilerLimits {
                storage: 99,
                ..CompilerLimits::V1
            },
            LimitField::Storage,
        ),
        (
            CompilerLimits {
                answer_bytes: 3,
                ..CompilerLimits::V1
            },
            LimitField::AnswerBytes,
        ),
    ] {
        let operation = control(limits);
        assert_eq!(
            prepare(&operation, &Value::Null),
            Err(budget(limits, field))
        );
        assert_eq!(operation.stop_reason(), Some(budget(limits, field)));
    }
}

#[test]
fn exact_answer_boundaries_count_utf8_and_escaped_bytes() {
    let value = serde_json::json!([null, true, {"z": [-7, 2.5], "a": "é\n"}]);
    let expected = "[null,true,{\"a\":\"é\\n\",\"z\":[-7,2.5]}]";
    let bytes = expected.len() as u64;
    for answer_bytes in [bytes - 1, bytes, bytes + 1] {
        let limits = CompilerLimits {
            answer_bytes,
            ..CompilerLimits::V1
        };
        let operation = control(limits);
        let result = prepare(&operation, &value);
        if answer_bytes < bytes {
            assert_eq!(result, Err(budget(limits, LimitField::AnswerBytes)));
        } else {
            assert_eq!(result, Ok(expected.to_owned()));
            assert_eq!(operation.usage().answer_bytes, bytes);
        }
    }
    let operation = control(CompilerLimits::V1);
    assert_eq!(
        prepare(&operation, &Value::String("é\n".into())),
        Ok("\"é\\n\"".into())
    );
    assert_eq!(
        operation.usage(),
        CompilerUsage {
            work: 17,
            storage: 104,
            answer_bytes: 6,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn compact_spellings_preserve_every_escape_and_number_kind() {
    let mut text: String = (0_u8..32).map(char::from).collect();
    text.push_str("\"\\/é💡\u{007f}\u{2028}\u{2029}");
    let value = Value::String(text);
    let expected = concat!(
        "\"\\u0000\\u0001\\u0002\\u0003\\u0004\\u0005\\u0006\\u0007",
        "\\b\\t\\n\\u000b\\f\\r\\u000e\\u000f",
        "\\u0010\\u0011\\u0012\\u0013\\u0014\\u0015\\u0016\\u0017",
        "\\u0018\\u0019\\u001a\\u001b\\u001c\\u001d\\u001e\\u001f",
        "\\\"\\\\/é💡\u{007f}\u{2028}\u{2029}\""
    );
    assert_eq!(
        prepare(&control(CompilerLimits::V1), &value),
        Ok(expected.into())
    );
    assert_eq!(serde_json::to_string(&value).unwrap(), expected);
    for (value, expected) in [
        (Value::Number(i64::MIN.into()), "-9223372036854775808"),
        (Value::Number(u64::MAX.into()), "18446744073709551615"),
        (serde_json::json!(-0.0), "-0.0"),
        (serde_json::json!(3.0), "3.0"),
        (serde_json::json!(2.5), "2.5"),
        (serde_json::json!([]), "[]"),
        (serde_json::json!({}), "{}"),
        (serde_json::json!(false), "false"),
    ] {
        assert_eq!(
            prepare(&control(CompilerLimits::V1), &value),
            Ok(expected.into())
        );
        assert_eq!(serde_json::to_string(&value).unwrap(), expected);
    }
}

#[test]
fn answer_bytes_accumulate_across_complete_preparations() {
    let limits = CompilerLimits {
        answer_bytes: 8,
        ..CompilerLimits::V1
    };
    let operation = control(limits);
    assert_eq!(prepare(&operation, &Value::Null), Ok("null".into()));
    assert_eq!(prepare(&operation, &Value::Bool(true)), Ok("true".into()));
    assert_eq!(operation.usage().answer_bytes, 8);
    assert_eq!(
        prepare(&operation, &Value::Bool(false)),
        Err(budget(limits, LimitField::AnswerBytes))
    );
    assert_eq!(operation.usage().answer_bytes, 8);
}

#[test]
fn stopped_answers_return_no_partial_success_or_new_bill() {
    let operation = control(CompilerLimits::V1);
    assert!(operation.cancel_handle().cancel());
    assert_eq!(
        prepare(&operation, &serde_json::json!({"a": [1, 2]})),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(operation.usage(), CompilerUsage::default());

    let limits = CompilerLimits {
        answer_bytes: 3,
        ..CompilerLimits::V1
    };
    let operation = control(limits);
    assert_eq!(
        prepare(&operation, &Value::Null),
        Err(budget(limits, LimitField::AnswerBytes))
    );
    let prior = operation.usage();
    assert_eq!(
        prepare(&operation, &Value::Bool(true)),
        Err(budget(limits, LimitField::AnswerBytes))
    );
    assert_eq!(operation.usage(), prior);
    assert_eq!(
        budget(limits, LimitField::AnswerBytes).to_string(),
        "the answer exceeds the declared `answer_bytes` limit of 3: ask for less or declare a higher limit"
    );
}

#[test]
fn text_answers_share_the_json_budget_and_preserve_sticky_refusal() {
    let limits = CompilerLimits {
        answer_bytes: 7,
        ..CompilerLimits::V1
    };
    let operation = control(limits);
    assert_eq!(prepare_text(&operation, "é\n"), Ok("é\n".into()));
    assert_eq!(prepare(&operation, &Value::Null), Ok("null".into()));
    assert_eq!(operation.usage().answer_bytes, 7);
    assert_eq!(
        prepare_text(&operation, "!"),
        Err(budget(limits, LimitField::AnswerBytes))
    );
    let prior = operation.usage();
    assert_eq!(
        prepare_text(&operation, ""),
        Err(budget(limits, LimitField::AnswerBytes))
    );
    assert_eq!(operation.usage(), prior);

    let operation = control(CompilerLimits::V1);
    operation.cancel_handle().cancel();
    assert_eq!(
        prepare_text(&operation, "hello"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(operation.usage(), CompilerUsage::default());
}

#[test]
fn an_empty_answer_fits_exact_zero_work_storage_and_bytes() {
    let limits = CompilerLimits {
        work: 0,
        storage: 0,
        answer_bytes: 0,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let answer = request.answer().unwrap();
    assert_eq!(answer.finish(), Ok(String::new()));
    assert_eq!(request.usage(), CompilerUsage::default());
    request.try_publish().unwrap();
}

#[test]
fn an_empty_answer_cannot_cross_the_publication_gate() {
    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let answer = request.answer().unwrap();
    request.try_publish().unwrap();

    assert_eq!(answer.finish(), Err(CompilerError::Invalidated));
    assert!(matches!(request.answer(), Err(CompilerError::Invalidated)));
    assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    assert_eq!(request.usage(), CompilerUsage::default());
}

#[test]
fn the_first_nonempty_answer_prepays_its_vec_shell_retirement() {
    let exact = CompilerLimits {
        work: 2,
        storage: 4,
        answer_bytes: 1,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(exact.validate().unwrap());
    let mut answer = request.answer().unwrap();
    answer.push_str("x").unwrap();
    assert_eq!(answer.finish(), Ok("x".into()));
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 2,
            storage: 4,
            answer_bytes: 1,
            ..CompilerUsage::default()
        }
    );

    let one_under = CompilerLimits { work: 1, ..exact };
    let request = CompilerRequest::new(one_under.validate().unwrap());
    let mut answer = request.answer().unwrap();
    assert_eq!(
        answer.push_str("x"),
        Err(budget(one_under, LimitField::Work))
    );
    assert!(answer.output.is_empty());
    assert_eq!(answer.output.capacity(), 0);
    assert_eq!(request.usage(), CompilerUsage::default());
}

#[test]
fn compact_pending_prepays_its_shell_and_each_step_retirement() {
    let values = [Value::Null, Value::Null];
    let exact = CompilerLimits {
        work: 3,
        storage: 160,
        answer_bytes: 0,
        ..CompilerLimits::V1
    };
    let operation = control(exact);
    let mut answer = CompactAnswer {
        output: CompilerAnswer::new(&operation).unwrap(),
        pending: Vec::new(),
        pending_capacity: 0,
    };
    answer.push(Step::Value(&values[0])).unwrap();
    answer.push(Step::Value(&values[1])).unwrap();
    assert_eq!(answer.pending.len(), 2);
    assert_eq!(
        operation.usage(),
        CompilerUsage {
            work: 3,
            storage: 160,
            ..CompilerUsage::default()
        }
    );

    let one_under = CompilerLimits { work: 2, ..exact };
    let operation = control(one_under);
    let mut answer = CompactAnswer {
        output: CompilerAnswer::new(&operation).unwrap(),
        pending: Vec::new(),
        pending_capacity: 0,
    };
    answer.push(Step::Value(&values[0])).unwrap();
    assert_eq!(
        answer.push(Step::Value(&values[1])),
        Err(budget(one_under, LimitField::Work))
    );
    assert_eq!(answer.pending.len(), 1);
    assert_eq!(
        operation.usage(),
        CompilerUsage {
            work: 2,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn incremental_answers_have_an_exact_utf8_boundary() {
    let value = serde_json::json!({"light": "é", "numbers": [1, 2]});
    let pretty = serde_json::to_string_pretty(&value).unwrap();
    let expected = format!("answer 07:\n{pretty}\n");
    let expected_bytes = expected.len() as u64;

    for answer_bytes in [expected_bytes - 1, expected_bytes, expected_bytes + 1] {
        let limits = CompilerLimits {
            answer_bytes,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let result = (|| {
            let mut answer = request.answer()?;
            answer.push_str("answer ")?;
            answer.push_format(format_args!("{:02}:\n", 7))?;
            answer.push_json_pretty(&value)?;
            answer.push_str("\n")?;
            answer.finish()
        })();

        if answer_bytes < expected_bytes {
            assert_eq!(result, Err(budget(limits, LimitField::AnswerBytes)));
            assert_eq!(request.poll(), Err(budget(limits, LimitField::AnswerBytes)));
        } else {
            assert_eq!(result, Ok(expected.clone()));
            assert_eq!(request.usage().answer_bytes, expected_bytes);
        }
    }
}

#[test]
fn compact_json_has_an_exact_utf8_boundary() {
    let value = serde_json::json!({"light": "é\n", "numbers": [1, 2]});
    let expected = serde_json::to_string(&value).unwrap();
    let expected_bytes = expected.len() as u64;

    for answer_bytes in [expected_bytes - 1, expected_bytes, expected_bytes + 1] {
        let limits = CompilerLimits {
            answer_bytes,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let result = (|| {
            let mut answer = request.answer()?;
            answer.push_json(&value)?;
            answer.finish()
        })();
        if answer_bytes < expected_bytes {
            assert_eq!(result, Err(budget(limits, LimitField::AnswerBytes)));
            assert_eq!(request.poll(), Err(budget(limits, LimitField::AnswerBytes)));
        } else {
            assert_eq!(result, Ok(expected.clone()));
            assert_eq!(request.usage().answer_bytes, expected_bytes);
        }
    }
}

#[test]
fn compact_json_returns_its_exact_writer_refusal() {
    let limits = CompilerLimits {
        answer_bytes: 3,
        ..CompilerLimits::V1
    };
    let expected = budget(limits, LimitField::AnswerBytes);
    let request = CompilerRequest::new(limits.validate().unwrap());
    let mut answer = request.answer().unwrap();
    assert_eq!(answer.push_json(&Value::Null), Err(expected.clone()));
    assert!(answer.output.is_empty());
    assert_eq!(answer.output.capacity(), 0);
    assert_eq!(request.usage(), CompilerUsage::default());
    assert_eq!(answer.push_json(&Value::Null), Err(expected.clone()));
    assert_eq!(answer.finish(), Err(expected));
}

#[test]
fn a_refused_incremental_chunk_allocates_and_charges_nothing() {
    for (limits, field) in [
        (
            CompilerLimits {
                answer_bytes: 0,
                ..CompilerLimits::V1
            },
            LimitField::AnswerBytes,
        ),
        (
            CompilerLimits {
                work: 2,
                ..CompilerLimits::V1
            },
            LimitField::Work,
        ),
        (
            CompilerLimits {
                storage: 0,
                ..CompilerLimits::V1
            },
            LimitField::Storage,
        ),
    ] {
        let request = CompilerRequest::new(limits.validate().unwrap());
        let mut answer = request.answer().unwrap();
        let error = answer.push_str("é").unwrap_err();
        assert_eq!(error, budget(limits, field));
        assert!(answer.output.is_empty());
        assert_eq!(answer.output.capacity(), 0);
        assert_eq!(request.usage(), CompilerUsage::default());
        assert_eq!(
            answer.push_format(format_args!("later")),
            Err(error.clone())
        );
        assert_eq!(answer.finish(), Err(error));
        assert_eq!(request.usage(), CompilerUsage::default());
    }
}

#[test]
fn pretty_json_refuses_before_visiting_an_unadmitted_report() {
    struct Counted<'cell>(&'cell Cell<u32>);

    impl serde::Serialize for Counted<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;

            let mut sequence = serializer.serialize_seq(Some(3))?;
            for value in [1, 2, 3] {
                self.0.set(self.0.get() + 1);
                sequence.serialize_element(&value)?;
            }
            sequence.end()
        }
    }

    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let visited = Cell::new(0);
    let mut answer = request.answer().unwrap();
    assert_eq!(
        answer.push_json_pretty(&Counted(&visited)),
        Err(budget(limits, LimitField::AnswerBytes))
    );
    assert_eq!(visited.get(), 0);
    assert_eq!(answer.output.capacity(), 0);
    assert_eq!(request.usage(), CompilerUsage::default());
}

#[test]
fn pretty_json_returns_the_sticky_error_that_refused_its_writer() {
    struct CancelDuring {
        handle: super::super::CancellationHandle,
    }

    impl serde::Serialize for CancelDuring {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;

            let mut sequence = serializer.serialize_seq(Some(2))?;
            sequence.serialize_element("first")?;
            assert!(self.handle.cancel());
            sequence.serialize_element("second")?;
            panic!("serialization continued after its writer was refused")
        }
    }

    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let value = CancelDuring {
        handle: request.cancel_handle(),
    };
    let mut answer = request.answer().unwrap();
    assert_eq!(
        answer.push_json_pretty(&value),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(answer.finish(), Err(CompilerError::Cancelled));
}

#[test]
fn the_json_writer_accepts_a_utf8_scalar_split_across_writes() {
    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let mut answer = request.answer().unwrap();
    {
        let mut writer = JsonWriter {
            answer: &mut answer,
            error: None,
        };
        writer.write_all(&[0xc3]).unwrap();
        writer.write_all(&[0xa9]).unwrap();
    }
    assert_eq!(answer.finish(), Ok("é".into()));
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 3,
            storage: 4,
            answer_bytes: 2,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn push_with_accepts_a_sized_fmt_writer_for_streaming_renderers() {
    fn render_into(output: &mut impl fmt::Write) -> fmt::Result {
        output.write_str("error")?;
        write!(output, " {}", 7)
    }

    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let mut answer = request.answer().unwrap();
    answer.push_with(render_into).unwrap();
    assert_eq!(answer.finish(), Ok("error 7".into()));
    assert_eq!(request.usage().answer_bytes, 7);
}

#[test]
fn nested_writers_cannot_swallow_the_first_refusal() {
    let limits = CompilerLimits {
        answer_bytes: 1,
        ..CompilerLimits::V1
    };
    let expected = budget(limits, LimitField::AnswerBytes);
    let request = CompilerRequest::new(limits.validate().unwrap());
    let mut answer = request.answer().unwrap();
    let result = answer.push_with(|outer| {
        outer.write_str("a")?;
        assert!(outer.write_str("b").is_err());
        assert_eq!(outer.push_with(|_| Ok(())), Err(expected.clone()));
        Ok(())
    });
    assert_eq!(result, Err(expected.clone()));
    assert_eq!(answer.finish(), Err(expected));
    assert_eq!(request.usage().answer_bytes, 1);
}

#[test]
fn native_formatter_failure_stops_the_public_answer() {
    struct Refuses;

    impl fmt::Display for Refuses {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            Err(fmt::Error)
        }
    }

    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let mut answer = request.answer().unwrap();
    assert_eq!(
        answer.push_format(format_args!("{Refuses}")),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(answer.finish(), Err(CompilerError::Invalidated));
    assert_eq!(request.usage(), CompilerUsage::default());
}

#[test]
fn native_serializer_failure_stops_the_public_answer() {
    struct RefusesAfterWriting;

    impl serde::Serialize for RefusesAfterWriting {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bool(true)?;
            Err(<S::Error as serde::ser::Error>::custom("refused"))
        }
    }

    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let mut answer = request.answer().unwrap();
    assert_eq!(
        answer.push_json(&RefusesAfterWriting),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(answer.finish(), Err(CompilerError::Invalidated));
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 5,
            storage: 4,
            answer_bytes: 4,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn panicking_renderer_invalidates_a_partial_public_answer() {
    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let mut answer = request.answer().unwrap();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = answer.push_with(|output| {
            output.write_str("x")?;
            panic!("renderer panicked after writing")
        });
    }));

    assert!(result.is_err());
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 2,
            storage: 4,
            answer_bytes: 1,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(answer.finish(), Err(CompilerError::Invalidated));
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn panicking_serializer_invalidates_a_partial_public_answer() {
    struct PanicsAfterWriting;

    impl serde::Serialize for PanicsAfterWriting {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bool(true)?;
            panic!("serializer panicked after writing")
        }
    }

    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let mut answer = request.answer().unwrap();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = answer.push_json(&PanicsAfterWriting);
    }));

    assert!(result.is_err());
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 5,
            storage: 4,
            answer_bytes: 4,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(answer.finish(), Err(CompilerError::Invalidated));
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn cancellation_after_serialization_keeps_the_prepaid_output_retirement() {
    struct CancelAfterWriting {
        handle: super::super::CancellationHandle,
    }

    impl serde::Serialize for CancelAfterWriting {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let result = serializer.serialize_bool(true)?;
            assert!(self.handle.cancel());
            Ok(result)
        }
    }

    let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let value = CancelAfterWriting {
        handle: request.cancel_handle(),
    };
    let mut answer = request.answer().unwrap();
    assert_eq!(answer.push_json(&value), Err(CompilerError::Cancelled));
    assert_eq!(answer.finish(), Err(CompilerError::Cancelled));
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 5,
            storage: 4,
            answer_bytes: 4,
            ..CompilerUsage::default()
        }
    );
}
