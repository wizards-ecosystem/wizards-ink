use super::*;

use crate::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

#[test]
fn explained_has_exact_selected_request_boundaries_and_sticky_refusal() {
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = explained_with_request(&baseline).unwrap();
    assert_eq!(explained(), Ok(expected.clone()));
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
    assert_eq!(explained_with_request(&exact).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = explained_with_request(&request).err().unwrap();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let stopped = request.usage();
        assert!(stopped.work <= work);
        assert!(stopped.storage <= storage);
        assert_eq!(explained_with_request(&request).err(), Some(error.clone()));
        assert_eq!(request.usage(), stopped);
        assert_eq!(request.try_publish(), Err(error));
    }
}

#[test]
fn explanation_lookup_has_an_exact_work_boundary_and_sticky_refusal() {
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = explain_with_request(&baseline, "not-iterable").unwrap();
    assert_eq!(explain("not-iterable"), expected);
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert_eq!(usage.storage, 0);

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(explain_with_request(&exact, "not-iterable"), Ok(expected));
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let limits = CompilerLimits {
        work: usage.work - 1,
        storage: 0,
        ..CompilerLimits::V1
    };
    let refused = CompilerRequest::new(limits.validate().unwrap());
    let error = explain_with_request(&refused, "not-iterable")
        .err()
        .unwrap();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    let stopped = refused.usage();
    assert_eq!(
        explain_with_request(&refused, "not-iterable").err(),
        Some(error.clone())
    );
    assert_eq!(refused.usage(), stopped);
    assert_eq!(refused.try_publish(), Err(error));
}
