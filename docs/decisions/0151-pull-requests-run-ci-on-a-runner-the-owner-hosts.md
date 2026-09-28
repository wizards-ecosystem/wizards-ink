# ADR-0151: Pull requests run CI on a runner the owner hosts

- Status: accepted
- Date: 2026-09-28
- Extends: [ADR-0150](0150-work-reaches-main-daily-by-reviewed-pull-request.md) (pull
  requests as the hand-off) and
  [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) (the tiers)

## Problem

[`ci.yml`](../../.github/workflows/ci.yml) defines ten jobs that run on every pull request
and push to `main`: `tidy`, `test` on Linux, macOS and Windows, `msrv`, `corpus`, `package`,
`wasm`, `portable-runtime`, `coverage`, `security` and `licenses`. None of them runs.
[STATUS.md](../../STATUS.md) records that hosted jobs were refused before any step ran
because of account payment and spending restrictions, and hosted runners are out of scope
by the owner's decision of 2026-09-18, which G-024's row records.

The merge tier runs the full suite and the documentation checks, not the rest of `ci.yml`.
Nothing runs `msrv`, `corpus`, `package`, `portable-runtime`, `security` or `licenses`
routinely; they run when someone runs a full suite by hand. The last round shows the cost:
the `wasm` job's Clippy pass was first run by the final suite, which then had to run again
(ADR-0150 moves that one command into the merge tier). Under ADR-0150 every change arrives
as a pull request, which is the event `ci.yml` already triggers on.

## Program

The gate is the program, as it is for the other process records. The `wasm` failure fixed
in `bd730d6` is the worked case, and the Acceptance section names the executable check.

## Decision

**While the repository is private, `ci.yml`'s Linux jobs run on one self-hosted runner on
the owner's Linux machine, for pull requests and pushes to `main`. The runner is removed
before the repository becomes public.**

- *Which jobs.* Every job whose `runs-on` is `ubuntu-latest`, including the Linux leg of
  `test`, moves to the runner's labels. The macOS and Windows legs keep their hosted labels
  and stay unrun, as STATUS.md already records. The scheduled jobs stay with
  `scripts/nightly.py`, which already runs them on the same machine.
- *Isolation.* The runner is registered to this repository only, runs as an unprivileged
  user in its own Linux environment with no owner credentials, keys or other checkouts, and
  is ephemeral: it takes one job per registration and starts each from a clean workspace.
  The workflow keeps `permissions: contents: read`.
- *Load.* One job at a time, at the build parallelism the machine already uses beside the
  owner's work. The runner is paused while a timing gate runs, since those need a quiet
  machine.
- *Standing.* A pull request's CI result informs the author and the reviewer. It does not
  replace the merge tier, which still runs once a day on the combined tree.
- *Removal.* Changing repository visibility is a release act under GOVERNANCE.md, and the
  Gate 2 checklist in [docs/launch/readiness.md](../launch/readiness.md) lists the runner's
  removal as a condition of it.

## Rejected

- **Paying for hosted minutes.** The owner put hosted runners out of scope on 2026-09-18.
  It is the only option here that would also run the macOS and Windows legs.
- **No pull-request CI, with the merge tier widened to every `ci.yml` job.** It needs no
  runner and runs everything once a day, but no check runs before review, and the daily
  hour grows by the packaging, MSRV and advisory jobs on every merge. It is the alternative
  if this record is refused.
- **A runner on the owner's Windows host for the Windows leg.** It would run pull-request
  code in the account that holds the owner's own checkouts and credentials.
- **A persistent, non-ephemeral runner.** A job could leave files or processes that the
  next job, or the owner's machine, inherits.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** `ci.yml` changes the `runs-on` of its Linux jobs; `scripts/test_nightly.py`
  compares commands, not runner labels, and is unaffected. Pull-request code runs on the
  owner's machine with the runner user's rights: build scripts, procedural macros and tests
  execute. In a private repository only collaborators can open a pull request, so this is
  the same code the merge tier already runs there, now run before anyone has read it.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned
project is affected, no source compatibility is involved, and no migration epoch or targeted
diagnostic is created.

## Acceptance

One pull request's `ci.yml` run starts and completes on the runner with every Linux job
reporting, and its log is retained with the pull request. This is also the check that
GitHub starts self-hosted jobs for this account while hosted jobs are refused for billing,
and that the `rust-cache` and `upload-artifact` steps, which use the repository's storage
allowance, succeed; neither is known today. `actionlint` passes on the changed `ci.yml`, and
a new assertion in `crates/wizc/tests/program.rs` holds the Gate 2 list to naming the
runner's removal.

## Rationale

The jobs already exist and already trigger on the event every change now produces. The
only missing piece is a machine, and the owner's Linux machine already runs the nightly
tier. The risk is bounded by what makes the repository private: the only authors of pull
requests are people who could already run their code through the merge tier. Tying removal
to the visibility change puts the one condition under which that stops being true where it
cannot be skipped.

## Revisit if

The repository's visibility is about to change, or a collaborator outside the owner's
direct delegation gains write access, either of which widens who can run code on the
machine. Also revisit if runner jobs invalidate a timing-gate run, or if a job is ever
found to have written outside its workspace.
