use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

struct CancelOnDiagnostic(CompilerControl);

impl Budget for CancelOnDiagnostic {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)?;
        if usage.diagnostics != 0 {
            assert!(self.0.cancel_handle().cancel());
        }
        Ok(())
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.0.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.0.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.0.speculation()
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_no_cleanup_charge(&self, target: usize) {
        assert_eq!(self.seen.get(), target);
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
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("name-check admission {target}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct DiagnosticAppendStop {
    control: CompilerControl,
    stop: InjectedStop,
    diagnostic_admitted: Cell<bool>,
    stopped: Cell<bool>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl DiagnosticAppendStop {
    fn new(stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop,
            diagnostic_admitted: Cell::new(false),
            stopped: Cell::new(false),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_no_cleanup_charge(&self) {
        assert!(self.diagnostic_admitted.get());
        assert!(self.stopped.get());
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop
                .get()
                .expect("diagnostic append stop usage")
        );
    }
}

impl Budget for DiagnosticAppendStop {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if !self.diagnostic_admitted.get()
            || self.stopped.get()
            || usage.work != 0
            || usage.storage != 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
        {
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
            InjectedStop::Panic => panic!("diagnostic append reservation"),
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

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        if work == 4 {
            self.diagnostic_admitted.set(true);
        }
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn finish_batch(
    batch: TransferredVec<Diagnostic>,
) -> (
    crate::check::transaction::retire::Transferred<Vec<Diagnostic>>,
    u64,
) {
    let capacity = batch.logical_capacity();
    (batch.finish(), capacity)
}

fn assert_error(
    result: Result<TransferredVec<Diagnostic>, CompilerError>,
    expected: &CompilerError,
) {
    match result {
        Err(error) => assert_eq!(error, expected.clone()),
        Ok(batch) => {
            drop(batch);
            panic!("expected {expected:?}")
        }
    }
}

fn name(text: &str, start: u32) -> ast::Name {
    ast::Name {
        text: text.into(),
        span: Span::new(start, start + 1),
    }
}

fn constant(text: &str, start: u32) -> ast::Item {
    ast::Item::Const(ast::ConstDef {
        docs: String::new(),
        name: name(text, start),
        ty: None,
        value: ast::ExprId(0),
        public: false,
        span: Span::new(start, start + 1),
    })
}

fn path(text: &str, start: u32) -> ast::Pat {
    ast::Pat {
        kind: ast::PatKind::Path {
            segments: vec![name(text, start)],
            args: None,
        },
        span: Span::new(start, start + 1),
    }
}

#[test]
fn canonical_item_and_pattern_scans_have_exact_work_boundaries() {
    let mut constant_module = ast::Module::default();
    constant_module.items.push(constant("a", 0));
    let mut struct_module = ast::Module::default();
    struct_module.items.push(ast::Item::Struct(ast::StructDef {
        docs: String::new(),
        resource: false,
        opaque: false,
        name: name("T", 0),
        generics: vec![ast::GenericParam {
            resource: None,
            name: name("U", 1),
            bounds: Vec::new(),
        }],
        fields: vec![ast::Field {
            name: name("x", 2),
            ty: ast::TypeId(0),
            external: None,
        }],
        public: false,
        span: Span::new(0, 3),
    }));
    let mut binder_module = ast::Module::default();
    binder_module.pats.push(path("a", 0));
    let mut variant_module = ast::Module::default();
    variant_module.pats.push(path("A", 0));
    for (module, work) in [
        (ast::Module::default(), 2),
        (constant_module, 6),
        (struct_module, 14),
        (binder_module, 8),
        (variant_module, 4),
    ] {
        for limit in [work - 1, work, work + 1] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work: limit,
                    storage: 0,
                    diagnostics: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = check_module(&budget, &module);
            if limit < work {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            } else {
                let (diagnostics, capacity) = finish_batch(result.unwrap());
                assert!(diagnostics.as_ref().is_empty());
                assert_eq!(capacity, 0);
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        ..CompilerUsage::default()
                    }
                );
                let _ = diagnostics.finish_in(&budget, Ok(()));
            }
        }
    }
}

#[test]
fn diagnostic_quota_refusal_does_not_publish_a_partial_name_result() {
    for diagnostics in [0, 1, 2] {
        let budget = CompilerControl::new(
            CompilerLimits {
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut names = Names {
            budget: &budget,
            diagnostics: TransferredVec::new(&budget).unwrap(),
        };
        let result = names.check(&name("A", 0), NameClass::Snake, "function");
        if diagnostics == 0 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            let (diagnostics, capacity) = finish_batch(names.diagnostics);
            assert!(diagnostics.as_ref().is_empty());
            assert_eq!(capacity, 0);
            assert_eq!(budget.usage().diagnostics, 0);
            let _ = diagnostics.finish_in(&budget, Ok(()));
        } else {
            result.unwrap();
            let (actual, capacity) = finish_batch(names.diagnostics);
            assert_eq!(
                actual.as_ref().as_slice(),
                [Diagnostic::error(
                    "noncanonical-name",
                    Span::new(0, 1),
                    "`A` is not a canonical function name; use `a` (snake_case)",
                )]
            );
            assert_eq!(capacity, 4);
            assert_eq!(budget.usage().diagnostics, 1);
            let _ = actual.finish_in(&budget, Ok(()));
        }
    }
}

#[test]
fn canonicalized_diagnostics_own_text_slots_and_suggestion_disposal() {
    for (work, storage, succeeds) in [
        (153, 256, true),
        (154, 257, true),
        (152, 256, false),
        (153, 255, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut names = Names {
            budget: &budget,
            diagnostics: TransferredVec::new(&budget).unwrap(),
        };
        let result = names.check(&name("A", 0), NameClass::Snake, "function");
        if succeeds {
            result.unwrap();
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 153,
                    storage: 256,
                    diagnostics: 1,
                    ..CompilerUsage::default()
                }
            );
            let (diagnostics, capacity) = finish_batch(names.diagnostics);
            assert_eq!(diagnostics.as_ref().len(), 1);
            assert_eq!(capacity, 4);
            let _ = diagnostics.finish_in(&budget, Ok(()));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            let (diagnostics, capacity) = finish_batch(names.diagnostics);
            assert!(diagnostics.as_ref().is_empty());
            assert_eq!(capacity, 0);
            let _ = diagnostics.finish_in(&budget, Ok(()));
        }
    }
}

#[test]
fn declarations_import_classification_and_binding_patterns_keep_diagnostic_order() {
    let mut module = ast::Module::default();
    module.items.push(ast::Item::Import(ast::Import {
        path: vec![name("BadPath", 0), name("Thing", 1)],
        binding: Some(name("alias", 2)),
        span: Span::new(0, 3),
    }));
    module.items.push(ast::Item::Import(ast::Import {
        path: vec![name("snake_mod", 3)],
        binding: Some(name("Alias", 4)),
        span: Span::new(3, 5),
    }));
    module.types.push(ast::TypeRef {
        kind: ast::TypeRefKind::Path {
            segments: vec![name("bad_bound", 7)],
            args: Vec::new(),
        },
        span: Span::new(7, 7),
    });
    module.items.push(ast::Item::Struct(ast::StructDef {
        docs: String::new(),
        resource: false,
        opaque: false,
        name: name("bad_type", 5),
        generics: vec![ast::GenericParam {
            resource: None,
            name: name("bad_t", 6),
            bounds: vec![ast::TypeId(0)],
        }],
        fields: vec![ast::Field {
            name: name("BadField", 8),
            ty: ast::TypeId(0),
            external: None,
        }],
        public: false,
        span: Span::new(5, 9),
    }));
    module.items.push(ast::Item::Enum(ast::EnumDef {
        docs: String::new(),
        opaque: false,
        name: name("bad_enum", 9),
        generics: Vec::new(),
        variants: vec![ast::Variant {
            name: name("bad_case", 10),
            payload: Vec::new(),
            labels: Vec::new(),
            externals: Vec::new(),
        }],
        public: false,
        span: Span::new(9, 11),
    }));
    module.items.push(ast::Item::Fn(ast::FnDef {
        site: ast::ItemId::Item(0),
        docs: String::new(),
        name: name("BadFn", 11),
        generics: Vec::new(),
        params: Vec::new(),
        return_type: None,
        uses: None,
        signature_end: 12,
        body: ast::ExprId(0),
        public: false,
        span: Span::new(11, 12),
        conformance: None,
    }));
    module.items.push(constant("BadConst", 12));
    module.items.push(ast::Item::Effect(ast::EffectDef {
        path: vec![name("BadEffect", 13)],
        public: false,
        span: Span::new(13, 14),
    }));
    module.pats.extend([
        path("BadBinding", 14),
        path("__a", 15),
        path("\u{00c9}clair", 16),
    ]);
    let budget = CompilerControl::new(CompilerProfile::default());
    let (diagnostics, capacity) = finish_batch(check_module(&budget, &module).unwrap());
    let expected = [
        (
            0,
            "`BadPath` is not a canonical module path name; use `bad_path` (snake_case)",
        ),
        (
            2,
            "`alias` is not a canonical import binding name; use `Alias` (UpperCamel)",
        ),
        (
            4,
            "`Alias` is not a canonical import binding name; use `alias` (snake_case)",
        ),
        (
            5,
            "`bad_type` is not a canonical type name; use `BadType` (UpperCamel)",
        ),
        (
            6,
            "`bad_t` is not a canonical generic parameter name; use `BadT` (UpperCamel)",
        ),
        (
            8,
            "`BadField` is not a canonical field name; use `bad_field` (snake_case)",
        ),
        (
            9,
            "`bad_enum` is not a canonical type name; use `BadEnum` (UpperCamel)",
        ),
        (
            10,
            "`bad_case` is not a canonical enum variant name; use `BadCase` (UpperCamel)",
        ),
        (
            11,
            "`BadFn` is not a canonical function name; use `bad_fn` (snake_case)",
        ),
        (
            12,
            "`BadConst` is not a canonical module value name; use `bad_const` (snake_case)",
        ),
        (
            13,
            "`BadEffect` is not a canonical effect name; use `bad_effect` (snake_case)",
        ),
        (
            15,
            "`__a` is not a canonical binding name; use `_a` (snake_case with at most one leading underscore)",
        ),
        (
            16,
            "`\u{00c9}clair` is not a canonical binding name (snake_case with at most one leading underscore)",
        ),
    ];
    assert_eq!(diagnostics.as_ref().len(), expected.len());
    for (diagnostic, (start, message)) in diagnostics.as_ref().iter().zip(expected) {
        assert_eq!(
            *diagnostic,
            Diagnostic::error("noncanonical-name", Span::new(start, start + 1), message)
        );
    }
    assert_eq!(budget.usage().diagnostics, 13);
    assert_eq!(capacity, 16);
    diagnostics.finish_in(&budget, Ok(())).unwrap();
}

// A conformance declares only its parameters: its target is declared elsewhere.
#[test]
fn interface_and_conformance_names_are_checked_where_they_are_declared() {
    let mut module = ast::Module::default();
    module.items.push(ast::Item::Interface(ast::InterfaceDef {
        docs: String::new(),
        name: name("describe", 0),
        generics: vec![ast::GenericParam {
            resource: None,
            name: name("item", 1),
            bounds: Vec::new(),
        }],
        requirements: vec![ast::Requirement {
            docs: String::new(),
            name: name("Describe", 2),
            generics: Vec::new(),
            params: Vec::new(),
            return_type: None,
            uses: None,
            span: Span::new(2, 3),
        }],
        public: false,
        span: Span::new(0, 3),
    }));
    module.items.push(ast::Item::Conform(ast::ConformDef {
        target: vec![name("point", 4)],
        generics: vec![ast::GenericParam {
            resource: None,
            name: name("t", 5),
            bounds: Vec::new(),
        }],
        interface: ast::TypeId(0),
        span: Span::new(4, 6),
    }));
    let budget = CompilerControl::new(CompilerProfile::default());
    let (diagnostics, _) = finish_batch(check_module(&budget, &module).unwrap());
    let expected = [
        (
            0,
            "`describe` is not a canonical interface name; use `Describe` (UpperCamel)",
        ),
        (
            1,
            "`item` is not a canonical generic parameter name; use `Item` (UpperCamel)",
        ),
        (
            2,
            "`Describe` is not a canonical requirement name; use `describe` (snake_case)",
        ),
        (
            5,
            "`t` is not a canonical generic parameter name; use `T` (UpperCamel)",
        ),
    ];
    assert_eq!(diagnostics.as_ref().len(), expected.len());
    for (diagnostic, (start, message)) in diagnostics.as_ref().iter().zip(expected) {
        assert_eq!(
            *diagnostic,
            Diagnostic::error("noncanonical-name", Span::new(start, start + 1), message)
        );
    }
    diagnostics.finish_in(&budget, Ok(())).unwrap();
}

#[test]
fn cancellation_is_typed_at_entry_and_during_diagnostic_preparation() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_error(
        check_module(&budget, &ast::Module::default()),
        &CompilerError::Cancelled,
    );
    assert_eq!(budget.usage(), CompilerUsage::default());

    let budget = CancelOnDiagnostic(CompilerControl::new(CompilerProfile::default()));
    let mut names = Names {
        budget: &budget,
        diagnostics: TransferredVec::new(&budget).unwrap(),
    };
    assert_eq!(
        names.check(&name("A", 0), NameClass::Snake, "function"),
        Err(CompilerError::Cancelled)
    );
    let (diagnostics, capacity) = finish_batch(names.diagnostics);
    assert!(diagnostics.as_ref().is_empty());
    assert_eq!(capacity, 0);
    assert_eq!(budget.0.usage().diagnostics, 1);
    let _ = diagnostics.finish_in(&budget, Ok(()));
}

