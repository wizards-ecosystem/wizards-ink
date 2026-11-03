use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::naming::*;

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<InjectedStop>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<InjectedStop>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_no_cleanup_charge(&self) {
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("admission stop usage")
        );
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let Some(stop) = self.target else {
            return Ok(());
        };
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("canonical output admission"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct PopulatedOutputStop {
    control: CompilerControl,
    stop: InjectedStop,
    populated: Cell<bool>,
    stopped: Cell<bool>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PopulatedOutputStop {
    fn new(stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop,
            populated: Cell::new(false),
            stopped: Cell::new(false),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_no_cleanup_charge(&self) {
        assert!(self.populated.get());
        assert!(self.stopped.get());
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("populated stop usage")
        );
    }
}

impl Budget for PopulatedOutputStop {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if usage.storage != 0 {
            self.populated.set(true);
            return Ok(());
        }
        if !self.populated.get() || self.stopped.get() || usage.work == 0 {
            return Ok(());
        }
        self.stopped.set(true);
        self.usage_at_stop.set(Some(self.control.usage()));
        match self.stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("populated canonical output"),
        }
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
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
        ("", NameClass::Snake, None, 5, 0),
        ("_", NameClass::Snake, None, 7, 0),
        ("A", NameClass::Snake, Some("a"), 12, 4),
        ("A", NameClass::UpperCamel, Some("A"), 12, 4),
        ("_A", NameClass::Binder, Some("_a"), 16, 4),
        ("For", NameClass::Snake, None, 32, 4),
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

#[test]
fn canonical_output_is_admitted_before_every_exit_and_retired_on_none() {
    let success = AdmissionBudget::new(None);
    assert_eq!(
        canonicalize_in(&success, "A", NameClass::Snake).unwrap(),
        Some("a".into())
    );
    assert_eq!(success.admitted.borrow().as_slice(), &[1]);

    let discarded = AdmissionBudget::new(None);
    assert_eq!(
        canonicalize_in(&discarded, "For", NameClass::Snake),
        Ok(None)
    );
    assert_eq!(discarded.admitted.borrow().as_slice(), &[1]);

    let early_none = AdmissionBudget::new(None);
    assert_eq!(
        canonicalize_in(&early_none, "bad-name", NameClass::Snake),
        Ok(None)
    );
    assert!(early_none.admitted.borrow().is_empty());

    for stop in [InjectedStop::Error, InjectedStop::Cancel] {
        let budget = AdmissionBudget::new(Some(stop));
        let result = canonicalize_in(&budget, "A", NameClass::Snake);
        match stop {
            InjectedStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
            InjectedStop::Panic => unreachable!(),
        }
        assert_eq!(budget.admitted.borrow().as_slice(), &[1]);
        budget.assert_no_cleanup_charge();
    }

    let budget = AdmissionBudget::new(Some(InjectedStop::Panic));
    let result = catch_unwind(AssertUnwindSafe(|| {
        canonicalize_in(&budget, "A", NameClass::Snake)
    }));
    assert!(result.is_err());
    assert_eq!(budget.admitted.borrow().as_slice(), &[1]);
    budget.assert_no_cleanup_charge();
}

#[test]
fn populated_output_stops_need_no_post_hoc_cleanup_work() {
    for stop in [InjectedStop::Error, InjectedStop::Cancel] {
        let budget = PopulatedOutputStop::new(stop);
        let result = canonicalize_in(&budget, "A", NameClass::Snake);
        match stop {
            InjectedStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
            InjectedStop::Panic => unreachable!(),
        }
        budget.assert_no_cleanup_charge();
    }

    let budget = PopulatedOutputStop::new(InjectedStop::Panic);
    let result = catch_unwind(AssertUnwindSafe(|| {
        canonicalize_in(&budget, "A", NameClass::Snake)
    }));
    assert!(result.is_err());
    budget.assert_no_cleanup_charge();
}
