use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

fn budget(work: u64, storage: u64) -> CompilerControl {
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
fn canonical_predicates_have_exact_read_limits_without_allocations() {
    for (name, class, expected, work) in [
        ("", NameClass::Snake, false, 1),
        ("a", NameClass::Snake, true, 2),
        ("_a", NameClass::Binder, true, 3),
        ("_", NameClass::Binder, false, 2),
        ("Ab", NameClass::UpperCamel, true, 3),
        ("AB", NameClass::UpperCamel, false, 3),
        ("é", NameClass::Snake, false, 2),
    ] {
        assert_eq!(is_canonical(name, class), expected);
        for allowance in [work, work + 1] {
            let meter = budget(allowance, 0);
            assert_eq!(is_canonical_in(&meter, name, class), Ok(expected));
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work,
                    ..CompilerUsage::default()
                }
            );
        }
        let meter = budget(work - 1, 0);
        let error = is_canonical_in(&meter, name, class).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(is_canonical_in(&meter, name, class), Err(error.clone()));
        assert_eq!(meter.try_publish(), Err(error));
    }
}

#[test]
fn rendering_limits_include_keyword_refusal_and_discarded_output() {
    for (name, class, expected, work, storage) in [
        ("", NameClass::Snake, None, 3, 0),
        ("_", NameClass::Snake, None, 5, 0),
        ("A", NameClass::Snake, Some("a"), 11, 4),
        ("A", NameClass::UpperCamel, Some("A"), 11, 4),
        ("_A", NameClass::Binder, Some("_a"), 15, 4),
        ("For", NameClass::Snake, None, 30, 4),
    ] {
        assert_eq!(canonicalize(name, class).as_deref(), expected);
        for extra in [0, 1] {
            let meter = budget(work + extra, storage + extra);
            assert_eq!(
                canonicalize_in(&meter, name, class).unwrap().as_deref(),
                expected
            );
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work,
                    storage,
                    ..CompilerUsage::default()
                }
            );
        }
        for (work_limit, storage_limit) in [(work - 1, storage), (work, storage.saturating_sub(1))]
        {
            if storage == 0 && work_limit == work {
                continue;
            }
            let meter = budget(work_limit, storage_limit);
            let error = canonicalize_in(&meter, name, class).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            let stopped = meter.usage();
            assert_eq!(canonicalize_in(&meter, name, class), Err(error.clone()));
            assert_eq!(meter.usage(), stopped);
            assert_eq!(meter.try_publish(), Err(error));
        }
    }
}

#[test]
fn one_renderer_preserves_acronyms_digits_binders_and_reserved_names() {
    for (name, class, expected) in [
        ("foo_2_3Bar", NameClass::Snake, None),
        ("foo_2_3Bar", NameClass::UpperCamel, Some("Foo23bar")),
        ("XML_2_Reader", NameClass::Snake, Some("xml2_reader")),
        ("XML_2_Reader", NameClass::UpperCamel, Some("Xml2Reader")),
        ("__Name", NameClass::Binder, Some("_name")),
        ("2foo", NameClass::Snake, None),
        ("2foo", NameClass::UpperCamel, None),
        ("HTTPClient", NameClass::Snake, Some("http_client")),
        ("HTTPClient", NameClass::UpperCamel, Some("HttpClient")),
        ("IPv6", NameClass::Snake, Some("ipv6")),
        ("_For", NameClass::Binder, Some("_for")),
        ("For", NameClass::Snake, None),
        ("École", NameClass::UpperCamel, None),
    ] {
        let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        assert_eq!(canonicalize(name, class).as_deref(), expected, "{name}");
        assert_eq!(
            canonicalize_in(&meter, name, class).unwrap().as_deref(),
            expected,
            "{name}"
        );
    }
}

#[test]
fn cancelled_name_checks_never_enter_the_scan_or_return_partial_text() {
    let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert!(meter.cancel_handle().cancel());
    for name in ["", "A", "HTTPClient"] {
        assert_eq!(
            is_canonical_in(&meter, name, NameClass::Snake),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(
            canonicalize_in(&meter, name, NameClass::Snake),
            Err(CompilerError::Cancelled)
        );
    }
    assert_eq!(meter.usage(), CompilerUsage::default());
}
