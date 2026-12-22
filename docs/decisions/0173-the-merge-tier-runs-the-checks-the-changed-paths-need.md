# ADR-0173: The merge tier runs the checks the changed paths need

- Status: accepted
- Date: 2026-10-31
- Amended by: [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) (its note of 2026-12-07 replaced the path-scoped merge tier; see the note at the end)
- Amends: [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) in what the
  merge tier runs, and [ADR-0150](0150-work-reaches-main-daily-by-reviewed-pull-request.md) in
  what the daily merge runs

## Problem

ADR-0148 defines the merge tier as the full suite, and ADR-0150 runs it on every candidate. The
suite builds and runs every Rust target, about 45 minutes on the owner's desktop, whatever the
candidate changes. A candidate that corrects a site page pays for a compiler run that cannot
change its result, and most of the checks it could fail, the site workflow's example
verification, formatting, build and link checks, were not in that tier. A compiler change could
also leave a site example behind without the tier noticing: example verification failed from
`9fb967c5` on, and the declaration commit `a4c76251` still passed the merge tier and then failed
the site workflow after `main` moved.

## Program

The gate is the program, as it is for the other process records. The worked case is `076dd04d`,
which brought the site's capabilities example up to the current report and changed a design page,
an expected output and site pages. Asked why it needed the full merge tier, the owner wrote on
2026-10-30: "a change to the website shouldn't run all the rust tests, that seems like common
sense". `merge_plan` in `scripts/check.py` is the rule.

## Decision

**The merge tier runs what the candidate's changed paths need, and any path it cannot classify
runs the full suite.** The paths are the tracked ones changed since the merge base with `main`,
both sides of a rename, and a candidate runs the plan of every class it touches.

| Changed paths | What the merge tier runs |
| --- | --- |
| Markdown outside test fixtures, `docs/`, `site/`, `skills/`, `examples/site/expected/`, `scripts/generate_agent_reference.mjs` | The site workflow's blocking steps: the frozen install, the release `wzi`, example verification, formatting, `pnpm --dir site check`, the production build, the internal link check and the Worker bundle's dry run. When the full suite does not run, also the documentation tests and the test target that reads a changed page (`prelude`, `cli`) |
| `scripts/*.py`, `.github/workflows/` | Only what every candidate runs |
| Anything else, or no changed path | The full suite of [CONTRIBUTING.md](../../CONTRIBUTING.md#checks-run-in-tiers), the release `wzi` and example verification |
| Every candidate | The script tests, the lane check and the agent reference check |

The tier's other rules stand: it runs once, before `main` moves, and a failure blocks the merge.
A report names its base and changed paths, and a run without the full suite is labeled
`merge-scoped`, so a declaration that cites it says what ran. A row whose acceptance needs Rust
evidence cites a full run.

## Rejected

- **The full suite on every candidate.** It is the cost the Problem names, and the owner refused
  it for a change it cannot affect.
- **The commit tier alone for a site change.** The commit tier runs the documentation tests and
  none of the site workflow's verification, build or link steps, which are what a site change can
  fail.
- **Commands picked by hand per candidate.** Nothing would record which were skipped or why, and a
  scoped run would depend on what the integrator remembered.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** `scripts/check.py` derives the merge plan from the changed paths and writes its
  base and paths into the report. `.github/workflows/ci.yml` and `site.yml` keep their triggers,
  and a push to the laptop's `main` still starts the nightly tier.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project
is affected, no source compatibility is involved, and no migration epoch or targeted diagnostic is
created.

## Acceptance

`test_the_merge_plan_follows_what_the_candidate_changes` and
`test_a_merge_candidate_reads_tracked_paths_and_both_sides_of_a_rename` in
[`scripts/test_check.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_check.py) hold the classes above, and `the_check_tiers_agree_with_their_record` in [`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs) holds
the tier section of `CONTRIBUTING.md` to name this record.

## Rationale

ADR-0148's rule is that a check runs at the least frequent moment that still gives its signal in
time. A check whose signal cannot change for a candidate has no signal to give, so its least
frequent moment is the next candidate that can change it. Unknown paths take the full suite, so
the classes can only ever narrow the tier where a path is known to be outside the compiler.

## Revisit if

A defect reaches `main` through a scoped run that the full suite would have caught. The
superseding record moves that path's class rather than restoring the full suite for every path.

**Amended 2026-12-22.** [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)'s note of 2026-12-07
replaced this record's merge tier. `python scripts/verify.py land` runs one fixed list for every batch
(formatting, the instruction generation check, workspace and `wasm32` Clippy, the agent reference check
and the workspace tests), nothing labels a run `merge-scoped`, and the site steps run as
`verify.py ci --job site` from the `site` workflow, started by hand, and the `release` workflow, so a
documentation change no longer runs them before `main` moves.
