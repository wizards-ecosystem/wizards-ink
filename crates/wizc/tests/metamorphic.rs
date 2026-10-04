//! Rewrites that keep a program's meaning, on programs nobody wrote.
//!
//! [tests/differential.rs] holds the two backends to each other, which a
//! defect both share passes. This holds each backend to itself: a generated
//! program and a rewrite of it that means the same by construction must print
//! the same, panic the same and exit the same, on the tree walker, on the VM,
//! and natively for the first programs of each seed. The rewrites are the five
//! classes of G-023: rename a bound name, reorder independent pieces, inline a
//! `let`, extract a function, add a dead branch. Each works on the generator's
//! pieces, which record what every piece binds, reads, prints and may trap, so
//! no rewrite parses a program.

mod shrink;

#[path = "support/generated.rs"]
mod generated;

#[path = "metamorphic/mod.rs"]
mod metamorphic;

use generated::{Part, Piece, Rng, assemble, outcome, print_any, program};
use metamorphic::transform::Target;
use metamorphic::{Relation, agrees, report};

#[test]
fn renaming_a_bound_name_changes_nothing() {
    metamorphic::holds(Relation::Rename);
}

#[test]
fn reordering_independent_pieces_changes_nothing() {
    metamorphic::holds(Relation::Reorder);
}

#[test]
fn inlining_a_pure_let_read_once_changes_nothing() {
    metamorphic::holds(Relation::Inline);
}

#[test]
fn extracting_a_run_of_statements_into_a_function_changes_nothing() {
    metamorphic::holds(Relation::Extract);
}

#[test]
fn adding_a_dead_branch_changes_nothing() {
    metamorphic::holds(Relation::DeadBranch);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn renaming_a_bound_name_changes_nothing_natively() {
    metamorphic::holds_natively(Relation::Rename);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn reordering_independent_pieces_changes_nothing_natively() {
    metamorphic::holds_natively(Relation::Reorder);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn inlining_a_pure_let_read_once_changes_nothing_natively() {
    metamorphic::holds_natively(Relation::Inline);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn extracting_a_run_of_statements_into_a_function_changes_nothing_natively() {
    metamorphic::holds_natively(Relation::Extract);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn adding_a_dead_branch_changes_nothing_natively() {
    metamorphic::holds_natively(Relation::DeadBranch);
}

/// A rewrite that changes meaning is caught and shrunk: here a branch that is
/// taken, so it prints where the program printed nothing.
#[test]
fn a_rewrite_that_changes_meaning_is_reported_on_a_smaller_program() {
    let pieces = program(&mut Rng(1));
    let target = Target::DeadBranch {
        at: 0,
        body: print_any(&mut Rng(2), &[]),
        reads: Vec::new(),
    };
    let taken = |pieces: &[Piece], target: &Target| {
        let mut after = target.apply(pieces)?;
        let Some(Part::Text(text)) = after[0].code.parts.first_mut() else {
            return None;
        };
        *text = text.replace("if false", "if true");
        Some(after)
    };
    let found = report(
        Relation::DeadBranch,
        1,
        0,
        &pieces,
        &target,
        &taken,
        outcome,
        agrees,
    );
    let (_, rest) = found
        .split_once("--- original\n")
        .expect("the original is reported");
    let (original, rest) = rest
        .split_once("--- rewritten\n")
        .expect("the rewrite is reported");
    let (changed, _) = rest.split_once("before: ").expect("both runs are reported");
    assert!(changed.contains("    if true {\n"), "{found}");
    assert!(
        original.len() < assemble(&pieces).len(),
        "not shrunk:\n{found}"
    );
    let (before, after) = (
        outcome(original).expect("the shrunk program runs"),
        outcome(changed).expect("its rewrite runs"),
    );
    assert!(!agrees(&before, &after), "{found}");
}
