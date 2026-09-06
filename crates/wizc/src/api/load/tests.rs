use super::*;
use crate::compiler_control::CompilerLimits;

#[test]
fn refused_loader_inputs_do_not_register_files_or_start_queries() {
    for limits in [
        CompilerLimits {
            source_bytes: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            operation_source_bytes: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            modules: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: 0,
            ..CompilerLimits::V1
        },
    ] {
        let request = CompilerRequest::new(limits.validate().unwrap());
        let mut inputs = DatabaseModules::new(check_role("a.wzi"));
        let error = inputs
            .analyze(&request, "a", "./a.wzi", "\n".to_string(), false)
            .err()
            .expect("input admission refused");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(inputs.files.is_empty());
        assert_eq!(inputs.db.query_counts(), QueryCounts::default());
        assert_eq!(request.try_publish(), Err(error));

        let fresh = CompilerRequest::new(CompilerProfile::default());
        let module = inputs
            .analyze(&fresh, "a", "./a.wzi", "\n".to_string(), false)
            .unwrap();
        assert_eq!(inputs.files.len(), 1);
        assert_eq!(module.name, "a");
        assert_eq!(module.path, "./a.wzi");
        assert_eq!(module.source, "\n");
        assert!(!module.is_prelude());
        assert_eq!(
            inputs.db.query_counts(),
            QueryCounts {
                lex: 1,
                parse: 1,
                lower: 1,
                analyze: 1,
                check: 0
            }
        );
    }
}

#[test]
fn exact_loader_source_admission_allows_empty_and_one_byte_sources() {
    for source in ["", "\n"] {
        let bytes = source.len() as u64;
        let request = CompilerRequest::new(
            CompilerLimits {
                source_bytes: bytes,
                operation_source_bytes: bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut inputs = DatabaseModules::new(check_role("a.wzi"));
        let module = inputs
            .analyze(&request, "a", "a.wzi", source.to_string(), false)
            .unwrap();
        assert_eq!(module.source, source);
        assert_eq!(request.control().usage().operation_source_bytes, bytes);
        assert_eq!(request.control().usage().modules, 1);
        assert_eq!(inputs.files.len(), 1);
        request.try_publish().unwrap();
    }
}

#[test]
fn assembly_preserves_order_entry_prelude_and_bound_queries() {
    let modules = vec![
        project::analyze_source("values", "./values.wzi", String::new()).unwrap(),
        project::analyze_source("main", "./main.wzi", "fn main() {}\n".to_string()).unwrap(),
    ];
    let modules = project::with_prelude(modules).unwrap();
    let expected = modules
        .iter()
        .map(|module| {
            (
                module.name.clone(),
                module.path.clone(),
                module.is_prelude(),
            )
        })
        .collect::<Vec<_>>();
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut session = Session::from_modules_with_request(&request, modules, 1).unwrap();
    assert_eq!(session.entry, 1);
    assert_eq!(session.role, check_role("./main.wzi"));
    assert_eq!(session.modules.len(), 3);
    assert_eq!(
        session
            .modules
            .iter()
            .filter(|module| module.is_prelude())
            .count(),
        1
    );
    assert_eq!(
        session
            .modules
            .iter()
            .map(|module| (
                module.name.clone(),
                module.path.clone(),
                module.is_prelude()
            ))
            .collect::<Vec<_>>(),
        expected
    );
    assert!(session.revisions.iter().all(|revision| *revision == 0));
    let counts = session.query_counts();
    assert_eq!(
        counts,
        QueryCounts {
            lex: 3,
            parse: 3,
            lower: 3,
            analyze: 3,
            check: 1
        }
    );
    let bound = session.checked.execution_modules().expect("bound session");
    for (module, checked) in session.modules.iter().zip(bound) {
        assert_eq!(module.path, checked.path);
        assert_eq!(module.source, checked.source);
        assert!(Arc::ptr_eq(module.execution_identity(), &checked.assembly));
    }
    request.try_publish().unwrap();
    assert!(
        session
            .edit("./main.wzi", "fn main() {}\n".to_string())
            .unwrap()
    );
    assert_eq!(session.query_counts(), counts);
    assert!(session.revisions.iter().all(|revision| *revision == 0));
}