#[test]
fn module_name_outputs_admit_each_owner_before_every_abnormal_exit() {
    const ADMISSIONS: [u64; 3] = [1, 1, 4];
    let mut module = ast::Module::default();
    module.items.push(constant("A", 0));
    let success = AdmissionBudget::new(None);
    let (diagnostics, capacity) = finish_batch(check_module(&success, &module).unwrap());
    assert_eq!(diagnostics.as_ref().len(), 1);
    assert_eq!(capacity, 4);
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);
    diagnostics.finish_in(&success, Ok(())).unwrap();

    for target in 1..=ADMISSIONS.len() {
        for stop in [InjectedStop::Error, InjectedStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = check_module(&budget, &module);
            match stop {
                InjectedStop::Error => assert_error(result, &CompilerError::Invalidated),
                InjectedStop::Cancel => assert_error(result, &CompilerError::Cancelled),
                InjectedStop::Panic => unreachable!(),
            }
            budget.assert_no_cleanup_charge(target);
            assert_eq!(module.items.len(), 1);
        }

        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| check_module(&budget, &module)));
        assert!(result.is_err());
        budget.assert_no_cleanup_charge(target);
        assert_eq!(module.items.len(), 1);
    }
}

#[test]
fn populated_diagnostic_append_stops_need_no_post_hoc_cleanup_work() {
    let mut module = ast::Module::default();
    module.items.push(constant("A", 0));
    for stop in [InjectedStop::Error, InjectedStop::Cancel] {
        let budget = DiagnosticAppendStop::new(stop);
        let result = check_module(&budget, &module);
        match stop {
            InjectedStop::Error => assert_error(result, &CompilerError::Invalidated),
            InjectedStop::Cancel => assert_error(result, &CompilerError::Cancelled),
            InjectedStop::Panic => unreachable!(),
        }
        budget.assert_no_cleanup_charge();
    }

    let budget = DiagnosticAppendStop::new(InjectedStop::Panic);
    let result = catch_unwind(AssertUnwindSafe(|| check_module(&budget, &module)));
    assert!(result.is_err());
    budget.assert_no_cleanup_charge();
}

