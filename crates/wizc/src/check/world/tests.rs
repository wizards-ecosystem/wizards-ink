use super::*;

use std::cell::{Cell, RefCell};

use crate::check::infer::TableStorage;
use crate::check::types::materialize::{Controlled, Ordinary, Producer};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
};
use crate::diagnostics::Diagnostic;

use super::materialize;
use super::overlap::overlaps;

const LATE_SIGNATURES: &str = "interface Describe {
    fn describe(value: Self) -> String
}

struct Record {
    value: Int
    value: Int
}

conform Record to Describe {
    fn describe(record: Record) -> String {
        \"record\"
    }
}
";

const LATE_CONFORMANCES: &str = "interface Describe {
    fn describe(value: Self) -> String
}

struct Point {}

conform Point to Describe {
    fn describe(point: Point) -> Int {
        0
    }
}
";

const REFUSED_BOUNDS: &str = "interface Describe {
    fn describe(value: Self) -> String
}

struct Point {}

fn show<T: Ord<Int>>(value: T) {}

conform Point to Ord {
    fn describe(point: Point) -> String {
        \"point\"
    }
}
";

pub(super) struct AdmissionBudget {
    pub(super) control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    pub(super) seen: Cell<usize>,
    pub(super) admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    pub(super) fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    pub(super) fn assert_stopped_without_cleanup_charge(&self, expected: &[u64]) {
        assert_eq!(self.seen.get(), expected.len());
        assert_eq!(self.admitted.borrow().as_slice(), expected);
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
            InjectedStop::Panic => panic!("injected retirement admission {target}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[derive(Clone, Copy)]
enum PreludeSortStop {
    Cancel,
    Error,
}

struct StopAtPreludeSort {
    control: CompilerControl,
    stop: PreludeSortStop,
}

impl Budget for StopAtPreludeSort {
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

    fn sort(&self, items: u64, key_bytes: u64) -> Result<(), CompilerError> {
        self.control.charge_sort(items, key_bytes)?;
        match self.stop {
            PreludeSortStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                Ok(())
            }
            PreludeSortStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct StopAtDiagnosticAppend {
    control: CompilerControl,
    stop: InjectedStop,
    diagnostic_seen: std::cell::Cell<bool>,
    stopped_at: std::cell::Cell<Option<CompilerUsage>>,
}

impl StopAtDiagnosticAppend {
    fn new(stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop,
            diagnostic_seen: std::cell::Cell::new(false),
            stopped_at: std::cell::Cell::new(None),
        }
    }
}

impl Budget for StopAtDiagnosticAppend {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if usage.diagnostics > 0 {
            self.diagnostic_seen.set(true);
            return Ok(());
        }
        let append_node = usage
            == (CompilerUsage {
                storage: crate::compiler_control::LOGICAL_NODE_BYTES,
                ..CompilerUsage::default()
            });
        if !self.diagnostic_seen.get() || !append_node || self.stopped_at.get().is_some() {
            return Ok(());
        }
        self.stopped_at.set(Some(self.control.usage()));
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                Ok(())
            }
            InjectedStop::Panic => panic!("diagnostic append node"),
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

#[derive(Clone, Copy, Debug)]
enum LateBoundary {
    LowerSignatures,
    OpaqueCopy,
    Overloads,
    PublicSignatures,
    ResourceCleanups,
    Conformances,
}

struct LateFixture {
    kind: LateBoundary,
    world: World,
    module: ast::Module,
    module_id: ModuleId,
    primary: StructId,
    diagnostics: Vec<Diagnostic>,
    storage: TableStorage,
}

impl LateFixture {
    fn new(kind: LateBoundary) -> Self {
        let mut module = match kind {
            LateBoundary::LowerSignatures => late_source(LATE_SIGNATURES),
            LateBoundary::Conformances => late_source(LATE_CONFORMANCES),
            _ => ast::Module::default(),
        };
        module.exprs.push(ast::Expr {
            kind: ast::ExprKind::Tuple(Vec::new()),
            span: Span::new(0, 1),
        });
        match kind {
            LateBoundary::LowerSignatures | LateBoundary::Conformances => {}
            LateBoundary::OpaqueCopy => {
                module.items.extend([
                    late_struct("Linear", 2, LateStruct::Resource, false, false),
                    late_struct("Hidden", 3, LateStruct::Plain, true, true),
                ]);
            }
            LateBoundary::Overloads => {
                for index in 0..2 {
                    module.items.push(ast::Item::Fn(ast::FnDef {
                        site: ast::ItemId::Item(index),
                        docs: String::new(),
                        name: late_name("f", 2 + index),
                        generics: Vec::new(),
                        params: Vec::new(),
                        return_type: None,
                        uses: None,
                        signature_end: 0,
                        body: ast::ExprId(0),
                        public: false,
                        span: Span::new(2 + index, 3 + index),
                        conformance: None,
                    }));
                }
            }
            LateBoundary::PublicSignatures => {
                module.items.extend([
                    late_struct("Hidden", 2, LateStruct::Plain, false, false),
                    late_struct("Visible", 3, LateStruct::Plain, false, true),
                ]);
            }
            LateBoundary::ResourceCleanups => {
                module
                    .items
                    .push(late_struct("Handle", 2, LateStruct::Resource, false, false));
            }
        }
        let mut world = World::new();
        let mut registration = Vec::new();
        let module_id = world.register_module("late", &module, &mut registration);
        assert!(registration.is_empty());
        let primary_name = match kind {
            LateBoundary::LowerSignatures => "Record",
            LateBoundary::OpaqueCopy | LateBoundary::PublicSignatures => "Hidden",
            LateBoundary::Overloads => "Range",
            LateBoundary::ResourceCleanups => "Handle",
            LateBoundary::Conformances => "Point",
        };
        let primary = if matches!(kind, LateBoundary::Overloads) {
            world.range
        } else {
            match world.module(module_id).types[primary_name] {
                TypeDef::Struct(id) => id,
                TypeDef::Enum(_) => unreachable!(),
            }
        };
        match kind {
            LateBoundary::OpaqueCopy => {
                let linear = match world.module(module_id).types["Linear"] {
                    TypeDef::Struct(id) => id,
                    TypeDef::Enum(_) => unreachable!(),
                };
                let hidden = match world.module(module_id).types["Hidden"] {
                    TypeDef::Struct(id) => id,
                    TypeDef::Enum(_) => unreachable!(),
                };
                world.structs[hidden.0 as usize]
                    .fields
                    .push(("value".into(), Ty::Struct(linear, Vec::new())));
            }
            LateBoundary::PublicSignatures => {
                let visible = match world.module(module_id).types["Visible"] {
                    TypeDef::Struct(id) => id,
                    TypeDef::Enum(_) => unreachable!(),
                };
                world.structs[visible.0 as usize]
                    .fields
                    .push(("value".into(), Ty::Struct(primary, Vec::new())));
            }
            LateBoundary::ResourceCleanups => {
                world.structs[primary.0 as usize].close = Some(FnId(u32::MAX));
            }
            LateBoundary::Conformances => {
                let budget = CompilerControl::new(CompilerProfile::default());
                let mut lowered = Vec::new();
                world
                    .lower_signatures_in(
                        &budget,
                        module_id,
                        &module,
                        &mut lowered,
                        &TableStorage::default(),
                    )
                    .unwrap();
                assert!(lowered.is_empty(), "{lowered:?}");
            }
            _ => {}
        }
        Self {
            kind,
            world,
            module,
            module_id,
            primary,
            diagnostics: vec![Diagnostic::error("prefix", Span::new(0, 1), "earlier")],
            storage: TableStorage::default(),
        }
    }

    fn run(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        match self.kind {
            LateBoundary::LowerSignatures => self
                .world
                .lower_signatures_in(
                    budget,
                    self.module_id,
                    &self.module,
                    &mut self.diagnostics,
                    &self.storage,
                )
                .map(drop),
            LateBoundary::OpaqueCopy => self.world.validate_opaque_copy_contracts_in(
                budget,
                self.module_id,
                &mut self.diagnostics,
                &self.storage,
            ),
            LateBoundary::Overloads => self.world.check_overloads_in(
                budget,
                self.module_id,
                &mut self.diagnostics,
                &self.storage,
            ),
            LateBoundary::PublicSignatures => self.world.check_public_signatures_in(
                budget,
                self.module_id,
                &mut self.diagnostics,
                &self.storage,
            ),
            LateBoundary::ResourceCleanups => self.world.resolve_resource_cleanups_in(
                budget,
                self.module_id,
                &mut self.diagnostics,
                &self.storage,
            ),
            LateBoundary::Conformances => self.world.check_conformances_in(
                budget,
                self.module_id,
                &mut self.diagnostics,
                &self.storage,
            ),
        }
    }

    fn assert_unchanged(&self) {
        assert_eq!(
            self.diagnostics
                .iter()
                .map(|value| value.code)
                .collect::<Vec<_>>(),
            ["prefix"],
            "{:?}",
            self.kind
        );
        match self.kind {
            LateBoundary::LowerSignatures => {
                assert!(self.world.struct_info(self.primary).fields.is_empty());
                let interface = self.world.interfaces.last().expect("the interface");
                assert!(interface.requirements[0].params.is_empty());
                let conformance = self.world.conformances.last().expect("the conformance");
                assert_eq!((conformance.head, conformance.interface), (None, None));
            }
            LateBoundary::ResourceCleanups => {
                assert_eq!(
                    self.world.struct_info(self.primary).close,
                    Some(FnId(u32::MAX))
                );
            }
            _ => {}
        }
    }

    fn assert_committed(&self) {
        let expected = match self.kind {
            LateBoundary::LowerSignatures => "duplicate-field",
            LateBoundary::OpaqueCopy => "opaque-copy-contract",
            LateBoundary::Overloads => "duplicate-name",
            LateBoundary::PublicSignatures => "private-in-public",
            LateBoundary::ResourceCleanups => "resource-without-close",
            LateBoundary::Conformances => "requirement-mismatch",
        };
        assert_eq!(
            self.diagnostics
                .iter()
                .map(|value| value.code)
                .collect::<Vec<_>>(),
            ["prefix", expected],
            "{:?}",
            self.kind
        );
        match self.kind {
            LateBoundary::LowerSignatures => {
                assert_eq!(self.world.struct_info(self.primary).fields.len(), 1);
                let interface = self.world.interfaces.last().expect("the interface");
                assert_eq!(interface.requirements[0].params.len(), 1);
                let conformance = self.world.conformances.last().expect("the conformance");
                assert_eq!(
                    conformance.head,
                    Some(super::conformances::Head::Struct(self.primary))
                );
                assert!(conformance.implementations[0].is_some());
            }
            LateBoundary::ResourceCleanups => {
                assert_eq!(self.world.struct_info(self.primary).close, None);
            }
            _ => {}
        }
    }
}

struct StopAtPoll {
    control: CompilerControl,
    target: usize,
    polls: std::cell::Cell<usize>,
    stop: Option<InjectedStop>,
}

impl StopAtPoll {
    fn counting() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: usize::MAX,
            polls: std::cell::Cell::new(0),
            stop: None,
        }
    }

    fn stopping(target: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            polls: std::cell::Cell::new(0),
            stop: Some(stop),
        }
    }
}

impl Budget for StopAtPoll {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.target {
            match self.stop.expect("a configured final-poll stop") {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    assert!(self.control.cancel_handle().cancel());
                }
                InjectedStop::Panic => panic!("late world final poll"),
            }
        }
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

/// Counts admissions and polls, and stops at one of them when armed, keeping the bill at the stop.
struct PassStopBudget {
    control: CompilerControl,
    target: Option<(bool, usize, InjectedStop)>,
    admissions: std::cell::Cell<usize>,
    polls: std::cell::Cell<usize>,
    usage_at_stop: std::cell::Cell<Option<CompilerUsage>>,
}

impl PassStopBudget {
    fn new(target: Option<(bool, usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: std::cell::Cell::new(0),
            polls: std::cell::Cell::new(0),
            usage_at_stop: std::cell::Cell::new(None),
        }
    }

    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((at_admission, at, stop)) = self.target else {
            return Ok(());
        };
        if at_admission != admission || at != index {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected stop in the conformance pass"),
        }
    }
}

