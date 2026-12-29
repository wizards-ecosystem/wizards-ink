# ADR-0171: Quiet-host measurements run on the laptop runner

- Status: accepted
- Date: 2026-10-25
- Amended by: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md),
  [ADR-0176](0176-performance-numbers-are-information-not-doors.md) (bounds and the ratio rule stop being doors; the laptop stays the named machine)
- Amends: [benchmarks/scale/README.md](../../benchmarks/scale/README.md) (the reference
  machine of the thresholds), [ADR-0163](0163-a-scope-owns-its-childrens-leftover-results.md)
  (where its memory gate is measured)
- Reaffirms: the owner's decisions of 2026-10-22 and 2026-10-23 that the laptop is the
  CI-equivalent Linux runner for G-024 and G-025
- Extended by: [ADR-0172](0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)
  (Tier A's cold-open bound on the laptop)

## Problem

Every published threshold in [benchmarks/scale/README.md](../../benchmarks/scale/README.md)
is a bound on one sample on the reference machine of the retained record, and the
retained records in [RESULTS.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md) were measured on the
owner's desktop (Windows 11, Intel Core i7-13700KF, 24 logical processors). That machine is
the owner's working computer: it is never quiet, and since 2026-10-25 every build and
measurement has moved off it. The ADR-0163 memory gate and the retention soak were
measured there too. Without a named replacement, the next Tier A measurement either runs
on a loaded machine, which the README already refuses to count, or compares a number
from one host against a bound set on another and calls the difference a regression.

## Program

[ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) binds a
claim to its evidence and its machine; [docs/launch/claims.md](../launch/claims.md) keeps
every performance claim workload-specific and machine-specific; the owner decided on
2026-10-22 and 2026-10-23 that the laptop runner counts as the CI-equivalent Linux runner
for G-024 and G-025, and on 2026-10-25 moved the reference machine to it. The laptop is the reference machine: LMDE 6,
Intel Core i7-10510U (4 cores, 8 threads), 31 GB, rustc 1.97.1, the toolchain and
dependencies pinned as in CI. It runs the nightly jobs unattended and is otherwise idle.

## Decision

From this record on, the reference machine for every quiet-host measurement is the laptop
runner: G-028's Tier A and Tier B latencies and the G-031 paired latencies from
`benchmarks/scale/run.ps1`, the ADR-0163 memory gate from `benchmarks/memory/run.ps1`,
and the G-024 retention soak. A measurement counts only when nothing else runs on the
laptop, with the release profile and the pinned toolchain, and its retained record names
the host, the commit and the toolchain. The published thresholds apply to it unchanged.
If a bound is missed only because the laptop is slower than the desktop, the retained
desktop revision `0476ae39` is measured again on the laptop under the same conditions,
the ratio between the two hosts is recorded, and a superseding record scales the bound by
that ratio; a bound is never widened by estimate. Records measured on the desktop stay
valid for the revision they name and are not re-based.

## Rejected

- **Keep the desktop as the reference machine.** It is in use and never quiet, and the
  README already refuses a loaded host.
- **Per-machine thresholds with no ratio.** Two bound sets with no stated relation make
  a regression invisible when the machine changes.
- **No reference machine, only relative comparisons on the same host.** Tier A is an
  absolute door for the surface batch; a relative number cannot open it.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries,
  self-hosting:** none; no language or runtime behavior changes.
- **Tooling:** the two `run.ps1` scripts run under PowerShell 7 on Linux
  (`~/opt/pwsh/pwsh`); `benchmarks/memory/run.ps1` takes `-GoExe` for the laptop's Go.
  The first Linux runs are the ones at the M1 candidate.
- **Claims:** STATUS.md's performance sentences and the claims matrix stay
  workload-specific and machine-specific; a gate record names its host.
- **Library and semantics:** none.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No source
changes; the retained desktop records keep their dates and hosts.

## Acceptance

The first laptop `benchmarks/scale/gate-<date>.json` for Tier A at 10K and 100K lines
and the first laptop `benchmarks/memory/gate-<date>.json` are retained, each naming the
host, and the G-028 and ADR-0163 entries of the M1 declaration cite them.
[RESULTS.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md) gains a section for the run that names the
laptop.

## Rationale

A threshold can be checked only against a named machine. Naming the one that is quiet,
pinned and unattended makes every retained number comparable with the next, and the ratio
rule keeps the bar where the owner set it instead of letting a slower host lower it.

## Revisit if

The laptop is replaced or its toolchain unpinned, or Tier B at 1M lines needs more memory
than it has, in which case the next reference machine is named the same way.

**Amended 2026-12-07 (owner).** `benchmarks/run.py` replaces the two `run.ps1` scripts. Its counters are the regression signal on any host. Its `--time` measures only while the one-minute load average is under 0.3, and otherwise records that it skipped. Waiting for a quiet laptop and the three minutes' settle stay the operator's part of this procedure.

**Amended 2026-12-21.** The laptop is a machine to measure on, not a runner of GitHub jobs: every workflow
job runs on GitHub's standard runners (ADR-0235). Those are never quiet, so `benchmarks/run.py --time --any-load`
times them for G-139 and the record says why the host was not quiet. Such a record shows that the workloads
run on that host; a published number still comes from this procedure.
