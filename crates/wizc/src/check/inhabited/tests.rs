use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::{EnumId, ModuleId, StructId, Ty};
use crate::check::world::{EnumInfo, StructInfo};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

#[derive(Clone, Copy)]
enum AdmissionStop {
    Error,
    Cancel,
    Panic,
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
        }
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
        self.control.work(work)?;
        self.admitted.borrow_mut().push(work);
        let next = self.seen.get() + 1;
        self.seen.set(next);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if next != target {
            return Ok(());
        }
        match stop {
            AdmissionStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Panic => panic!("inhabitation admission {target}"),
        }
    }
}

struct CancelAfter {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAfter {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work {
            self.control.cancel_handle().cancel();
        }
        Ok(())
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
}

fn limited(work: u64, storage: u64) -> CompilerControl {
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

fn same(budget: &dyn Budget, left: Formula, right: Formula) {
    assert!(
        left.equal(budget, &right).unwrap(),
        "{left:?} differs from {right:?}"
    );
}

fn empty_world() -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    world
}

fn structure(name: &str, index: u32, fields: Vec<(String, Ty)>) -> StructInfo {
    StructInfo {
        module: ModuleId(STD_MODULES as u32),
        name: name.into(),
        name_span: Span::new(index, index + 1),
        docs: String::new(),
        generics: 0,
        generic_names: vec![],
        bounds: vec![],
        fields,
        is_pub: false,
        is_opaque: false,
        is_resource: false,
        close: None,
        span: Span::new(index, index + 1),
    }
}

fn enumeration(name: &str, index: u32, variants: Vec<(String, Vec<Ty>)>) -> EnumInfo {
    EnumInfo {
        module: ModuleId(STD_MODULES as u32),
        name: name.into(),
        name_span: Span::new(index, index + 1),
        docs: String::new(),
        generics: 0,
        generic_names: vec![],
        bounds: vec![],
        variants,
        labels: Vec::new(),
        is_pub: false,
        is_opaque: false,
        span: Span::new(index, index + 1),
    }
}

#[test]
fn mixed_type_formulas_fit_an_ordinary_stack() {
    std::thread::spawn(|| {
        let budget = CompilerControl::new(CompilerProfile::default());
        let table = Table {
            structs: vec![Formula::param(&budget, 0).unwrap()],
            enums: vec![Formula::param(&budget, 0).unwrap()],
        };
        let mut ty = Ty::Param(7);
        for index in 0..20_000 {
            ty = match index % 3 {
                0 => Ty::Tuple(vec![ty]),
                1 => Ty::Struct(StructId(0), vec![ty]),
                _ => Ty::Enum(EnumId(0), vec![ty]),
            };
        }
        same(
            &budget,
            table.of(&budget, &ty).unwrap(),
            Formula::param(&budget, 7).unwrap(),
        );
    })
    .join()
    .expect("inhabitation traverses type arguments on the heap");
}

#[test]
fn argument_substitution_and_widening_keep_formula_semantics() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let table = Table {
        structs: vec![
            Formula::param(&budget, 0)
                .unwrap()
                .or(&budget, Formula::param(&budget, 1).unwrap())
                .unwrap(),
        ],
        enums: vec![Formula::param(&budget, 1).unwrap()],
    };
    same(
        &budget,
        table.of(&budget, &Ty::Tuple(Vec::new())).unwrap(),
        Formula::always(&budget).unwrap(),
    );
    same(
        &budget,
        table.of(&budget, &Ty::Enum(EnumId(0), Vec::new())).unwrap(),
        Formula::always(&budget).unwrap(),
    );
    same(
        &budget,
        table
            .of(&budget, &Ty::Enum(EnumId(0), vec![Ty::Never, Ty::Param(3)]))
            .unwrap(),
        Formula::param(&budget, 3).unwrap(),
    );
    same(
        &budget,
        table
            .of(
                &budget,
                &Ty::Struct(StructId(0), vec![Ty::Never, Ty::Param(2)]),
            )
            .unwrap(),
        Formula::param(&budget, 2).unwrap(),
    );
    same(
        &budget,
        table
            .of(
                &budget,
                &Ty::Fn(
                    vec![Ty::Never],
                    Box::new(Ty::Never),
                    crate::check::types::Row::free(),
                ),
            )
            .unwrap(),
        Formula::always(&budget).unwrap(),
    );
    let choices: Vec<Ty> = (0..6)
        .map(|index| {
            Ty::Struct(
                StructId(0),
                vec![Ty::Param(index * 2), Ty::Param(index * 2 + 1)],
            )
        })
        .collect();
    assert_eq!(
        table
            .of(&budget, &Ty::Tuple(choices[..5].to_vec()))
            .unwrap()
            .clauses
            .len(),
        MAX_CLAUSES
    );
    same(
        &budget,
        table.of(&budget, &Ty::Tuple(choices.clone())).unwrap(),
        Formula::always(&budget).unwrap(),
    );
    let mut impossible = choices;
    impossible.push(Ty::Never);
    same(
        &budget,
        table.of(&budget, &Ty::Tuple(impossible)).unwrap(),
        Formula::never(&budget).unwrap(),
    );
}

