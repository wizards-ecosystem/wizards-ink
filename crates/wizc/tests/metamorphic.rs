//! Rewrites that keep a program's meaning on generated programs, the five classes of G-023.
//! [tests/differential.rs] holds the backends to each other; this holds each backend to itself, which a defect both share cannot pass.

#[path = "support/generated.rs"]
mod generated;
#[path = "metamorphic/mod.rs"]
mod metamorphic;
mod shrink;

use metamorphic::{CASES, Relation, SOAK_CASES};

#[test]
fn renaming_a_bound_name_changes_nothing() {
    metamorphic::holds(Relation::Rename, CASES);
}

#[test]
fn reordering_independent_pieces_changes_nothing() {
    metamorphic::holds(Relation::Reorder, CASES);
}

#[test]
fn inlining_a_pure_let_read_once_changes_nothing() {
    metamorphic::holds(Relation::Inline, CASES);
}

#[test]
fn extracting_a_run_of_statements_into_a_function_changes_nothing() {
    metamorphic::holds(Relation::Extract, CASES);
}

#[test]
fn adding_a_dead_branch_changes_nothing() {
    metamorphic::holds(Relation::DeadBranch, CASES);
}

#[test]
#[ignore = "the full population, run by the nightly soak"]
fn every_relation_holds_over_the_full_population() {
    for relation in [
        Relation::Rename,
        Relation::Reorder,
        Relation::Inline,
        Relation::Extract,
        Relation::DeadBranch,
    ] {
        metamorphic::holds(relation, SOAK_CASES);
    }
}
