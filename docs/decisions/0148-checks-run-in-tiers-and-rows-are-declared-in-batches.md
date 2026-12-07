# ADR-0148: Checks run in tiers and rows are declared in batches

- Status: accepted (amended by [ADR-0173](0173-the-merge-tier-runs-the-checks-the-changed-paths-need.md) in what the merge tier runs)
- Date: 2026-09-27
- Amended by: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md),
  [ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md),
  [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (who holds rows from M3 on, and the removal of `scripts/declare_rows.py`)
- Amends: [GOVERNANCE.md](../../GOVERNANCE.md) in how a declaration is made, and the
  commit rule in `AGENTS.md`
- Reaffirms: [ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md) in keeping task
  contracts to exact paths

## Problem

Every check cost the same no matter when it ran. `AGENTS.md` required the full
`cargo test` (82 test binaries, 2,812 tests at `d44141f`) before any commit, so every
small step paid for the whole suite. Each roadmap row was then declared on its own,
with its own runs, record, document sync, and owner sitting. G-025 shows the cost: its
qualification ran on 2026-09-13, its jobs on 2026-09-17, and the owner declared it on
2026-09-22, nine calendar days for a row whose engineering was already done, closed by a
commit of 8,363 added lines that were almost all retained reports. The owner reported on
2026-09-27 that hundreds of hours had gone into running and watching gates
rather than writing the compiler, and one roadmap row became held on `main` in the three
weeks after M0.

The evidence itself is not the waste. The waste is paying the most expensive check at the
most frequent moment, and repeating a declaration's fixed cost once per row.

## Program

The gate is the program, as it is for the other process records. The G-025 declaration,
[milestone-declarations-2026-09-22.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/milestone-declarations-2026-09-22.md),
is the worked case above, and `the_check_tiers_agree_with_their_record` in
[`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs) holds `AGENTS.md` and `CONTRIBUTING.md` to this record.

## Decision

**A check runs at the least frequent moment that still gives its signal in time, and the
owner declares rows in batches from runs already retained.** Four tiers, owned by
[CONTRIBUTING.md](../../CONTRIBUTING.md#checks-run-in-tiers):

- *Writing:* `cargo check` and the unit tests of the module being changed, after each batch
  of edits.
- *Commit:* `cargo fmt --all`, Clippy with warnings denied on each touched crate, and the
  touched modules' unit tests plus the integration test files that cover the change or that
  its acceptance names.
- *Merge:* the full suite, once, before a lane's work merges to `main`. A failure blocks the
  merge.
- *Nightly:* the scheduled jobs (compiler-memory, fuzz, Miri, soak, coverage) run unattended
  on the Linux runner. No task runs, waits on, or polls them. A nightly failure blocks the
  next declaration and is fixed by the lane whose change caused it.

> **Scope note, 2026-10-04.** The scheduled jobs include `ci.yml`'s AddressSanitizer job,
> which the list above omitted. Since 2026-10-04 `scripts/nightly.py` runs it and
> [`scripts/test_nightly.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_nightly.py) holds it, and it covers the native tier's host-drivable paths
> as well as the interpreter ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-heap-paths-2026-10-02.md)).
> This note changes nothing this record decides.

A check's result binds a revision, and a check that passed at a revision is not run again
there. A task is sized to a roadmap row or one of its delivery stages and commits as often
as it likes under one contract.

