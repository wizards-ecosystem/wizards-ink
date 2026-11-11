//! A relation held over the generated corpus: each program and its rewrite run on the tree walker,
//! the VM and the VM with native code, and every backend must answer the same for both.

pub(super) mod transform;

use std::fmt::Debug;

#[cfg(target_family = "wasm")]
use crate::generated::outcome;
#[cfg(not(target_family = "wasm"))]
use crate::generated::{Admission, NativeObserved, NativeRan, every_outcome};
use crate::generated::{Piece, Ran, Rng, SEEDS, assemble, first_line, per_seed, program};
use crate::shrink;

use transform::Target;

/// Rewritten programs per seed in the default run.
pub(super) const CASES: usize = 10;
/// Rewritten programs per seed in the soak, as many as the backend differential runs.
pub(super) const SOAK_CASES: usize = 60;
/// Programs a seed may draw to find one case; inlining fits the fewest.
const DRAWS_PER_CASE: usize = 40;

/// A rewrite of a program's pieces; `None` when its target does not apply.
pub(super) type Rewrite<'value> = &'value (dyn Fn(&[Piece], &Target) -> Option<Vec<Piece>> + Sync);

#[derive(Clone, Copy, Debug)]
pub(super) enum Relation {
    Rename,
    Reorder,
    Inline,
    Extract,
    DeadBranch,
}

impl Relation {
    pub(super) fn choose(self, pieces: &[Piece], rng: &mut Rng) -> Option<Target> {
        match self {
            Self::Rename => transform::choose_rename(pieces, rng),
            Self::Reorder => transform::choose_reorder(pieces, rng),
            Self::Inline => transform::choose_inline(pieces, rng),
            Self::Extract => transform::choose_extract(pieces, rng),
            Self::DeadBranch => transform::choose_dead_branch(pieces, rng),
        }
    }

    /// Half the native-enabled runs measured to run wholly as compiled code when this floor was set.
    #[cfg(not(target_family = "wasm"))]
    #[expect(
        clippy::match_same_arms,
        reason = "each relation's floor is its own measurement"
    )]
    fn complete_floor(self, cases: usize) -> usize {
        let at_soak = match self {
            Self::Rename => 50,
            Self::Reorder => 51,
            Self::Inline => 45,
            Self::Extract => 46,
            Self::DeadBranch => 50,
        };
        at_soak * cases / SOAK_CASES
    }

    /// Mixed into a seed for this relation's choices, so each relation rewrites the backend differential's programs its own way.
    fn salt(self) -> u64 {
        match self {
            Self::Rename => 0x5245_4e41_4d45,
            Self::Reorder => 0x5245_4f52_4452,
            Self::Inline => 0x494e_4c49_4e45,
            Self::Extract => 0x4558_5452_4143,
            Self::DeadBranch => 0x4445_4144_4252,
        }
    }
}

#[derive(Debug)]
pub(super) struct Observed {
    ran: Ran,
    #[cfg(not(target_family = "wasm"))]
    native: NativeRan,
    #[cfg(not(target_family = "wasm"))]
    admission: Admission,
}

/// The panic compares by message because a rewrite moves the code it names; a generated program never calls `exit`, so exit status is 0 exactly when it does not panic.
pub(super) fn agrees(before: &Ran, after: &Ran) -> bool {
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

fn observation(source: &str) -> Result<Observed, String> {
    #[cfg(not(target_family = "wasm"))]
    {
        let (ran, native, admission) = every_outcome(source)?;
        Ok(Observed {
            ran,
            native,
            admission,
        })
    }
    #[cfg(target_family = "wasm")]
    outcome(source).map(|ran| Observed { ran })
}

fn same(before: &Observed, after: &Observed) -> bool {
    let same = agrees(&before.ran, &after.ran);
    #[cfg(not(target_family = "wasm"))]
    let same = same && native_agrees(&before.native, &after.native);
    same
}

fn rewrite() -> Rewrite<'static> {
    &|pieces, target| target.apply(pieces)
}

/// Each seed's programs, until `relation` has rewritten `cases` of them, each handed to `check` with its seed, its case and the chosen target.
fn over_corpus<T: Send>(
    relation: Relation,
    cases: usize,
    check: impl Fn(u64, usize, &[Piece], &Target) -> T + Sync,
) -> Vec<T> {
    per_seed(SEEDS, |seed| {
        let mut programs = Rng(seed);
        let mut choices = Rng(seed ^ relation.salt());
        let mut checked = Vec::with_capacity(cases);
        for case in 0.. {
            if checked.len() == cases {
                break;
            }
            assert!(
                case < DRAWS_PER_CASE * cases,
                "seed {seed}: {relation:?} fits only {} of {} programs: \
                 the generator has stopped writing what it rewrites",
                checked.len(),
                DRAWS_PER_CASE * cases
            );
            let pieces = program(&mut programs);
            let Some(target) = relation.choose(&pieces, &mut choices) else {
                continue;
            };
            checked.push(check(seed, case, &pieces, &target));
        }
        checked
    })
    .into_iter()
    .flatten()
    .collect()
}

fn sources(seed: u64, case: usize, pieces: &[Piece], target: &Target) -> (String, String) {
    let after = rewrite()(pieces, target)
        .unwrap_or_else(|| panic!("seed {seed}, case {case}: a chosen target applies"));
    (assemble(pieces), assemble(&after))
}

/// A disagreement fails the run with the smallest program that still shows it.
pub(super) fn holds(relation: Relation, cases: usize) {
    let observed = over_corpus(relation, cases, |seed, case, pieces, target| {
        let (original, changed) = sources(seed, case, pieces, target);
        let before = observation(&original).unwrap_or_else(|why| {
            panic!("seed {seed}, case {case}: the generator wrote a program that {why}")
        });
        match observation(&changed) {
            Ok(after) if same(&before, &after) => [before, after],
            _ => panic!(
                "{}",
                report(
                    relation,
                    seed,
                    case,
                    pieces,
                    target,
                    rewrite(),
                    observation,
                    same
                )
            ),
        }
    });
    assert_eq!(observed.len(), SEEDS.len() * cases);
    let trapped = observed
        .iter()
        .filter(|[before, _]| !before.ran.0.1.is_empty())
        .count();
    assert!(
        trapped > 10 * cases / SOAK_CASES,
        "only {trapped} of {} rewritten programs trapped: a panic is the observation \
         a rewrite most easily moves",
        observed.len()
    );
    #[cfg(not(target_family = "wasm"))]
    admitted(relation, cases, &observed);
}

/// How many native-enabled runs ran wholly as compiled code; the rest fell back to the VM in part or whole.
#[cfg(not(target_family = "wasm"))]
fn admitted(relation: Relation, cases: usize, observed: &[[Observed; 2]]) {
    let runs = 2 * observed.len();
    let count = |admission| {
        observed
            .iter()
            .flatten()
            .filter(|run| run.admission == admission)
            .count()
    };
    let (complete, regional) = (count(Admission::Complete), count(Admission::Regional));
    let shares = format!(
        "{relation:?}: of {runs} native-enabled runs, {complete} ran wholly as compiled code, \
         {regional} in native regions with the VM running the rest, and {} on the VM alone",
        runs - complete - regional
    );
    println!("{shares}");
    assert!(complete >= relation.complete_floor(cases), "{shares}");
}

/// The smallest part of the program on which `rewrite` still changes what `ran` observes: a broken relation arrives as a bug report.
#[expect(
    clippy::too_many_arguments,
    reason = "one report for every backend's observation"
)]
pub(super) fn report<T: Debug>(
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