impl Budget for PassStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        self.stop(false, poll)?;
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
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        self.stop(true, admission)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LateStruct {
    Resource,
    Plain,
}

fn published_functions<M: Producer>(
    meter: &M,
    names: &[&str],
) -> Result<Vec<(String, FunctionSet)>, M::Error> {
    let mut published = materialize::vector(meter)?;
    let mut capacity = 0;
    for name in names {
        meter.grow(&mut published, &mut capacity, 1)?;
        published.push(materialize::record(meter, || {
            let mut set = FunctionSet::new_with(meter)?;
            set.push_with(meter, || FnId(0))?;
            Ok((materialize::text(meter, name)?, set))
        })?);
    }
    Ok(published)
}

fn publication_staging_usage(names: &[&str]) -> CompilerUsage {
    let control = CompilerControl::new(CompilerProfile::default());
    let published = published_functions(&Controlled(&control), names).unwrap();
    let usage = control.usage();
    control.try_publish().unwrap();
    drop(published);
    usage
}

fn publication_usage(
    profile: CompilerProfile,
    names: &[&str],
) -> Result<CompilerUsage, CompilerError> {
    let control = CompilerControl::new(profile);
    let mut world = World::new();
    let published = published_functions(&Controlled(&control), names)?;
    world.publish_prelude_entries_with(&Controlled(&control), published)?;
    assert_eq!(world.prelude_fns.len(), names.len());
    assert!(
        names
            .iter()
            .all(|name| world.prelude_fns.contains_key(*name))
    );
    let usage = control.usage();
    control.try_publish()?;
    Ok(usage)
}

