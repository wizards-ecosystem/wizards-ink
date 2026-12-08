# ADR-0150: Work reaches main daily by reviewed pull request

- Status: accepted (amended by [ADR-0173](0173-the-merge-tier-runs-the-checks-the-changed-paths-need.md) in what the daily merge runs, and by [ADR-0235](0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md): work lands on `main` continuously, not once a day by pull request)
- Date: 2026-09-28
- Amends: [GOVERNANCE.md](../../GOVERNANCE.md) in who updates `main` and when the owner
  answers pending questions, and [CONTRIBUTING.md](../../CONTRIBUTING.md) in how work is
  handed over and what the merge tier runs
- Extends: [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) (the
  merge tier and the weekly sitting) and
  [ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md) (lanes)

## Problem

ADR-0144 lets several contributors work at once and ADR-0148 says when each check runs.
Neither says how work reaches `main`. The last round shows what happens when it reaches
`main` once, at the end. It ran from `61e2335` on 2026-09-22 to `2bf87be`: 162 commits, 227
files, 37,536 lines added and 3,967 removed, held on lane branches and one integration
branch and merged to `main` in a single push at the checkpoint of 2026-09-28. The costs:

- **Drift from a change that landed meanwhile.** ADR-0148 landed on `main` as `318ca76` on
  2026-09-27. Its `scripts/nightly.py` copied the Miri job from `main`'s `ci.yml`, which the
  round had already replaced with the scoped set from [`scripts/miri_scope.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/miri_scope.py). The check that
  the nightly jobs are `ci.yml`'s scheduled jobs failed on the merged tree; `28501cc` fixed it.
- **A failure found only by the final suite.** A native-tier change left the only `continue`
  in `Vm::schedule` inside a native-only arm, so the WebAssembly Clippy pass of `ci.yml`'s
  `wasm` job reports `clippy::never_loop`. The branch's own checks never ran that pass, and
  `scripts/check.py --tier merge` does not run it either. The full Windows suite at `a611aa2`
  found it at the end of the round; `bd730d6` restructured the loop and the suite, about an
  hour, ran again.
- **Tests that passed against stale build products.** On Windows,
  `deep_direct_recursion_on_a_process_main_thread_matches_the_vm` passed only against a
  `memory_bench` executable left in a shared target directory by earlier builds, so it
  exercised old code; a fresh Linux build at `169b821` exposed it and `59140b3` replaced it.
  The round's control audit found one negative control that had run another copy's test
  binary through a shared target directory, and one whose provenance could not be
  determined. Builds of one branch in another's target directory also took the build disk
  to 7.4 GB free and stopped every branch's builds.
- **Defects visible only where branches meet.** `33974cc` fixes two native-tier defects that
  appeared only when the native-cost and native-correctness branches were combined, days
  after both were written.
- **Review that stopped short.** Fixes made after review 2 of native-correctness
  (`8b28a13` to `50df4de`) and after review 1 of differential shapes (`42c0190` to
  `96ed748`) merged without a further review, and at the push fifteen changes, `33974cc`
  and `bd730d6` among them, had been read by no one but their author.
- **Owner questions arriving continuously.** The owner's decision list of 2026-09-23 held 23
  items, six of which blocked the push, raised as they came up across the round.

## Program

The gate is the program, as it is for the other process records. The round above is the
worked case, and `the_hand_off_path_agrees_with_its_record` in [`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs)
holds `CONTRIBUTING.md` and `GOVERNANCE.md` to this record.

## Decision

**`main` has one writer, the integrator. Every other contributor works on a branch in their
own worktree or clone, with their own build directory, and hands work over as a pull
request against `main`. Someone other than the author reviews the pull request before the
merge tier runs. Once a day the integrator merges every reviewed pull request that is
ready onto one candidate, runs `scripts/check.py --tier merge` once on that combined tree,
and moves `main` to it. Questions only the owner can answer wait for the weekly sitting.**

*The integrator* is the owner or a contributor the owner names in
[docs/lanes.md](../lanes.md), a scoped delegation under GOVERNANCE.md. The integrator alone
updates `main`, resolves merge conflicts, and runs the merge tier. A conflict resolution is
a change like any other and is reviewed by the author of the conflicting branch.