#[test]
fn formula_ownership_has_exact_creation_copy_and_disposal_bills() {
    for (kind, work, storage) in [(0, 3, 64), (1, 7, 160), (2, 9, 256)] {
        for (work_limit, storage_limit) in
            [(work, storage), (work - 1, storage), (work, storage - 1)]
        {
            let budget = limited(work_limit, storage_limit);
            let result = match kind {
                0 => Formula::never(&budget),
                1 => Formula::always(&budget),
                _ => Formula::param(&budget, 7),
            };
            if work_limit == work && storage_limit == storage {
                let value = result.unwrap();
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
                let copy = limited(work, storage);
                let copied = value.copy(&copy).unwrap();
                assert_eq!(
                    copy.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
                let count = match kind {
                    0 => 4,
                    1 => 8,
                    _ => 10,
                };
                let disposal = limited(count, 0);
                copied.dispose(&disposal).unwrap();
                assert_eq!(disposal.usage().work, count);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
}

#[test]
fn formula_owner_admission_stops_cleanly_on_error_cancellation_and_panic() {
    let success = AdmissionBudget::new(None);
    let value = Formula::param(&success, 7).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), [2, 2, 1]);
    value.dispose(&success).unwrap();

    for target in 1..=3 {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = Formula::param(&budget, 7);
            assert!(matches!(
                (stop, result),
                (AdmissionStop::Error, Err(CompilerError::Invalidated))
                    | (AdmissionStop::Cancel, Err(CompilerError::Cancelled))
            ));
            assert_eq!(budget.seen.get(), target);
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| Formula::param(&budget, 7)));
        assert!(result.is_err());
        assert_eq!(budget.seen.get(), target);
    }
}