fn missing_type_module() -> ast::Module {
    let span = Span::new(3, 7);
    let mut module = ast::Module::default();
    module.types.push(ast::TypeRef {
        kind: ast::TypeRefKind::Path {
            segments: vec![ast::Name {
                text: "Missing".into(),
                span,
            }],
            args: Vec::new(),
        },
        span,
    });
    module
}

fn lower_missing_type(profile: CompilerProfile) -> Result<CompilerUsage, CompilerError> {
    let budget = CompilerControl::new(profile);
    let module = missing_type_module();
    let (ty, diagnostics) = World::new().lower_type(
        &budget,
        TypeLoweringScope {
            module_id: ModuleId(0),
            module: &module,
            generics: &[],
            bounds: &[],
        },
        ast::TypeId(0),
        &mut || Ok(Row::free()),
    )?;
    assert_eq!(ty, Ty::Error);
    assert_eq!(diagnostics.as_ref().len(), 1);
    assert_eq!(diagnostics.as_ref()[0].code, "unknown-type");
    assert_eq!(
        diagnostics.as_ref()[0].message,
        "cannot find type `Missing`"
    );
    retire::finish(&budget, ty, Ok(()))?;
    diagnostics.retire_in(&budget)?;
    let usage = budget.usage();
    budget.try_publish()?;
    Ok(usage)
}

fn late_source(source: &str) -> ast::Module {
    let lowered = crate::lower::lower(source).unwrap();
    assert!(lowered.diagnostics.is_empty(), "{:?}", lowered.diagnostics);
    lowered.module.clone()
}