The owner declares at a weekly sitting. One record may declare every row whose acceptance
holds at the declared revision, and its evidence may be the merge and nightly runs retained
at that revision rather than runs made for the declaration. A declaration still binds one
revision to its tests, evidence, limitations, compatibility promise, artifacts, and wording,
row by row, as [GOVERNANCE.md](../../GOVERNANCE.md#releases-and-publication) requires.

## Rejected

- **The full suite before every commit.** It is the rule this record replaces. It turns
  every small step into the longest wait the project has, and the measured result is the
  one in the Problem.
- **Only nightly checks.** Mistakes compound when nothing checks them for a day of
  changes, and the failure then has to be located across every change made since. The
  writing and commit tiers exist because a cheap check that runs often is what lets a lot of
  code land between expensive ones.
- **Lane-prefix grants in task contracts.** ADR-0144 refused them: prefixes are how a person
  plans and exact paths are how a review checks, and a wildcard per lane makes the contract
  unenforceable. The ceremony a contract costs is paid once per task; sizing tasks to a row
  or stage removes most of it without weakening the check.
- **Declaring once per milestone.** It removes the most sittings, but progress stays invisible
  for weeks, and one unready row holds back every row beside it.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** none in the compiler. Three scripts carry the process:
  `scripts/check.py` derives the commit tier from the changed paths, runs the merge tier,
  and stamps a pass against the tree state; `scripts/nightly.py` runs the nightly tier and
  retains a digested manifest; `scripts/declare_rows.py` drafts a batched declaration from
  those manifests and applies it to the roadmap. `.github/workflows/ci.yml` keeps its job
  definitions, which remain the command sets of the merge and nightly tiers.

  > **Tooling note, 2026-11-23.** The two definitions had diverged, so `scripts/check.py` is now
  > the one definition of every commit and merge check: it names jobs, a tier is a list of them,
  > and each `ci.yml` and `site.yml` job installs a toolchain and runs `check.py --job <name>`.
  > The nightly jobs keep `scripts/nightly.py` as their definition. This note changes nothing
  > this record decides about when each tier runs.
- **Native and component boundaries:** none.
- **Self-hosting:** none directly; the pace it recovers is what M1 to M4 are waiting on.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned
project is affected, no source compatibility is involved, and no migration epoch or
targeted diagnostic is created. Held rows and their declaration records are unchanged.

## Acceptance

`the_check_tiers_agree_with_their_record` in [`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs): the tier section
of `CONTRIBUTING.md` names this record and all four tiers, and `AGENTS.md` links it and no
longer carries the per-commit full-suite rule. [`scripts/test_check.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_check.py),
[`scripts/test_nightly.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_nightly.py) and [`scripts/test_declare_rows.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_declare_rows.py) cover each script's success
path and its abnormal exits: a failing check, an interrupt, a command past its deadline,
source changed during a run, tampered or mismatched evidence, and an unfinished record,
none of which stamps a pass or changes the roadmap. `test_nightly.py` also holds the
nightly jobs to the scheduled jobs in `ci.yml`. The first weekly sitting's record declares
its rows at one revision from retained runs.

## Rationale

The cost of a check and the value of its signal both depend on when it runs. A type error is
worth finding within seconds, which only a cheap check can afford; a fuzzing campaign is worth
finding within a day, which only an unattended run can afford. Running every check at the
commit gave neither: the cheap signal arrived late behind the expensive one, and the
expensive one ran far more often than its findings needed.

Batching declarations keeps every row's evidence and changes only how much of the fixed
cost each row pays. The per-row clauses, the owner's decision, and the binding to one
revision stay exactly as GOVERNANCE.md states them.

## Revisit if

A defect reaches `main` that the old per-commit suite would have caught and the merge tier
did not, or locating a merge-tier or nightly failure regularly costs more time than
the per-commit suite saved. Either would mean a tier boundary is in the wrong place, and the
superseding record moves that boundary rather than restoring the per-commit suite wholesale.

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** From M3 on, rows are not declared by the owner at a weekly sitting. The integrator named in [docs/lanes.md](../lanes.md) holds them, many to a record, from the merge and nightly runs retained at one revision. The batching and the per-row bindings this record sets are unchanged. `scripts/declare_rows.py` left the tree on this date, and the tag `evidence-2026-11-15-m2` keeps it. The integrator writes a record by hand from the manifests that `scripts/check.py` and `scripts/nightly.py` retain.

**Amended 2026-11-21.** The merge tier no longer runs Clippy with the `stack-profile` feature: the pass left with the feature, its examples, its test support and `scripts/stack_profile.py`. The sampled frame-address measurements it produced stay on the evidence tags, and the tier's other passes are unchanged.

**Amended 2026-12-07 (owner).** Checks run by trigger, never everything at every merge: a lane's change, a batch landing on `main`, what the change touched, every night, and a milestone, as the table in [CONTRIBUTING.md](../../CONTRIBUTING.md#checks-run-in-tiers) sets out. `scripts/verify.py` (`changed`, `land`, `night`) replaces the commit and merge tiers of `scripts/check.py` and the whole of `scripts/nightly.py`; `check.py` keeps only the jobs CI runs by name.