*A pull request is the hand-off.* It carries the pull-request template's receipt, the task
contract's digest and the contract checker's report from the task base. A branch is offered
when its commits form a complete step: the commit tier passed, no inert configuration, the
affected documentation updated. A row lands in such steps; its declaration still waits for
the whole row. Each contributor merges `main` into their branch at least daily.

*Review is independent.* The reviewer wrote none of the commits in the diff. The review
reads the cumulative diff from the task base against the contract's objective and
acceptance, and records each finding and its disposition on the pull request. Commits made
in answer to a review are reviewed again before the merge tier. This binds every change,
the owner's included. A review establishes nothing about acceptance, which only the owner
gives.

*The daily merge.* If the merge tier fails on the combined tree, the integrator drops the
branch whose change caused the failure, returns it to its author, and runs the tier on the
remainder. The integrator retains the passing tier's report (`--report`) for the revision
`main` moves to, which a declaration may cite under ADR-0148. The merge tier gains the
`wasm` job's command, `cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D
warnings`, and `rust-toolchain.toml` gains that target.

*Owner questions are batched.* A question only the owner can answer is written in the
pull request's "Remaining risks and owner decisions" section with the choice, the evidence,
a recommendation, and what waits on it. The owner answers the open questions at the weekly
sitting where rows are declared, and each answer is recorded in the file that owns it.
Work blocked on a question moves to another ready row or stage meanwhile. A security report
follows SECURITY.md and never waits for the sitting.

## Rejected

- **Multi-day rounds merged at the end.** The costs in the Problem are its costs: drift
  against `main`, the final suite as the first to see a target, and cross-branch defects
  found days after they were written.
- **Each lane merges itself.** Several writers to `main`, one merge tier per lane per merge,
  and a cross-branch defect found by whichever lane happens to merge second.
- **Merging each pull request as it is reviewed.** The merge tier takes about an hour; one
  run per pull request multiplies it by the day's pull requests, where one run on the
  combined tree also tests how they meet.
- **Review after the merge.** A defect found then is already on every lane's base, and the
  merge tier's hour is spent twice.
- **A shared checkout with path discipline.** A shared build directory reuses another
  build's binaries by build identity; the stale test and the discarded control above are
  that failure, and path discipline does not prevent it.
- **Answering owner questions as they arrive.** Every question then interrupts the owner,
  which is the per-item fixed cost ADR-0148 removed from declarations.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** `scripts/check.py` adds the WebAssembly Clippy command to its merge plan and
  [`scripts/test_check.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_check.py) covers it; `rust-toolchain.toml` lists `wasm32-unknown-unknown`;
  the pull-request template drops its private-closeout alternative. No script is added.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned
project is affected, no source compatibility is involved, and no migration epoch or targeted
diagnostic is created. Work in progress on existing branches is offered as pull requests at
the first daily merge after this record is accepted.

## Acceptance

`the_hand_off_path_agrees_with_its_record` in [`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs): the hand-off
section of `CONTRIBUTING.md` names this record, the own worktree and build directory, the
pull request, review by someone other than the author, the daily merge and `--tier merge`;
`GOVERNANCE.md` names the integrator as the only writer of `main` and the weekly sitting for
owner questions. [`scripts/test_check.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_check.py) holds the merge plan to include the WebAssembly
Clippy command. The first week after acceptance retains one merge-tier report per revision
`main` moved to; that item is operational evidence, which begins with the first daily merge
after this record lands on `main`.

## Rationale

Every cost in the Problem grew with the time between writing a change and meeting the rest
of the tree. A daily merge caps that time at a day without running the expensive tier more
than once a day. One integrator makes the combined tree a single, known thing to check;
separate worktrees make each build's result belong to its own source; review before the
merge tier spends the tier's hour on a change that has already been read. Batching owner
questions applies ADR-0148's reasoning about fixed cost to the one remaining place it was
still paid per item.

## Revisit if

The daily merge tier regularly fails to finish within the day, or more than one pull
request a week is returned for a failure only the combined tree showed, which would mean
the merge should run more often or the branches are too coupled. Also revisit if pull
requests routinely wait more than a day for a reviewer, or a lane waits more than a week on
an owner question, which would mean the weekly sitting is too slow for that kind of
question.
