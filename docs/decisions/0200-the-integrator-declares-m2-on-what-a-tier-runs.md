# ADR-0200: The integrator declares M2 on what a tier runs

- Status: accepted
- Date: 2026-11-14
- Amends: [GOVERNANCE.md](../../GOVERNANCE.md) (releases and publication, delegation),
  [ADR-0167](0167-the-integrator-declares-m1-rows-as-release-delegate.md) in its line that M2 needs
  its own naming, [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) in what a
  declaration may cite, [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)
  in its Miri scope, and the Acceptance cells of G-073, G-077, G-081, G-098 and G-120 in
  [ROADMAP.md](../../ROADMAP.md)
- Reaffirms: [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md),
  [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)
- Amended by: [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (the line that M3 and later need their own naming, and the `declare_rows.py` tooling)

## Problem

M2 was built in one round and merged, and the merge tier passes. A clause-by-clause reading on
2026-11-14 found that no M2 row except G-072 met its written acceptance. The cause was not the code.
The owner had cut the test suite to a minimal data-driven set, and most acceptance clauses pointed at
checks the cut removed, so a declaration would have rested on reading the implementation. Three other
things stood in the way. No one was named to declare M2 rows: [docs/lanes.md](../lanes.md) said the
integrator was not a release delegate. Several clauses name hosts the project cannot run: hosted
Windows and macOS runners start only on a public repository, the project owns no macOS machine, and
the owner's Windows desktop is not a build host. And two records name machinery the cut retired: the
Core index G-120 asks for, and the Miri scope, whose unit tests no longer exist.

## Program

The worked case is the M2 batch itself: G-070 to G-083, G-090, G-098 and G-134 with stage M2-S5,
declared on [docs/declarations/m2.md](../declarations/m2.md). Its record reads each clause against a
corpus program, a test or a retained run at one revision, and states each limitation beside it.

## Decision

The owner decided on 2026-11-14 that the integrator owns the M2 declaration, what it must prove, and
where its bar moves.

1. **The integrator is release delegate for M2.** The contributor [docs/lanes.md](../lanes.md) names
   integrator may declare an M2 row held, an M2 delivery stage qualified, and M2 held, on the terms
   ADR-0167 set for M1: one declared revision, every clause read against its Acceptance cell, every
   limitation stated, a missing run never reconstructed, and the owner free to reopen any of it. The
   delegation ends when M2 is declared held.
2. **A clause is met by what a tier runs.** Evidence for a clause is a corpus program the data-driven
   runner executes, a test in the workspace suite, or an eval or benchmark run retained at the
   declared revision under ADR-0174. A clause that states a design and asks for no behaviour is met by
   the record that decides it. Reading the implementation is not evidence, and neither is a test that
   existed at an earlier revision. A row whose clause has none of these stays open.
3. **Clauses that need a host the project does not have move to one row.** G-139, at M5, reruns the
   host-dependent acceptance of G-073, G-077, G-081 and G-098 on Windows and macOS, where hosted
   runners exist. Until it holds, those rows are held on the Linux reference host
   [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) names, and every record and
   [STATUS.md](../../STATUS.md) say so. The affected clauses are: the same package graph on every
   supported host and the pinned standalone package without Rust (G-073); the Windows and macOS
   library loaders (G-077); the target matrix's other hosts (G-081); and the per-host benchmark
   records (G-098).
4. **The actor benchmark moves to the row that builds actors.** G-098's `actors` workload joins G-094's
   acceptance at M6. A benchmark cannot precede its subject.
5. **G-120's coverage is the corpus.** "Fixtures and index coverage" reads as: each lowered construct
   has Core rules in [docs/formal/core.md](../formal/core.md) and at least one corpus program that
   runs it. The separate index left with the test cut.
6. **Miri leaves the nightly jobs.** Its scope was unit tests that no longer exist, and it cannot run
   the tests that reach native code. The unsafe runtime is exercised by the AddressSanitizer job over
   the corpus and differential tests and by the fuzz targets. G-026 stays held as its record states,
   at its revision.
7. **A reading is written where it is used.** Where a clause is ambiguous the record states the
   reading beside the clause. Two are fixed here because several rows share them. "Every backend"
   means the VM, with the native tier wherever it admits the program and the corpus runner compares
   the two; host waits, `supervise` and `Secret` bodies run on the VM only
   ([ADR-0180](0180-two-engines-with-separate-jobs.md)). "Lists `secrets` as minted" means `secrets`
   is its own ground effect in the manifest and in `wzi capabilities`, never rolled up under
   `random`, and a granted launch records it among the `minted` events of an audit.

## Rejected

- **Declaring M2 held as built and passing.** The record would say held for clauses nothing checks,
  which is the claim ADR-0149 exists to prevent.
- **Restoring the suite the cut removed.** The cut was decided because hand-written tests pinned to
  incidental facts cost whole merge runs. The evidence returns as programs with recorded output and
  one check per clause, not as the old files.
- **Citing a run at the last revision that still had the old tests.** A declaration binds one
  revision, and the implementation has changed since.
- **Leaving the host clauses in the M2 rows.** M2 would then wait on the repository becoming public,
  which is M5's act, and M3's gate would wait with it.
- **An owner-only declaration.** It makes review time the critical path, as ADR-0167 found.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries, self-hosting:** none.
  No Wizzy program changes meaning.
- **Tooling:** `scripts/declare_rows.py --declarer release-delegate` accepts an M2 row and cites this
  record for it; an M1 row still cites ADR-0167. The nightly runner and CI lose the Miri job.
- **Roadmap:** G-139 is added at M5. The Acceptance cells named above change as this record states and
  in no other way.
- **Later milestones:** the delegation ends with M2; M3 and later need their own naming.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project is
affected and no migration epoch is created.

## Acceptance

The M2 record at its evidence tag names, for every declared row, the corpus program, test or retained
run behind each clause and the limitation beside it, and [docs/declarations/m2.md](../declarations/m2.md)
identifies that record by link and digest.

## Rationale

A declaration is worth its evidence bar. The bar that fits a minimal suite is that something runs,
at the declared revision, for every clause; it is cheaper than the suite it replaces and stricter
than reading the code. Host clauses the project cannot run are better as one honest open row than as
a milestone that cannot close.

## Revisit if

A delegated M2 declaration is reopened because its evidence did not hold, or a Windows or macOS host
becomes available before M5, in which case G-139 can hold early.

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** ADR-0218 gives the naming that the Interactions line "M3 and later need their own naming" asks for. It is standing, not per milestone. The integrator named in [docs/lanes.md](../lanes.md) holds every row, stage, milestone and gate from M3 on, with no owner declaration. Decision 2's evidence bar is the bar ADR-0218 holds against. This record's M2 declarations stand as made, and "declared" in them reads as "held". `scripts/declare_rows.py` left the tree on this date, so the Tooling line describes the tool as it was. The tag `evidence-2026-11-15-m2` keeps the script.

**Amended 2026-11-21 (decision 6).** With the owner's approval Miri returns to the nightly jobs as a
small, named set: the native tier's unit tests that call its helpers and views directly, with no
compiled code, foreign call or host I/O, under Stacked and then Tree Borrows (`scripts/nightly.py`,
job `miri`). Decision 6's reason for the retirement, a scope of unit tests that no longer existed,
no longer holds for this set. The AddressSanitizer job and the fuzz targets keep the rest of the
unsafe runtime. G-026 stays held as its record states.

**Amended 2026-12-21 (decision 3).** [platforms.yml](../../.github/workflows/platforms.yml) runs what G-139 names on
Windows Server 2025 (x86-64) and macOS 26 (Arm64), at one revision per run, and keeps the records as artifacts. The
workspace tests hold the package graph, the library loaders and the target matrix; the standalone job runs
the pinned package without Rust and compares its identity with Linux's; the benchmark job writes the runtime
record. It runs on request once the repository is public.
