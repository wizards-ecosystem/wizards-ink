//! A relation held over the generated corpus: each program and its rewrite
//! run on the tree walker and the VM, the first of each seed's also natively,
//! and every backend must answer the same for both.

pub mod transform;

use std::fmt::Debug;

#[cfg(not(target_family = "wasm"))]
use crate::generated::{NativeObserved, NativeRan, native_outcome};
use crate::generated::{
    Piece, Ran, Rng, SEEDS, assemble, both, first_line, outcome, per_seed, program,
};
use crate::shrink;
use transform::Target;

#[derive(Clone, Copy, Debug)]
pub enum Relation {
    Rename,
    Reorder,
    Inline,
    Extract,
    DeadBranch,
}

impl Relation {
    pub fn choose(self, pieces: &[Piece], rng: &mut Rng) -> Option<Target> {
        match self {
            Relation::Rename => transform::choose_rename(pieces, rng),
            Relation::Reorder => transform::choose_reorder(pieces, rng),
            Relation::Inline => transform::choose_inline(pieces, rng),
            Relation::Extract => transform::choose_extract(pieces, rng),
            Relation::DeadBranch => transform::choose_dead_branch(pieces, rng),
        }
    }

    /// Mixed into a seed for this relation's choices, so the programs are the
    /// backend differential's and each relation rewrites them its own way.
    fn salt(self) -> u64 {
        match self {
            Relation::Rename => 0x5245_4e41_4d45,
            Relation::Reorder => 0x5245_4f52_4452,
            Relation::Inline => 0x494e_4c49_4e45,
            Relation::Extract => 0x4558_5452_4143,
            Relation::DeadBranch => 0x4445_4144_4252,
        }
    }
}

/// A rewrite of a program's pieces; `None` when its target does not apply.
pub type Rewrite<'a> = &'a (dyn Fn(&[Piece], &Target) -> Option<Vec<Piece>> + Sync);

/// Rewritten programs per seed, as many as the backend differential runs.
const CASES: usize = 60;
/// Of those, the ones also run natively, as many as the native differential runs.
const NATIVE_CASES: usize = 8;
/// Programs a seed may draw to find its cases; inlining fits the fewest.
const DRAWS: usize = 40 * CASES;

/// The same output and the same panic on each backend, the panic compared by
/// its message because a rewrite moves the code it names. A generated program
/// never calls `exit`, so its exit status is 0 exactly when it does not panic.
pub fn agrees(before: &Ran, after: &Ran) -> bool {
    let same = |before: &(String, String), after: &(String, String)| {
        before.0 == after.0 && first_line(&before.1) == first_line(&after.1)
    };
    same(&before.0, &after.0) && same(&before.1, &after.1)
}

#[cfg(not(target_family = "wasm"))]
fn native_agrees(before: &NativeRan, after: &NativeRan) -> bool {
    let same = |before: &NativeObserved, after: &NativeObserved| {
        before.0 == after.0 && before.1 == after.1 && first_line(&before.2) == first_line(&after.2)
    };
    same(&before.0, &after.0) && same(&before.1, &after.1)
}

/// The rewrite every relation test applies: the relation's own.
fn rewrite() -> Rewrite<'static> {
    &|pieces, target| target.apply(pieces)
}

/// Each seed's programs, until `relation` has rewritten `cases` of them, each
/// handed to `check` with its seed, its case and the chosen target; `check`
/// answers whether the original panicked.
fn over_corpus(
    relation: Relation,
    cases: usize,
    check: impl Fn(u64, usize, &[Piece], &Target) -> bool + Sync,
) -> (usize, usize) {
    let counts = per_seed(SEEDS, |seed| {
        let mut programs = Rng(seed);
        let mut choices = Rng(seed ^ relation.salt());
        let (mut rewritten, mut trapped) = (0, 0);
        for case in 0.. {
            if rewritten == cases {
                break;
            }
            assert!(
                case < DRAWS,
                "seed {seed}: {relation:?} fits only {rewritten} of {DRAWS} programs: \
                 the generator has stopped writing what it rewrites"
            );
            let pieces = program(&mut programs);
            let Some(target) = relation.choose(&pieces, &mut choices) else {
                continue;
            };
            trapped += usize::from(check(seed, case, &pieces, &target));
            rewritten += 1;
        }
        (rewritten, trapped)
    });
    (
        counts.iter().map(|(rewritten, _)| rewritten).sum(),
        counts.iter().map(|(_, trapped)| trapped).sum(),
    )
}

