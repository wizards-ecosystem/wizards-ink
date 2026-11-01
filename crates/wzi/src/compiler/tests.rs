use super::*;

use wizc::compiler_control::CompilerUsage;

#[test]
fn profiles_use_defaults_and_validate_each_limit() {
    assert_eq!(parse_profile("{}").unwrap(), CompilerProfile::default());
    let defaults = serde_json::to_value(CompilerLimits::V1).unwrap();
    for (field, value) in defaults.as_object().unwrap() {
        for limit in [0, value.as_u64().unwrap()] {
            let text = serde_json::json!({ field: limit }).to_string();
            let profile = parse_profile(&text).unwrap();
            let actual = serde_json::to_value(profile.limits()).unwrap();
            assert_eq!(actual[field], limit);
            for other in defaults
                .as_object()
                .unwrap()
                .keys()
                .filter(|key| *key != field)
            {
                assert_eq!(actual[other], defaults[other]);
            }
        }
        let text = serde_json::json!({ field: value.as_u64().unwrap() + 1 }).to_string();
        assert!(
            parse_profile(&text)
                .unwrap_err()
                .contains("compiler-unsupported-limits")
        );
    }
}

#[test]
fn malformed_unknown_duplicate_and_noninteger_limits_are_refused() {
    for text in [
        "null",
        "[]",
        "true",
        "1",
        "{",
        "{} {}",
        r#"{"unknown": 1}"#,
        r#"{"work": 1, "work": 2}"#,
        r#"{"work": -1}"#,
        r#"{"work": 1.0}"#,
        r#"{"work": "1"}"#,
        r#"{"work": null}"#,
        r#"{"work": 18446744073709551616}"#,
    ] {
        assert!(parse_profile(text).is_err(), "accepted {text}");
    }
}

#[test]
fn temporary_text_methods_preserve_empty_and_nonempty_owner_boundaries() {
    let empty = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(empty.copy_temporary_text("").unwrap(), "");
    assert_eq!(empty.format_temporary_text(format_args!("")).unwrap(), "");
    assert_eq!(empty.usage(), CompilerUsage::default());
    empty.try_publish().unwrap();

    let measured = CompilerRequest::new(CompilerProfile::default());
    let measured_text = measured.copy_temporary_text("x").unwrap();
    assert_eq!(measured_text, "x");
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();
    drop(measured_text);

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let exact_text = exact.copy_temporary_text("x").unwrap();
    assert_eq!(exact_text, "x");
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(exact_text);

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = one_under.copy_temporary_text("x").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));
}