fn late_name(text: &str, start: u32) -> ast::Name {
    ast::Name {
        text: text.into(),
        span: Span::new(start, start + 1),
    }
}

fn late_struct(name: &str, start: u32, kind: LateStruct, opaque: bool, public: bool) -> ast::Item {
    ast::Item::Struct(ast::StructDef {
        docs: String::new(),
        resource: kind == LateStruct::Resource,
        opaque,
        name: late_name(name, start),
        generics: Vec::new(),
        fields: Vec::new(),
        public,
        span: Span::new(start, start + 1),
    })
}

fn late_boundary_usage(
    kind: LateBoundary,
    profile: CompilerProfile,
) -> Result<CompilerUsage, CompilerError> {
    let budget = CompilerControl::new(profile);
    let mut fixture = LateFixture::new(kind);
    fixture.run(&budget)?;
    fixture.assert_committed();
    let usage = budget.usage();
    budget.try_publish()?;
    Ok(usage)
}

/// Stops `run` at each admission and poll with an error, a cancellation and a panic: each comes back as itself, with nothing charged after.
fn sweep_stops<S>(
    setup: impl Fn() -> S,
    run: impl Fn(&mut S, &PassStopBudget) -> Result<(), CompilerError>,
    committed: impl FnOnce(&S),
    unchanged: impl Fn(&S),
) {
    let counting = PassStopBudget::new(None);
    let mut state = setup();
    run(&mut state, &counting).unwrap();
    committed(&state);
    let targets = sampled_stops(counting.admissions.get())
        .map(|index| (true, index))
        .chain(sampled_stops(counting.polls.get()).map(|index| (false, index)));
    for (admission, index) in targets {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PassStopBudget::new(Some((admission, index, stop)));
            let mut state = setup();
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut state, &budget)));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Invalidated);
                }
                (InjectedStop::Cancel, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Cancelled);
                }
                (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("an unexpected outcome at {admission} {index}"),
            }
            assert_eq!(
                budget.control.usage(),
                budget.usage_at_stop.get().expect("the stop was reached"),
                "charged after a stop at {admission} {index}"
            );
            unchanged(&state);
        }
    }
}

fn checked_diagnostics(source: &str) -> Vec<Diagnostic> {
    let lowered = crate::lower::lower(source).unwrap();
    assert_eq!(lowered.diagnostics, vec![]);
    let checked = crate::check::check_program(&[("main".to_owned(), &lowered.module)], 0).unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().cloned())
        .collect()
}

fn checked_codes(source: &str) -> Vec<&'static str> {
    checked_diagnostics(source)
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn an_overload_clash_says_which_first_parameter_collides() {
    for (source, message, label) in [
        (
            "fn f(x: Int) {}\nfn f(y: Int) {}\n",
            "`f` already takes a first parameter this one could also match",
            "this one takes Int too",
        ),
        (
            "fn f() {}\nfn f() {}\n",
            "`f` is already defined, and takes no parameters",
            "this one: a name carries several functions only when a first parameter tells them apart",
        ),
    ] {
        let diagnostics = checked_diagnostics(source);
        let clash = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "duplicate-name")
            .expect("a duplicate-name diagnostic");
        assert_eq!(clash.message, message);
        assert_eq!(
            clash.fixits[0].message,
            "two functions share a name only when no single argument fits both"
        );
        assert_eq!(clash.labels[0].message, label);
    }
}

#[test]
fn a_conformance_naming_the_wrong_parameter_count_is_its_target_error() {
    for target in [
        "Point<T>",
        "Range<T>",
        "List",
        "List<T, U>",
        "Pair<T>",
        "Int<T>",
        "T<T>",
        "Int<Int>",
        "Box<Box>",
        "Pair<Pair, U>",
        "Describe<Describe>",
    ] {
        let source = format!(
            "interface Describe {{
    fn describe(value: Self) -> String
}}

struct Point {{}}

struct Box<A> {{
    value: A,
}}

struct Pair<A, B> {{
    left: A,
    right: B,
}}

conform {target} to Describe {{
    fn describe(value: Int) -> String {{
        \"\"
    }}
}}
"
        );
        assert_eq!(checked_codes(&source), ["conformance-target"], "{target}");
    }
}

#[test]
fn a_scalar_type_takes_no_type_arguments() {
    for source in [
        "fn f(x: Int<String>) {}",
        "fn f(x: Bytes<Int>) {}",
        "fn f(x: Float32<Int>) {}",
    ] {
        assert_eq!(checked_codes(source), ["type-arity"], "{source}");
    }
    assert_eq!(
        checked_codes(
            "interface Describe {
    fn describe(value: Self) -> String
}

conform Int<T> to Describe {
    fn describe(value: Int) -> String {
        \"int\"
    }
}
"
        ),
        ["conformance-target"]
    );
}

