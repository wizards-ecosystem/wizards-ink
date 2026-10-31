# ADR-0173: The merge tier runs the checks the changed paths need

- Status: accepted
- Date: 2026-10-31
- Amends: [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) in what the
  merge tier runs, and [ADR-0150](0150-work-reaches-main-daily-by-reviewed-pull-request.md) in
  what the daily merge runs

## Problem

ADR-0148 defines the merge tier as the full suite, and ADR-0150 runs it on every candidate. The
suite builds and runs every Rust target, about 45 minutes on the owner's desktop, whatever the
candidate changes. A candidate that corrects a site page pays for a compiler run that cannot
change its result, and most of the checks it could fail, the site workflow's example
verification, formatting, build and link checks, are not in that suite.

## Program

The gate is the program, as it is for the other process records. The worked case is `076dd04d`,
which brought the site's capabilities example up to the current report and changed a design page,
an expected output and site pages. Asked why it needed the full merge tier, the owner wrote on
2026-10-30: "a change to the website shouldn't run all the rust tests, that seems like common
sense". `merge_plan` in `scripts/check.py` is the rule.

## Decision

**The merge tier runs what the candidate's changed paths need, and any path it cannot classify
runs the full suite.** The paths are those changed since the merge base with `main`, the set the
commit tier already reads.

| Changed paths | What the merge tier runs |
| --- | --- |
| Markdown anywhere, `docs/`, `site/`, `skills/`, `examples/site/expected/`, `scripts/generate_agent_reference.mjs` | The documentation tests, the test target that reads a changed page where one does (`prelude`, `cli`), and the site workflow's blocking steps: the release `wzi`, example verification, formatting, `pnpm --dir site check`, the production build and the internal link check |
| `scripts/*.py`, `.github/workflows/` | The script tests |
| Anything else, or no changed path | The full suite of [CONTRIBUTING.md](../../CONTRIBUTING.md#checks-run-in-tiers) |
| Every candidate | The lane check and the agent reference check, which take seconds |

The tier's other rules stand: it runs once, before `main` moves, and a failure blocks the merge.
A report names its base and changed paths, so a scoped report is evidence for what it ran and
nothing else; a declaration's Rust evidence stays a full run.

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
  base and paths into the report. `.github/workflows/ci.yml` and `site.yml` still run on every
  push, and a push to the laptop's `main` still starts the nightly tier.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project
is affected, no source compatibility is involved, and no migration epoch or targeted diagnostic is
created.

## Acceptance

`test_the_merge_plan_follows_what_the_candidate_changes` in `scripts/test_check.py` holds the
classes above, and `the_check_tiers_agree_with_their_record` in `crates/wizc/tests/law.rs` holds
the tier section of `CONTRIBUTING.md` to name this record.

## Rationale

ADR-0148's rule is that a check runs at the least frequent moment that still gives its signal in
time. A check whose signal cannot change for a candidate has no signal to give, so its least
frequent moment is the next candidate that can change it. Unknown paths take the full suite, so
the classes can only ever narrow the tier where a path is known to be outside the compiler.

## Revisit if

A defect reaches `main` through a scoped run that the full suite would have caught. The
superseding record moves that path's class rather than restoring the full suite for every path.