#[test]
fn a_redundant_alias_has_one_exact_removal_and_a_rename_has_none() {
    for (source, fixed) in [
        ("import std.fs as fs\n", "import std.fs\n"),
        ("import std.fs as fs", "import std.fs"),
        (
            "import std.fs as fs  // keep\r\n",
            "import std.fs  // keep\r\n",
        ),
        (
            "import lexer.TokenKind as TokenKind\r\n",
            "import lexer.TokenKind\r\n",
        ),
    ] {
        let lowered = crate::lower::lower(source).unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let (diagnostics, _) = finish_batch(check_module(&budget, &lowered.module).unwrap());
        let found = diagnostics.as_ref();
        assert_eq!(found.len(), 1, "{source:?}");
        assert_eq!(found[0].code, "redundant-import-alias");
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(found[0].fixits.len(), 1);
        assert_eq!(
            found[0].fixits[0].applicability,
            Applicability::MachineApplicable
        );
        assert_eq!(
            crate::diagnostics::apply(source, &found[0].fixits[0].edits)
                .unwrap()
                .as_deref(),
            Some(fixed),
            "{source:?}"
        );
        let _ = diagnostics.finish_in(&budget, Ok(()));
    }
    for source in [
        "import compiler.diagnostics as diag\n",
        "import std.fs as files\n",
        "import std.fs\n",
    ] {
        let lowered = crate::lower::lower(source).unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let (diagnostics, _) = finish_batch(check_module(&budget, &lowered.module).unwrap());
        assert!(diagnostics.as_ref().is_empty(), "{source:?}");
        let _ = diagnostics.finish_in(&budget, Ok(()));
    }
}
