use super::*;

use std::collections::HashSet;

use serde_json::json;

#[test]
fn query_validation_accounts_for_its_error_at_exact_limits() {
    let params = json!({});
    let validate_and_retire = |request: &CompilerRequest| {
        let error = validate_query(request, "not-a-query", &params, &[]).unwrap_err();
        let rendered = error.to_string();
        prepare_query_error(request, error, |_| Ok(()))?;
        Ok::<_, QueryError>(rendered)
    };
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = validate_and_retire(&measured).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();

    let exact_limits = wizc::compiler_control::CompilerLimits {
        work: usage.work,
        storage: usage.storage,
        ..wizc::compiler_control::CompilerLimits::V1
    };
    let exact = CompilerRequest::new(exact_limits.validate().unwrap());
    assert_eq!(validate_and_retire(&exact).unwrap(), expected);
    assert_eq!(exact.usage().work, usage.work);
    assert_eq!(exact.usage().storage, usage.storage);
    exact.try_publish().unwrap();

    for limits in [
        wizc::compiler_control::CompilerLimits {
            work: usage.work - 1,
            storage: usage.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        },
        wizc::compiler_control::CompilerLimits {
            work: usage.work,
            storage: usage.storage - 1,
            ..wizc::compiler_control::CompilerLimits::V1
        },
    ] {
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let error = validate_and_retire(&refused).unwrap_err();
        let QueryError::Compiler(error) = error else {
            panic!("a one-under request must stop with a compiler refusal")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));
    }
}

#[test]
fn the_query_table_is_the_runtime_parameter_contract() {
    let mut names = HashSet::new();
    let mut kinds = HashSet::new();
    for query in QUERIES {
        assert!(names.insert(query.name), "duplicate query `{}`", query.name);
        assert!(kinds.insert(query.kind), "duplicate query dispatcher");
        let mut params = HashSet::new();
        for (index, param) in query.params.iter().enumerate() {
            assert!(
                params.insert(param.name),
                "duplicate `{}` parameter on `{}`",
                param.name,
                query.name
            );
            if let ParamRule::ExactlyOne(group) = param.rule
                && !query.params[..index]
                    .iter()
                    .any(|earlier| earlier.rule == ParamRule::ExactlyOne(group))
            {
                assert!(
                    query
                        .params
                        .iter()
                        .filter(|member| member.rule == ParamRule::ExactlyOne(group))
                        .count()
                        > 1,
                    "exclusive group `{group}` on `{}` has no alternative",
                    query.name
                );
            }
        }
    }

    let mut service = Service::new();
    assert_eq!(
        service
            .call("diagnostics", &json!([]))
            .unwrap_err()
            .to_string(),
        "`diagnostics` parameters must be an object"
    );
    assert_eq!(
        service
            .call("diagnostics", &json!({ "surprise": true }))
            .unwrap_err()
            .to_string(),
        "`diagnostics` has no `surprise` parameter"
    );
    assert_eq!(
        service
            .call("typeAt", &json!({ "file": "x", "line": 0 }))
            .unwrap_err()
            .to_string(),
        "`typeAt` needs `column`"
    );
    assert_eq!(
        service
            .call("open", &json!({ "file": "x", "root": "y" }))
            .unwrap_err()
            .to_string(),
        "open needs exactly one of `file` or `root`"
    );
    assert_eq!(
        service.call("open", &json!({})).unwrap_err().to_string(),
        "open needs exactly one of `file` or `root`"
    );
    assert_eq!(
        service
            .call("typeAt", &json!({ "file": "x", "line": -1, "column": 0 }),)
            .unwrap_err()
            .to_string(),
        "`typeAt` parameter `line` must be a non-negative integer"
    );
    assert_eq!(
        service
            .call("format", &json!({ "file": 7 }))
            .unwrap_err()
            .to_string(),
        "`format` parameter `file` must be a string"
    );
}

#[test]
fn every_position_column_names_its_unit() {
    for query in QUERIES {
        for param in query.params {
            if param.name.to_ascii_lowercase().ends_with("column") {
                assert!(
                    param.about.contains("Unicode scalar") || param.about.contains("UTF-16"),
                    "{}.{}: {}",
                    query.name,
                    param.name,
                    param.about
                );
            }
        }
    }
}