#[test]
fn prelude_publication_has_one_canonical_growth_bill() {
    let names = ["filled", "filter", "map", "slice", "sort_by_key"];
    let measured = publication_usage(CompilerProfile::default(), &names).unwrap();
    let exact = CompilerLimits {
        work: measured.work,
        storage: measured.storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap();
    let alternate = ["sort_by_key", "filter", "filled", "slice", "map"];
    assert_eq!(publication_usage(exact, &alternate), Ok(measured));
}

#[test]
fn prelude_publication_refuses_sort_before_mutation() {
    let names = ["slice", "map", "filter", "sort_by_key", "filled"];
    let staging = publication_staging_usage(&names);
    let control = CompilerControl::new(
        CompilerLimits {
            work: staging.work + 5,
            storage: staging.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut world = World::new();
    let published = published_functions(&Controlled(&control), &names).unwrap();
    let error = world
        .publish_prelude_entries_with(&Controlled(&control), published)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(world.prelude_fns.is_empty());
    assert_eq!(world.storage.prelude_fns.capacity, 0);
    assert_eq!(world.prelude_module, None);
    assert_eq!(
        control.usage(),
        CompilerUsage {
            work: staging.work + 5,
            storage: staging.storage,
            ..staging
        }
    );
    assert_eq!(control.try_publish(), Err(error));
}

#[test]
fn prelude_publication_observes_cancellation_before_mutation() {
    let names = ["slice", "map", "filter", "sort_by_key", "filled"];
    let staging = publication_staging_usage(&names);
    let meter = StopAtPreludeSort {
        control: CompilerControl::new(CompilerProfile::default()),
        stop: PreludeSortStop::Cancel,
    };
    let mut world = World::new();
    let published = published_functions(&Controlled(&meter), &names).unwrap();
    let error = world
        .publish_prelude_entries_with(&Controlled(&meter), published)
        .unwrap_err();
    assert_eq!(error, CompilerError::Cancelled);
    assert!(world.prelude_fns.is_empty());
    assert_eq!(world.storage.prelude_fns.capacity, 0);
    assert_eq!(world.prelude_module, None);
    assert_eq!(
        meter.control.usage(),
        CompilerUsage {
            work: staging.work + 221,
            storage: staging.storage,
            ..staging
        }
    );
    assert_eq!(meter.control.try_publish(), Err(error));
}

#[test]
fn prelude_publication_propagates_sort_failure_before_mutation() {
    let names = ["slice", "map", "filter", "sort_by_key", "filled"];
    let staging = publication_staging_usage(&names);
    let meter = StopAtPreludeSort {
        control: CompilerControl::new(CompilerProfile::default()),
        stop: PreludeSortStop::Error,
    };
    let mut world = World::new();
    let published = published_functions(&Controlled(&meter), &names).unwrap();
    let error = world
        .publish_prelude_entries_with(&Controlled(&meter), published)
        .unwrap_err();
    assert_eq!(error, CompilerError::Invalidated);
    assert!(world.prelude_fns.is_empty());
    assert_eq!(world.storage.prelude_fns.capacity, 0);
    assert_eq!(world.prelude_module, None);
    assert_eq!(
        meter.control.usage(),
        CompilerUsage {
            work: staging.work + 221,
            storage: staging.storage,
            ..staging
        }
    );
    assert_eq!(meter.control.try_publish(), Err(error));
}

#[test]
fn resource_shapes_use_copy_bounds_without_erasing_fixed_resources() {
    let mut world = World::new();
    world.structs[world.range.0 as usize].resource = true;
    world
        .refresh_shapes_and_trait_tables_with(&Ordinary)
        .unwrap();
    let resource = Ty::Struct(world.range, Vec::new());
    let copy = [traits::close([Trait::Copy])];
    for ty in [
        Ty::Param(0),
        Ty::List(Box::new(Ty::Param(0))),
        Ty::Enum(world.option, vec![Ty::Param(0)]),
        Ty::Tuple(vec![Ty::Param(0), Ty::Int]),
    ] {
        assert!(world.holds_resource(&ty));
        assert!(!world.holds_resource_with_bounds(&ty, &copy));
        let mixed = Ty::Tuple(vec![ty, resource.clone()]);
        assert!(world.holds_resource_with_bounds(&mixed, &copy));
    }
    assert!(world.holds_resource_with_bounds(&Ty::Param(1), &copy));
    assert!(world.holds_resource_with_bounds(&resource, &copy));
    assert!(!world.holds_resource_with_bounds(&Ty::Int, &[]));
}

#[test]
fn overlap_matches_ground_instantiation_for_small_signatures() {
    let t = || Ty::Param(0);
    let list = |ty| Ty::List(Box::new(ty));
    let signatures = vec![
        Ty::Int,
        Ty::Bool,
        t(),
        list(t()),
        list(Ty::Int),
        list(Ty::Bool),
        Ty::Tuple(vec![t(), t()]),
        Ty::Tuple(vec![t(), Ty::Int]),
        Ty::Tuple(vec![Ty::Int, t()]),
        Ty::Tuple(vec![list(t()), t()]),
        Ty::Tuple(vec![t(), list(t())]),
        Ty::Fn(vec![t()], Box::new(t()), crate::check::types::Row::free()),
        Ty::Fn(
            vec![Ty::Int],
            Box::new(Ty::Bool),
            crate::check::types::Row::free(),
        ),
        Ty::Heap(Box::new(t())),
        Ty::Heap(Box::new(Ty::Int)),
        Ty::Map(Box::new(t()), Box::new(t())),
    ];
    let seeds = [Ty::Int, Ty::Bool, list(Ty::Int), list(Ty::Bool)];
    let domain: Vec<_> = signatures
        .iter()
        .flat_map(|ty| {
            seeds
                .iter()
                .map(|arg| ty.instantiate(std::slice::from_ref(arg)))
        })
        .collect();
    let instances: Vec<Vec<Ty>> = signatures
        .iter()
        .map(|ty| {
            domain
                .iter()
                .map(|arg| ty.instantiate(std::slice::from_ref(arg)))
                .collect()
        })
        .collect();
    for (left_index, left) in signatures.iter().enumerate() {
        for (right_index, right) in signatures.iter().enumerate() {
            let expected = instances[left_index]
                .iter()
                .any(|ty| instances[right_index].contains(ty));
            assert_eq!(overlaps(left, right), expected, "{left:?} / {right:?}");
        }
    }
}

#[test]
fn multivariable_overlap_matches_independent_ground_assignments() {
    fn shape(kind: u8, mut parts: Vec<Ty>) -> Ty {
        match kind {
            0 => Ty::Tuple(parts),
            1 => {
                let return_type = parts.pop().unwrap();
                Ty::Fn(
                    parts,
                    Box::new(return_type),
                    crate::check::types::Row::free(),
                )
            }
            2 => {
                let key = parts.remove(0);
                Ty::Map(Box::new(key), Box::new(Ty::Tuple(parts)))
            }
            3 => Ty::Heap(Box::new(Ty::Tuple(parts))),
            4 => Ty::List(Box::new(Ty::Tuple(parts))),
            5 | 6 => Ty::Struct(StructId(u32::from(kind - 5)), parts),
            7 | 8 => Ty::Enum(EnumId(u32::from(kind - 7)), parts),
            _ => unreachable!("one of the enumerated constructors"),
        }
    }

    let mut signatures = Vec::new();
    for kind in 0..9 {
        for layout in 0..64 {
            let leaves: [u8; 3] = std::array::from_fn(|index| (layout >> (index * 2)) & 3);
            let parts = leaves
                .iter()
                .map(|leaf| match leaf {
                    0 | 1 => Ty::Param(u32::from(*leaf)),
                    2 => Ty::Int,
                    3 => Ty::Bool,
                    _ => unreachable!("two parameters or two ground atoms"),
                })
                .collect();
            let mut ground = 0u8;
            // Fixed constructors make these two ground atoms a complete witness domain.
            for assignment in 0..4 {
                let mut instance = 0;
                for (position, leaf) in leaves.iter().enumerate() {
                    let atom = match leaf {
                        0 | 1 => (assignment >> leaf) & 1,
                        2 => 0,
                        3 => 1,
                        _ => unreachable!("a leaf from the signature"),
                    };
                    instance |= atom << position;
                }
                ground |= 1 << instance;
            }
            signatures.push((kind, ground, shape(kind, parts)));
        }
    }

    for (left_kind, left_ground, left) in &signatures {
        for (right_kind, right_ground, right) in &signatures {
            let expected = left_kind == right_kind && left_ground & right_ground != 0;
            assert_eq!(overlaps(left, right), expected, "{left:?} / {right:?}");
        }
    }
}

#[test]
fn overload_parameters_require_finite_consistent_bindings() {
    assert!(!overlaps(
        &Ty::Tuple(vec![Ty::Param(0), Ty::List(Box::new(Ty::Param(0)))]),
        &Ty::Tuple(vec![Ty::List(Box::new(Ty::Param(0))), Ty::Param(0)]),
    ));
    assert!(overlaps(
        &Ty::Heap(Box::new(Ty::Param(0))),
        &Ty::Heap(Box::new(Ty::Int)),
    ));
    let mut left = Vec::new();
    let mut right = Vec::new();
    for index in 0..2_048 {
        left.extend([Ty::Param(index), Ty::Param(index + 1)]);
        right.extend([Ty::Param(index), Ty::Param(index)]);
    }
    left.extend([Ty::Param(0), Ty::Param(0)]);
    right.extend([Ty::Int, Ty::Str]);
    assert!(!overlaps(&Ty::Tuple(left), &Ty::Tuple(right)));
}

#[test]
fn controlled_type_lowering_has_exact_diagnostic_accounting() {
    let measured = lower_missing_type(CompilerProfile::default()).unwrap();
    assert_eq!(measured.diagnostics, 1);

    let exact = CompilerLimits {
        work: measured.work,
        storage: measured.storage,
        diagnostics: measured.diagnostics,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap();
    assert_eq!(lower_missing_type(exact), Ok(measured));

    for limits in [
        CompilerLimits {
            work: measured.work - 1,
            storage: measured.storage,
            diagnostics: measured.diagnostics,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: measured.work,
            storage: measured.storage - 1,
            diagnostics: measured.diagnostics,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: measured.work,
            storage: measured.storage,
            diagnostics: measured.diagnostics - 1,
            ..CompilerLimits::V1
        },
    ] {
        assert!(matches!(
            lower_missing_type(limits.validate().unwrap()),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn controlled_type_lowering_retires_diagnostics_on_abnormal_append_exit() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtDiagnosticAppend::new(stop);
        let module = missing_type_module();
        let run = || {
            World::new().lower_type(
                &budget,
                TypeLoweringScope {
                    module_id: ModuleId(0),
                    module: &module,
                    generics: &[],
                    bounds: &[],
                },
                ast::TypeId(0),
                &mut || Ok(Row::free()),
            )
        };
        match stop {
            InjectedStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)));
            }
            InjectedStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)));
            }
            InjectedStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
            }
        }
        let stopped_at = budget.stopped_at.get().expect("injected publication stop");
        assert_eq!(budget.control.usage(), stopped_at, "{stop:?}");
    }
}

