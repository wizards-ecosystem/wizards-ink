use super::*;

use crate::ast;
use crate::check::infer::{CheckerInput, resources};
use crate::check::traits::{Trait, TraitSet};
use crate::check::world::World;
use crate::check::{ModuleId, ModuleTables};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerProfile};

#[test]
fn a_late_snapshot_copy_refusal_leaves_all_journals_unopened() {
    let world = World::new();
    let ast = ast::Module::default();
    let tables = ModuleTables::default();
    let setup = CompilerControl::new(CompilerProfile::default());
    let storage = resources::TableStorage::default();
    let checker = Checker::new(CheckerInput {
        budget: &setup,
        world: &world,
        module_id: ModuleId(0),
        ast: &ast,
        const_tys: &[],
        tables,
        table_storage: &storage,
        generic_names: vec!["Name".to_owned()],
        param_bounds: vec![TraitSet::from([Trait::Copy])],
    })
    .unwrap();
    let budget = CompilerControl::new(
        CompilerLimits {
            storage: 500,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let result = PreparedTransaction::prepare_in(&checker, &budget, true);
    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    checker.assert_settled();
    assert_eq!(checker.generic_names, ["Name"]);
    assert_eq!(checker.param_bounds, [TraitSet::from([Trait::Copy])]);
    assert!(checker.probes.test_candidate().is_none());
}

#[test]
fn prepared_candidate_opens_all_owners_only_after_preparation_succeeds() {
    let world = World::new();
    let ast = ast::Module::default();
    let tables = ModuleTables::default();
    let budget = CompilerControl::new(CompilerProfile::default());
    let storage = resources::TableStorage::default();
    let mut checker = Checker::new(CheckerInput {
        budget: &budget,
        world: &world,
        module_id: ModuleId(0),
        ast: &ast,
        const_tys: &[],
        tables,
        table_storage: &storage,
        generic_names: Vec::new(),
        param_bounds: Vec::new(),
    })
    .unwrap();
    let prepared = PreparedTransaction::candidate_in(&mut checker, &budget).unwrap();
    checker.assert_settled();
    assert!(checker.probes.test_candidate().is_none());
    let mut transaction = prepared.open(&mut checker);
    assert!(transaction.is_open());
    assert!(checker.tables.active());
    assert!(checker.bodies.active());
    assert!(checker.u.has_open_transaction());
    assert!(checker.probes.test_candidate().is_some());
    checker.generic_names.push("discarded".to_owned());
    let usage = budget.usage();
    assert!(budget.cancel_handle().cancel());
    transaction.restore_after_stop(&mut checker);
    checker.assert_settled();
    assert!(checker.generic_names.is_empty());
    assert!(checker.probes.test_candidate().is_none());
    assert_eq!(budget.usage(), usage);
}

#[test]
fn abandoning_a_prepared_checkpoint_never_requires_rollback() {
    let world = World::new();
    let ast = ast::Module::default();
    let tables = ModuleTables::default();
    let setup = CompilerControl::new(CompilerProfile::default());
    let storage = resources::TableStorage::default();
    let checker = Checker::new(CheckerInput {
        budget: &setup,
        world: &world,
        module_id: ModuleId(0),
        ast: &ast,
        const_tys: &[],
        tables,
        table_storage: &storage,
        generic_names: vec!["T".to_owned()],
        param_bounds: Vec::new(),
    })
    .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let prepared = PreparedTransaction::prepare_in(&checker, &budget, true).unwrap();
    drop(prepared);
    checker.assert_settled();
    assert_eq!(checker.generic_names, ["T"]);
}