#[test]
fn type_frames_bill_scalar_results_and_empty_tuple_dispatch() {
    let table = Table {
        structs: vec![],
        enums: vec![],
    };
    for (ty, work, storage) in [
        (Ty::Never, 16, 256),
        (Ty::Int, 20, 352),
        (Ty::Param(0), 22, 448),
        (Ty::Tuple(vec![]), 25, 416),
    ] {
        for (work_limit, storage_limit) in
            [(work, storage), (work - 1, storage), (work, storage - 1)]
        {
            let budget = limited(work_limit, storage_limit);
            let result = table.of(&budget, &ty);
            if work_limit == work && storage_limit == storage {
                result.unwrap();
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
}

#[test]
fn minimal_dnf_preserves_canonical_order_absorption_and_false_product() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let a = || Formula::param(&budget, 0).unwrap();
    let b = || Formula::param(&budget, 1).unwrap();
    let c = || Formula::param(&budget, 2).unwrap();
    let sorted = c().or(&budget, a()).unwrap().or(&budget, b()).unwrap();
    assert_eq!(
        sorted
            .clauses
            .iter()
            .map(|clause| clause.params.as_slice())
            .collect::<Vec<_>>(),
        [&[0][..], &[1][..], &[2][..]]
    );
    let product = a().and(&budget, b()).unwrap();
    assert_eq!(product.clauses[0].params, [0, 1]);
    same(&budget, a().or(&budget, product).unwrap(), a());
    same(&budget, a().or(&budget, a()).unwrap(), a());
    for (work, storage) in [(26, 256), (25, 256), (26, 255)] {
        let control = limited(work, storage);
        let left = Formula::never(&control).unwrap();
        let right = Formula::never(&control).unwrap();
        let result = left.and(&control, right);
        if work == 26 && storage == 256 {
            assert!(result.unwrap().clauses.is_empty());
            assert_eq!(
                control.usage(),
                CompilerUsage {
                    work: 26,
                    storage: 256,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn two_fixed_points_blame_only_recursion_and_preserve_prefix_order() {
    let mut world = empty_world();
    world.structs.push(structure(
        "A",
        0,
        vec![("next".into(), Ty::Struct(StructId(0), vec![]))],
    ));
    world.structs.push(structure(
        "Deliberate",
        1,
        vec![("empty".into(), Ty::Enum(EnumId(0), vec![]))],
    ));
    world.enums.push(enumeration("Empty", 2, vec![]));
    world.enums.push(enumeration(
        "Cycle",
        3,
        vec![("Again".into(), vec![Ty::Enum(EnumId(1), vec![])])],
    ));
    world.enums.push(enumeration(
        "Base",
        4,
        vec![
            ("Again".into(), vec![Ty::Enum(EnumId(2), vec![])]),
            ("End".into(), vec![]),
        ],
    ));
    let prefix = Diagnostic::error("prefix", Span::new(8, 9), "earlier");
    let mut diagnostics = [vec![prefix.clone()]];
    diagnostics[0].reserve_exact(32);
    let budget = CompilerControl::new(CompilerProfile::default());
    check_in(
        &budget,
        &world,
        &mut diagnostics,
        &[TableStorage::with_diagnostics(4)],
    )
    .unwrap();
    assert_eq!(diagnostics[0], [
        prefix,
        Diagnostic::error("unconstructible-type", Span::new(0, 1), "`A` contains itself, so no value of it can ever be built")
            .with_fixit("hold it behind something that can be empty: `List<A>`, `Map<K, A>`, or `Option<A>`", Vec::new(), Applicability::MaybeIncorrect),
        Diagnostic::error("unconstructible-type", Span::new(3, 4), "every variant of `Cycle` leads back to `Cycle`, so no value of it can ever be built")
            .with_fixit("give it a variant that does not, since that variant is where a `Cycle` starts", Vec::new(), Applicability::MaybeIncorrect),
    ]);
    assert_eq!(budget.usage().diagnostics, 2);
}

#[test]
fn empty_fixed_points_have_exact_limits_and_cancel_before_returning() {
    let world = empty_world();
    for (work, storage) in [(23, 128), (24, 129), (22, 128), (23, 127)] {
        let budget = limited(work, storage);
        let result = check_in(&budget, &world, &mut [], &[]);
        if work >= 23 && storage >= 128 {
            result.unwrap();
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 23,
                    storage: 128,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for work in [26, 27] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                storage: 128,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = check(&request, &world);
        if work == 27 {
            assert!(result.unwrap().is_empty());
            assert_eq!(
                request.control().usage(),
                CompilerUsage {
                    work: 27,
                    storage: 128,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let initial = limited(23, 128);
    assert!(initial.cancel_handle().cancel());
    assert_eq!(
        check_in(&initial, &world, &mut [], &[]),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(initial.usage(), CompilerUsage::default());
    let late = CancelAfter {
        control: limited(23, 128),
        work: 23,
    };
    assert_eq!(
        check_in(&late, &world, &mut [], &[]),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        late.control.usage(),
        CompilerUsage {
            work: 23,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn fixed_point_table_admission_stops_cleanly_on_every_abnormal_exit() {
    let world = empty_world();
    let success = AdmissionBudget::new(None);
    check_in(&success, &world, &mut [], &[]).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), [3, 3]);

    for target in 1..=2 {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = check_in(&budget, &world, &mut [], &[]);
            assert!(matches!(
                (stop, result),
                (AdmissionStop::Error, Err(CompilerError::Invalidated))
                    | (AdmissionStop::Cancel, Err(CompilerError::Cancelled))
            ));
            assert_eq!(budget.seen.get(), target);
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| check_in(&budget, &world, &mut [], &[])));
        assert!(result.is_err());
        assert_eq!(budget.seen.get(), target);
    }
}

#[test]
fn diagnostic_preparation_preserves_prefix_on_refusal_and_capacity_on_reuse() {
    for (work, storage, quota, admitted) in [
        (16, 168, 1, true),
        (15, 168, 1, false),
        (16, 167, 1, false),
        (16, 168, 0, false),
    ] {
        let control = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: quota,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let prefix = Diagnostic::error("prefix", Span::new(0, 1), "earlier");
        let mut output = vec![prefix.clone()];
        output.reserve_exact(32);
        let bank = TableStorage::with_diagnostics(4);
        let result = emit(
            &control,
            &mut output,
            &bank,
            Span::new(1, 2),
            format_args!("bad"),
            format_args!("fix"),
        );
        if admitted {
            result.unwrap();
            assert_eq!(output.len(), 2);
            assert_eq!(
                control.usage(),
                CompilerUsage {
                    work: 16,
                    storage: 168,
                    diagnostics: 1,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(output, [prefix]);
        }
    }
    let prefix = Diagnostic::error("prefix", Span::new(0, 1), "earlier");
    let mut output = vec![prefix.clone()];
    let late = CancelAfter {
        control: limited(16, 168),
        work: 16,
    };
    let result = emit(
        &late,
        &mut output,
        &TableStorage::with_diagnostics(4),
        Span::new(1, 2),
        format_args!("bad"),
        format_args!("fix"),
    );
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(output, [prefix]);
    assert_eq!(
        late.control.usage(),
        CompilerUsage {
            work: 16,
            storage: 168,
            diagnostics: 1,
            ..CompilerUsage::default()
        }
    );
}
