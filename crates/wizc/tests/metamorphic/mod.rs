//! A relation held over the generated corpus: each program and its rewrite
//! run on the tree walker, the VM and the VM with native code, and every
//! backend must answer the same for both.

pub mod transform;

use std::fmt::Debug;

#[cfg(target_family = "wasm")]
use crate::generated::outcome;
#[cfg(not(target_family = "wasm"))]
use crate::generated::{Admission, NativeObserved, NativeRan, every_outcome};
use crate::generated::{Piece, Ran, Rng, SEEDS, assemble, first_line, per_seed, program};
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

    /// Half the native-enabled runs measured to run wholly as compiled code
    /// when this floor was set.
    #[cfg(not(target_family = "wasm"))]
    fn complete_floor(self) -> usize {
        match self {
            Relation::Rename => 50,
            Relation::Reorder => 51,
            Relation::Inline => 45,
            Relation::Extract => 46,
            Relation::DeadBranch => 50,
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

/// What a program did on every backend, and how much of its native-enabled
/// run was compiled code.
#[derive(Debug)]
pub struct Observed {
    ran: Ran,
    #[cfg(not(target_family = "wasm"))]
    native: NativeRan,
    #[cfg(not(target_family = "wasm"))]
    admission: Admission,
}

fn observe(source: &str) -> Result<Observed, String> {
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

/// The rewrite every relation test applies: the relation's own.
fn rewrite() -> Rewrite<'static> {
    &|pieces, target| target.apply(pieces)
}

/// Each seed's programs, until `relation` has rewritten `CASES` of them, each
/// handed to `check` with its seed, its case and the chosen target.
fn over_corpus<T: Send>(
    relation: Relation,
    check: impl Fn(u64, usize, &[Piece], &Target) -> T + Sync,
) -> Vec<T> {
    per_seed(SEEDS, |seed| {
        let mut programs = Rng(seed);
        let mut choices = Rng(seed ^ relation.salt());
        let mut checked = Vec::with_capacity(CASES);
        for case in 0.. {
            if checked.len() == CASES {
                break;
            }
            assert!(
                case < DRAWS,
                "seed {seed}: {relation:?} fits only {} of {DRAWS} programs: \
                 the generator has stopped writing what it rewrites",
                checked.len()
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

/// A program and its rewrite, as the sources a backend runs.
fn sources(seed: u64, case: usize, pieces: &[Piece], target: &Target) -> (String, String) {
    let after = rewrite()(pieces, target)
        .unwrap_or_else(|| panic!("seed {seed}, case {case}: a chosen target applies"));
    (assemble(pieces), assemble(&after))
}

/// `relation` on every backend, over `CASES` programs of every seed: a
/// disagreement fails the run with the smallest program that still shows it.
pub fn holds(relation: Relation) {
    let observed = over_corpus(relation, |seed, case, pieces, target| {
        let (original, changed) = sources(seed, case, pieces, target);
        let before = observe(&original).unwrap_or_else(|why| {
            panic!("seed {seed}, case {case}: the generator wrote a program that {why}")
        });
        match observe(&changed) {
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
                    observe,
                    same
                )
            ),
        }
    });
    assert_eq!(observed.len(), SEEDS.len() * CASES);
    let trapped = observed
        .iter()
        .filter(|[before, _]| !before.ran.0.1.is_empty())
        .count();
    assert!(
        trapped > 10,
        "only {trapped} of {} rewritten programs trapped: a panic is the observation \
         a rewrite most easily moves",
        observed.len()
    );
    #[cfg(not(target_family = "wasm"))]
    admitted(relation, &observed);
}

/// How many native-enabled runs, of the programs and their rewrites, ran
/// wholly as compiled code; the rest fell back to the VM in part or whole.
#[cfg(not(target_family = "wasm"))]
fn admitted(relation: Relation, observed: &[[Observed; 2]]) {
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
    assert!(complete >= relation.complete_floor(), "{shares}");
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