#[test]
fn signature_walks_fit_an_ordinary_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut module = ast::Module::default();
        module.types.push(ast::TypeRef {
            kind: ast::TypeRefKind::Tuple(Vec::new()),
            span: Span::new(0, 0),
        });
        for index in 0..20_000 {
            module.types.push(ast::TypeRef {
                kind: ast::TypeRefKind::Optional(ast::TypeId(index)),
                span: Span::new(0, 0),
            });
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        let (lowered, diagnostics) = world
            .lower_type(
                &budget,
                TypeLoweringScope {
                    module_id: ModuleId(0),
                    module: &module,
                    generics: &[],
                    bounds: &[],
                },
                ast::TypeId(20_000),
                &mut || Ok(Row::free()),
            )
            .unwrap();
        assert!(diagnostics.as_ref().is_empty());
        let mut count = 0;
        let mut here = &lowered;
        while let Ty::Enum(id, args) = here {
            assert_eq!(*id, world.option);
            here = &args[0];
            count += 1;
        }
        assert_eq!(count, 20_000);
        assert!(here.is_unit());
        retire::finish(&budget, lowered, Ok(())).unwrap();
        diagnostics.retire_in(&budget).unwrap();

        let mut first = Ty::Struct(world.range, Vec::new());
        let mut second = Ty::Int;
        for _ in 0..8_192 {
            first = Ty::List(Box::new(first));
            second = Ty::List(Box::new(second));
        }
        let mut hidden = Vec::new();
        let range = &world.structs[world.range.0 as usize];
        world.private_types_in(range.module, &first, &mut hidden);
        assert_eq!(hidden.is_empty(), range.public);
        assert!(!overlaps(&first, &second));
        assert!(overlaps(&first, &first));
    })
    .join()
    .expect("signature traversal uses heap continuations");
}