/// A program and its rewrite, as the sources a backend runs.
fn sources(seed: u64, case: usize, pieces: &[Piece], target: &Target) -> (String, String) {
    let after = rewrite()(pieces, target)
        .unwrap_or_else(|| panic!("seed {seed}, case {case}: a chosen target applies"));
    (assemble(pieces), assemble(&after))
}

/// `relation` on the tree walker and the VM, over `CASES` programs of every
/// seed: a disagreement fails the run with the smallest program that still
/// shows it.
pub fn holds(relation: Relation) {
    let (rewritten, trapped) = over_corpus(relation, CASES, |seed, case, pieces, target| {
        let (original, changed) = sources(seed, case, pieces, target);
        let before = both(&original);
        if !matches!(outcome(&changed), Ok(after) if agrees(&before, &after)) {
            panic!(
                "{}",
                report(
                    relation,
                    seed,
                    case,
                    pieces,
                    target,
                    rewrite(),
                    outcome,
                    agrees
                )
            );
        }
        !before.0.1.is_empty()
    });
    assert_eq!(rewritten, SEEDS.len() * CASES);
    assert!(
        trapped > 10,
        "only {trapped} of {rewritten} rewritten programs trapped: a panic is the observation \
         a rewrite most easily moves"
    );
}

/// `relation` natively and on the VM it falls back to, over the first
/// `NATIVE_CASES` programs of every seed that `holds` rewrites.
#[cfg(not(target_family = "wasm"))]
pub fn holds_natively(relation: Relation) {
    let (rewritten, _) = over_corpus(relation, NATIVE_CASES, |seed, case, pieces, target| {
        let (original, changed) = sources(seed, case, pieces, target);
        let before = native_outcome(&original)
            .unwrap_or_else(|why| panic!("seed {seed}, case {case}: {why}\n{original}"));
        if !matches!(native_outcome(&changed), Ok(after) if native_agrees(&before, &after)) {
            panic!(
                "{}",
                report(
                    relation,
                    seed,
                    case,
                    pieces,
                    target,
                    rewrite(),
                    native_outcome,
                    native_agrees
                )
            );
        }
        !before.1.2.is_empty()
    });
    assert_eq!(rewritten, SEEDS.len() * NATIVE_CASES);
}

/// The smallest part of the program on which `rewrite` still changes what
/// `ran` observes, before and after: a broken relation arrives as a bug report.
#[allow(
    clippy::too_many_arguments,
    reason = "one report for every backend's observation"
)]
pub fn report<T: Debug>(
    relation: Relation,
    seed: u64,
    case: usize,
    pieces: &[Piece],
    target: &Target,
    rewrite: Rewrite<'_>,
    ran: impl Fn(&str) -> Result<T, String>,
    same: impl Fn(&T, &T) -> bool,
) -> String {
    let numbered: Vec<(usize, Piece)> = pieces.iter().cloned().enumerate().collect();
    let rewritten = |kept: &[(usize, Piece)]| {
        let at: Vec<usize> = kept.iter().map(|(at, _)| *at).collect();
        let original: Vec<Piece> = kept.iter().map(|(_, piece)| piece.clone()).collect();
        let after = rewrite(&original, &target.after_shrinking(&at)?)?;
        Some((assemble(&original), assemble(&after)))
    };
    let breaks = |kept: &[(usize, Piece)]| {
        let Some((original, changed)) = rewritten(kept) else {
            return false;
        };
        let Ok(before) = ran(&original) else {
            return false;
        };
        !matches!(ran(&changed), Ok(after) if same(&before, &after))
    };
    let kept = shrink::smallest(&numbered, breaks);
    let (original, changed) = rewritten(&kept).expect("the shrunk rewrite applies");
    format!(
        "seed {seed}, case {case}: {relation:?} changed what a program does\n\
         --- original\n{original}--- rewritten\n{changed}\
         before: {:?}\n\
         after:  {:?}",
        ran(&original),
        ran(&changed)
    )
}
