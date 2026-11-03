mod metering;

use super::*;

use crate::compiler_control::{CompilerControl, CompilerProfile};
use crate::project::{self, ModuleData};

const MAIN: ModuleId = ModuleId(crate::check::world::STD_MODULES as u32);

fn fixture(source: &str) -> (Vec<ModuleData>, crate::check::Checked) {
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(
        module.syntax_diagnostics().is_empty(),
        "{:?}",
        module.syntax_diagnostics()
    );
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.tables(MAIN).diagnostics
    );
    (modules, checked)
}

fn entries(checked: &crate::check::Checked) -> Vec<Transfer> {
    checked
        .replacement_plan
        .as_ref()
        .unwrap()
        .transfers
        .iter()
        .copied()
        .filter(|entry| entry.module == MAIN)
        .collect()
}

fn rebuild(
    budget: &dyn Budget,
    modules: &[ModuleData],
    checked: &crate::check::Checked,
) -> Result<Transferred<Plan>, CompilerError> {
    plan(
        budget,
        checked.world(),
        &modules[..1],
        None,
        &checked.module_tables()[..1],
    )
}

#[test]
fn a_strict_replacement_binds_the_owning_body_slot_and_exact_read() {
    let source = "fn main() {\n var value = 1\n let alias = value\n value = value + alias\n}";
    let (modules, checked) = fixture(source);
    let entries = entries(&checked);
    assert_eq!(entries.len(), 1);
    let entry = entries[0];
    let table = checked.tables(entry.module);
    assert_eq!(
        table.storage_roots[&entry.read],
        StorageRoot {
            body: entry.body,
            slot: entry.slot
        }
    );
    let span = modules[0].ast().expr(entry.read).span;
    assert_eq!(&source[span.start as usize..span.end as usize], "value");
    assert_eq!(span.start as usize, source.rfind("value +").unwrap());
    assert!(matches!(
        modules[0].ast().expr(entry.replacement).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn branches_and_backedges_do_not_invalidate_a_complete_local_replacement() {
    let (_, checked) = fixture(
        "fn main() {\n var value = 0\n while value < 3 {\n if value == 0 { value = value + 1 } else { value = value + 2 }\n }\n}",
    );
    assert_eq!(entries(&checked).len(), 2);
}

#[test]
fn later_reads_control_regions_calls_and_compound_assignments_keep_copying() {
    for source in [
        "fn main() {\n var value = 1\n value = value + value\n}",
        "fn main() {\n var value = 1\n value = if true { value } else { 0 }\n}",
        "fn main() {\n var value = 1\n value = { value }\n}",
        "fn main() {\n var value = 1\n value += 1\n}",
        "fn pair(a: Int, b: Int) -> Int { a + b }\nfn main() {\n var value = 1\n value = pair(value, value)\n}",
        "fn peek(value: read Int) -> Int { value }\nfn main() {\n var value = 1\n value = peek(value)\n}",
        "fn bump(value: Int, by: Int = 1) -> Int { value + by }\nfn main() {\n var value = 1\n value = bump(value)\n}",
        "fn id(value: Int) -> Int { value }\nfn main() {\n var value = 1\n let f = id\n value = f(value)\n}",
        "fn grow(value: inout Int) -> Int { value }\nfn main() {\n var value = 1\n value = grow(&value)\n}",
    ] {
        let (_, checked) = fixture(source);
        assert!(entries(&checked).is_empty(), "{source}");
    }
}

#[test]
fn direct_by_value_calls_transfer_their_one_read_in_written_order() {
    for source in [
        "fn id(value: Int) -> Int { value }\nfn main() {\n var value = 1\n value = id(value)\n}",
        "fn main() {\n var out = List<Int>()\n for i in 0..3 {\n out = out.concat([i])\n }\n}",
        "fn pair(a: Int, b: Int) -> Int { a + b }\nfn main() {\n var value = 1\n value = pair(b: 2, a: value)\n}",
    ] {
        let (_, checked) = fixture(source);
        assert_eq!(entries(&checked).len(), 1, "{source}");
    }
}

#[test]
fn static_direct_and_nested_captures_exclude_the_outer_slot() {
    for capture in ["fn() { value }", "fn() { fn() { value } }"] {
        let source = format!(
            "fn main() {{\n var value = 1\n let snapshot = {capture}\n value = value + 1\n}}"
        );
        let (_, checked) = fixture(&source);
        assert!(entries(&checked).is_empty(), "{source}");
    }
}

#[test]
fn parameters_and_shadowed_storage_do_not_borrow_a_local_proof() {
    let (_, checked) = fixture(
        "fn advance(value: inout Int) { value = value + 1 }\nfn main() {\n var value = 1\n { var value = 2\n value = value + 1 }\n value = value + 1\n}",
    );
    let entries = entries(&checked);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].body, entries[1].body);
    assert_ne!(entries[0].slot, entries[1].slot);
}

#[test]
fn finalized_data_requires_the_actual_lexical_bound() {
    let world = World::new();
    let budget = CompilerControl::new(CompilerProfile::default());
    let data = [crate::check::traits::close([Trait::Copy, Trait::Transfer])];
    let copy = [crate::check::traits::close([Trait::Copy])];
    let transfer = [crate::check::traits::close([Trait::Transfer])];
    let nested = Ty::List(Box::new(Ty::Param(0)));
    assert!(is_data_type(&budget, &world, MAIN, &nested, &data).unwrap());
    assert!(!is_data_type(&budget, &world, MAIN, &nested, &copy).unwrap());
    assert!(!is_data_type(&budget, &world, MAIN, &nested, &transfer).unwrap());
    assert!(!is_data_type(&budget, &world, MAIN, &nested, &[]).unwrap());
    for ty in [
        Ty::Error,
        Ty::Var(0),
        Ty::List(Box::new(Ty::Error)),
        Ty::Task(Box::new(Ty::Int)),
        Ty::Chan(Box::new(Ty::Int)),
    ] {
        assert!(!is_data_type(&budget, &world, MAIN, &ty, &data).unwrap());
    }
}

#[test]
fn contradictory_cleanup_type_and_storage_facts_cannot_grant_a_transfer() {
    for damaged in 0..5 {
        let (modules, mut checked) = fixture("fn main() {\n var value = 1\n value = value + 1\n}");
        let entry = entries(&checked)[0];
        let table = &mut checked.module_tables[0];
        match damaged {
            0 => {
                table
                    .bodies
                    .get_mut(&entry.body)
                    .unwrap()
                    .cells
                    .insert(entry.slot);
            }
            1 => {
                table.expr_tys.insert(entry.read, Ty::Error);
            }
            2 => {
                table.storage_roots.remove(&entry.read);
            }
            3 => {
                table.unwind_drops.insert(
                    modules[0].ast().expr(entry.read).span,
                    vec![crate::check::linear::Drop {
                        slot: entry.slot,
                        moved: vec![],
                        ty: Ty::Int,
                    }],
                );
            }
            4 => {
                table.marked_names.insert(
                    entry.read,
                    crate::check::MarkedName {
                        declaration: modules[0].ast().expr(entry.read).span,
                        boundary: modules[0].ast().expr(entry.body).span,
                    },
                );
            }
            _ => unreachable!(),
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        let plan = rebuild(&budget, &modules, &checked).unwrap();
        assert!(plan.as_ref().transfers.is_empty(), "damaged fact {damaged}");
        plan.retire_in(&budget).unwrap();
    }
}

#[test]
fn repeated_or_cyclic_expression_nodes_never_create_a_reusable_proof() {
    let (modules, checked) = fixture("fn main() {\n var value = 1\n value = value + 1\n}");
    let entry = entries(&checked)[0];
    for cyclic in [false, true] {
        let mut ast = modules[0].ast().clone();
        if let ExprKind::Binary { rhs, .. } = &mut ast.exprs[entry.replacement.0 as usize].kind {
            *rhs = if cyclic {
                entry.replacement
            } else {
                entry.read
            };
        } else {
            panic!("a binary replacement");
        }
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut transfers = TransferredVec::new(&budget).unwrap();
        collect_module(
            &budget,
            checked.world(),
            MAIN,
            &ast,
            checked.tables(MAIN),
            &mut transfers,
        )
        .unwrap();
        assert!(transfers.as_slice().is_empty());
        transfers.finish().retire_in(&budget).unwrap();
    }
}

#[test]
fn source_errors_publish_no_partial_plan_and_raw_checks_remain_unbound() {
    let module = project::analyze_source(
        "main",
        "main.wzi",
        "fn main() {\n var value = 1\n value = value + 1\n missing\n}".into(),
    )
    .unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.has_errors());
    assert!(
        checked
            .replacement_plan
            .as_ref()
            .unwrap()
            .transfers
            .is_empty()
    );

    let module = project::analyze_source(
        "main",
        "main.wzi",
        "fn main() {\n var value = 1\n value = value + 1\n}".into(),
    )
    .unwrap();
    let checked = crate::check::check_program(&[("main".into(), module.ast())], 0).unwrap();
    assert!(checked.replacement_plan.is_none());
}
