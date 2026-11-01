use super::*;

use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};

#[test]
fn path_roles_have_exact_request_boundaries_and_sticky_refusal() {
    let path = Path::new("./Main.wzi");
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = check_path_role_with_request(&baseline, path).unwrap();
    assert_eq!(
        expected.root.as_ref(),
        crate::project::file_key("./Main.wzi")
    );
    assert_eq!(expected.purpose, AnalysisPurpose::Check);
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(
        check_path_role_with_request(&exact, path).unwrap(),
        expected
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limits in [
        CompilerLimits {
            work: usage.work - 1,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        },
    ] {
        let request = CompilerRequest::new(limits.validate().unwrap());
        let error = check_path_role_with_request(&request, path).err().unwrap();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let stopped = request.usage();
        assert_eq!(
            check_path_role_with_request(&request, path).err(),
            Some(error.clone())
        );
        assert_eq!(request.usage(), stopped);
        assert_eq!(request.try_publish(), Err(error));
    }
}

/// Loading a program that imports a standard module analyzes its embedded
/// source under the program's request: the exact budget reproduces the
/// same bill, one unit less of work or storage refuses, and a cancelled
/// request stops before charging anything.
#[test]
fn a_standard_import_loads_under_the_request_budget() {
    let load = |request: &CompilerRequest| {
        let main = analyze_source_with_request(
            request,
            &RootDatabase::default(),
            "main",
            "main.wzi",
            "import std.json\n".to_string(),
        )?;
        with_prelude_with_request(request, &RootDatabase::default(), vec![main])
    };
    let measured = CompilerRequest::new(CompilerProfile::default());
    let loaded = load(&measured).unwrap();
    let names: Vec<&str> = loaded.iter().map(|module| module.name.as_str()).collect();
    assert_eq!(names, ["main", "<prelude>", "std.json"]);
    assert!(loaded[2].is_standard() && !loaded[2].is_prelude());
    let usage = measured.usage();
    measured.try_publish().unwrap();
    drop(loaded);

    let request_for = |work: u64, storage: u64| {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    };
    let exact = request_for(usage.work, usage.storage);
    let loaded = load(&exact).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(loaded);
    for request in [
        request_for(usage.work - 1, usage.storage),
        request_for(usage.work, usage.storage - 1),
    ] {
        let error = load(&request).err().unwrap();
        assert!(
            matches!(error, CompilerError::BudgetExceeded { .. }),
            "{error:?}"
        );
        assert_eq!(request.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(load(&cancelled).err(), Some(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn prelude_search_has_an_exact_sticky_work_boundary() {
    let user = analyze_source("main", "main.wzi", String::new()).unwrap();
    let modules = with_prelude(vec![user]).unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: 2,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(has_prelude_with_request(&exact, &modules), Ok(true));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 2,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let limited = CompilerRequest::new(
        CompilerLimits {
            work: 1,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = has_prelude_with_request(&limited, &modules).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(limited.usage().work, 1);
    assert_eq!(
        has_prelude_with_request(&limited, &modules),
        Err(error.clone())
    );
    assert_eq!(limited.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        has_prelude_with_request(&cancelled, &modules),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}
