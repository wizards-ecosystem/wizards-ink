use super::*;
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits};

fn control(limits: CompilerLimits) -> CompilerControl {
    CompilerControl::new(limits.validate().unwrap())
}

fn budget(limits: CompilerLimits) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits,
    }
}

#[test]
fn null_has_a_hand_enumerated_complete_bill() {
    let expected = CompilerUsage {
        work: 6,
        storage: 100,
        answer_bytes: 4,
        ..CompilerUsage::default()
    };
    for (work, storage, answer_bytes) in [(6, 100, 4), (7, 101, 5)] {
        let operation = control(CompilerLimits {
            work,
            storage,
            answer_bytes,
            ..CompilerLimits::V1
        });
        assert_eq!(prepare(&operation, &Value::Null), Ok("null".to_owned()));
        assert_eq!(operation.usage(), expected);
    }
    for limits in [
        CompilerLimits {
            work: 5,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: 99,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            answer_bytes: 3,
            ..CompilerLimits::V1
        },
    ] {
        let operation = control(limits);
        assert_eq!(prepare(&operation, &Value::Null), Err(budget(limits)));
        assert_eq!(operation.stop_reason(), Some(budget(limits)));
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
            assert_eq!(result, Err(budget(limits)));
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
            work: 15,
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
        Err(budget(limits))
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
    assert_eq!(prepare(&operation, &Value::Null), Err(budget(limits)));
    let prior = operation.usage();
    assert_eq!(prepare(&operation, &Value::Bool(true)), Err(budget(limits)));
    assert_eq!(operation.usage(), prior);
    assert_eq!(
        budget(limits).to_string(),
        "compiler operation exceeded its declared resource limits"
    );
}
