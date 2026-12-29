# ADR-0172: Tier A's cold open on the laptop is scaled by the measured ratio

- Status: accepted
- Amended by: [ADR-0176](0176-performance-numbers-are-information-not-doors.md) (7.41 s stops being a door and stays the bound G-028 met)
- Date: 2026-10-29
- Amends: [benchmarks/scale/README.md](../../benchmarks/scale/README.md#thresholds) and
  [G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)'s
  Acceptance (Tier A's cold-open bound on the laptop runner)
- Extends: [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) (applies
  its ratio rule to one bound)

## Problem

The first Tier A run on the laptop runner, of the M1 candidate `52e456e2` on 2026-10-29,
met every Tier A bound but one: the regular 100K workload opened in 7.330 s against a
cold-open bound of 5 s set on the owner's desktop (the record is identified in
[RESULTS.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md#2026-10-29-the-laptop-runners-host-ratio)).
ADR-0171 named the laptop the reference machine and said what follows when a bound is missed
only because the laptop is slower: the desktop's revision `0476ae39` is measured again on
the laptop under the same conditions, the ratio between the two hosts is recorded, and a
superseding record scales the bound by it. Until that record exists, G-028 either stays
open on the difference between two machines or is declared on an allowance nobody
measured.

## Program

The regular 100K workload of `benchmarks/scale/run.ps1`,
100,885 generated lines. Revision `0476ae39` opened it in 4.691174300 s on the desktop on
2026-10-10 ([gate-2026-10-10.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-10.json)) and in
6.957065999 s on the laptop on 2026-10-29
([gate-2026-10-29-0476ae39.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-29-0476ae39.json)),
each started from an idle host after a settle interval, with the release profile and
`rustc 1.97.1`; RESULTS.md states the conditions of both runs. On 2026-10-25, asked how
the quiet-host measurements should run, the owner chose the option "Move reference to
laptop", which read "Change the reference machine to the laptop by owner decision;
thresholds get re-baselined there (laptop is about half the single-thread speed)".
ADR-0171 recorded that move and fixed how a threshold is re-based: by a ratio measured at
`0476ae39`, never by estimate.

## Decision

On the laptop runner, Tier A's cold-open bound is 7.41 s: 5 s times 1.48301 (6.957065999 s
over 4.691174300 s, the two hosts' cold open of `0476ae39` on the regular 100K workload) is
7.4151 s, rounded down. This record reads ADR-0171's "ratio between the two hosts" as the
ratio for the missed operation on the same workload. Only that bound changes; every other
Tier A bound and every Tier B bound stays as published. `benchmarks/scale/run.ps1` checks
the reference machine's bounds, so it reports a Tier A cold open of 7.41 s or more as a
miss, and the records measured on the desktop keep the 5 s bound they met. Beyond that
reading and rounding down, the record decides nothing ADR-0171 left open.

## Rejected

- **Scale every Tier A bound by the cold-open ratio.** The laptop meets the others
  unscaled, and one operation's ratio is not another's: the laptop's one-token edit and
  rename of `0476ae39` take 1.46 and 1.44 times as long as the desktop's. Scaling a bound
  nothing missed would loosen it by estimate.
- **Keep 5 s and leave G-028 open until a faster reference machine exists.** That would
  measure the machine, not the compiler: the revision that met 5 s on the desktop misses it
  on the laptop by about as much as the candidate does.
- **Measure both hosts several times and scale by a statistic of each.** The desktop is
  out of the measurement path under ADR-0171, and every published bound is a bound on one
  sample, so the ratio compares one sample with one sample under the same conditions.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries,
  self-hosting:** none; no language or runtime behavior changes.
- **Tooling:** `benchmarks/scale/run.ps1` reports a Tier A cold-open miss at 7.41 s or
  more instead of 5 s or more.
- **Claims:** a cold-open claim names its machine; 5 s stays the bound the desktop records
  met.
- **Library and semantics:** none.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No source
changes; earlier records keep their bound and host.

## Acceptance

`benchmarks/scale/run.ps1` checks a Tier A cold open against 7,410,000,000 ns; the laptop
and desktop records of `0476ae39` are retained beside the gates with the SHA-256 values
RESULTS.md gives; and the M1 declaration's G-028 entry cites them beside the candidate's
own laptop record, measured under the same conditions.

## Rationale

The ratio rule keeps the owner's bar where it was set: the candidate's laptop cold open,
divided by the measured host ratio, must stay under the 5 s the owner set on the desktop.
A measured ratio makes the re-basing checkable, and scaling only the missed bound keeps it
from loosening bounds nobody missed.

## Revisit if

The laptop, its operating system or its toolchain changes, the regular workload generator
changes, or either record of `0476ae39` is found invalid; the ratio is then measured again
in the same way.