#[test]
fn type_lowering_reports_a_row_after_the_types_it_follows() {
    let mut module = ast::Module::default();
    for (index, text) in ["MissingA", "MissingB", "MissingC"].into_iter().enumerate() {
        let span = Span::new(index as u32, index as u32 + 1);
        module.types.push(ast::TypeRef {
            kind: ast::TypeRefKind::Path {
                segments: vec![ast::Name {
                    text: text.into(),
                    span,
                }],
                args: Vec::new(),
            },
            span,
        });
    }
    for (params, return_type, start) in [
        (vec![ast::TypeId(0)], Some(ast::TypeId(1)), 3),
        (vec![ast::TypeId(3)], Some(ast::TypeId(2)), 4),
    ] {
        let span = Span::new(start, start + 1);
        module.types.push(ast::TypeRef {
            kind: ast::TypeRefKind::Fn {
                params,
                return_type,
                uses: Some(ast::UsesClause {
                    effects: vec![ast::EffectPath {
                        segments: vec![ast::Name {
                            text: "nothing".into(),
                            span,
                        }],
                        span,
                    }],
                    span,
                }),
            },
            span,
        });
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    let (ty, diagnostics) = World::new()
        .lower_type(
            &budget,
            TypeLoweringScope {
                module_id: ModuleId(0),
                module: &module,
                generics: &[],
                bounds: &[],
            },
            ast::TypeId(4),
            &mut || Ok(Row::free()),
        )
        .unwrap();
    assert_eq!(
        ty,
        Ty::Fn(
            vec![Ty::Fn(
                vec![Ty::Error],
                Box::new(Ty::Error),
                crate::check::types::Row::free()
            )],
            Box::new(Ty::Error),
            crate::check::types::Row::free()
        )
    );
    let found: Vec<_> = diagnostics
        .as_ref()
        .iter()
        .map(|diagnostic| (diagnostic.code, diagnostic.span.start))
        .collect();
    assert_eq!(
        found,
        [
            ("unknown-type", 0),
            ("unknown-type", 1),
            ("unknown-effect", 3),
            ("unknown-type", 2),
            ("unknown-effect", 4),
        ]
    );
    retire::finish(&budget, ty, Ok(())).unwrap();
    diagnostics.retire_in(&budget).unwrap();
}

#[test]
fn late_world_boundaries_have_exact_and_one_under_bills() {
    for kind in [
        LateBoundary::LowerSignatures,
        LateBoundary::OpaqueCopy,
        LateBoundary::Overloads,
        LateBoundary::PublicSignatures,
        LateBoundary::ResourceCleanups,
        LateBoundary::Conformances,
    ] {
        let measured = late_boundary_usage(kind, CompilerProfile::default()).unwrap();
        assert_eq!(measured.diagnostics, 1, "{kind:?}");
        let exact = CompilerLimits {
            work: measured.work,
            storage: measured.storage,
            diagnostics: measured.diagnostics,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap();
        assert_eq!(late_boundary_usage(kind, exact), Ok(measured), "{kind:?}");
        for limits in [
            CompilerLimits {
                work: measured.work - 1,
                storage: measured.storage,
                diagnostics: measured.diagnostics,
                ..CompilerLimits::V1
            },
            CompilerLimits {
                work: measured.work,
                storage: measured.storage - 1,
                diagnostics: measured.diagnostics,
                ..CompilerLimits::V1
            },
            CompilerLimits {
                work: measured.work,
                storage: measured.storage,
                diagnostics: measured.diagnostics - 1,
                ..CompilerLimits::V1
            },
        ] {
            let budget = CompilerControl::new(limits.validate().unwrap());
            let mut fixture = LateFixture::new(kind);
            assert!(matches!(
                fixture.run(&budget),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            fixture.assert_unchanged();
        }
    }
}

#[test]
fn late_world_boundaries_publish_only_after_the_final_poll() {
    for kind in [
        LateBoundary::LowerSignatures,
        LateBoundary::OpaqueCopy,
        LateBoundary::Overloads,
        LateBoundary::PublicSignatures,
        LateBoundary::ResourceCleanups,
        LateBoundary::Conformances,
    ] {
        let counting = StopAtPoll::counting();
        LateFixture::new(kind).run(&counting).unwrap();
        let final_poll = counting.polls.get();
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopAtPoll::stopping(final_poll, stop);
            let mut fixture = LateFixture::new(kind);
            let mut run = || fixture.run(&budget);
            match stop {
                InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
                InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
                InjectedStop::Panic => {
                    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
                }
            }
            fixture.assert_unchanged();
        }
    }
}

#[test]
fn the_conformance_pass_stops_cleanly_at_every_admission_and_poll() {
    sweep_stops(
        || LateFixture::new(LateBoundary::Conformances),
        |fixture, budget| fixture.run(budget),
        LateFixture::assert_committed,
        LateFixture::assert_unchanged,
    );
}

#[test]
fn lowering_refused_bounds_stops_cleanly_at_every_admission_and_poll() {
    let module = late_source(REFUSED_BOUNDS);
    let codes = |diagnostics: &Vec<Diagnostic>| {
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>()
    };
    sweep_stops(
        || {
            let mut world = World::new();
            let mut registration = Vec::new();
            let module_id = world.register_module("late", &module, &mut registration);
            assert!(registration.is_empty(), "{registration:?}");
            let diagnostics = vec![Diagnostic::error("prefix", Span::new(0, 1), "earlier")];
            (world, module_id, diagnostics)
        },
        |(world, module_id, diagnostics), budget| {
            world
                .lower_signatures_in(
                    budget,
                    *module_id,
                    &module,
                    diagnostics,
                    &TableStorage::default(),
                )
                .map(drop)
        },
        |(_, _, diagnostics)| {
            let found = codes(diagnostics);
            assert_eq!(found.len(), 3, "{found:?}");
            assert!(found.contains(&"type-arity"), "{found:?}");
            assert!(found.contains(&"not-an-interface"), "{found:?}");
        },
        |(_, _, diagnostics)| assert_eq!(codes(diagnostics), ["prefix"]),
    );
}

#[test]
fn private_signature_types_keep_first_mention_order_in_all_containers() {
    let mut world = World::new();
    world.structs[world.range.0 as usize].public = false;
    let range = &world.structs[world.range.0 as usize];
    let module = range.module;
    let range_name = range.name.clone();
    world.enums[world.option.0 as usize].module = module;
    world.enums[world.option.0 as usize].public = false;
    let option_name = world.enums[world.option.0 as usize].name.clone();
    let ty = Ty::Fn(
        vec![Ty::Task(Box::new(Ty::Struct(world.range, Vec::new())))],
        Box::new(Ty::Chan(Box::new(Ty::Enum(
            world.option,
            vec![Ty::Struct(world.range, Vec::new())],
        )))),
        crate::check::types::Row::free(),
    );
    let mut hidden = Vec::new();
    world.private_types_in(module, &ty, &mut hidden);
    assert_eq!(hidden, [range_name, option_name]);
}

#[test]
fn deeply_nested_linear_shapes_fit_a_small_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut world = World::new();
            world.structs[world.range.0 as usize].resource = true;
            world
                .refresh_shapes_and_trait_tables_with(&Ordinary)
                .unwrap();
            let resource = Ty::Struct(world.range, Vec::new());

            let mut wrapped = resource.clone();
            for _ in 0..100_000 {
                wrapped = Ty::Enum(world.option, vec![wrapped]);
            }
            assert!(world.holds_resource(&wrapped));

            let mut buried = resource;
            for _ in 0..100_000 {
                buried = Ty::List(Box::new(buried));
            }
            assert!(world.holds_resource(&buried));
        })
        .expect("small-stack resource worker starts")
        .join()
        .expect("resource shape checks stay off the host stack");
}
