# ADR-0205: The corpus runner holds the rehearsal and the fixes

- Status: accepted
- Date: 2026-11-15
- Amends: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) in what keeps the
  rehearsal checked, [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) in what
  tests its migration, and [ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md) in
  where `wzi fix` writes the `uses ambient` fix; by its note of 2026-11-16,
  [ADR-0056](0056-reserved-ledger.md) in where `no-path-colons`'s fix is machine-applicable
- Amended by: [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (the dependency's owner writes `uses ambient` by hand)

## Problem

Two accepted records name test files that the test cut of 2026-11-14 deleted. ADR-0127 says
`crates/wizc/tests/selfhost.rs` keeps the self-hosting rehearsal checking clean, canonical and
passing its own tests, and calls it today's rehearsal gate. ADR-0136 says `wzi fix` removes a
redundant `as` clause and touches no deliberate rename, and the M1 record cited three deleted test
files for it. A gate that names a missing file is no gate, and Gate 1 asks for both: the rehearsal
compiles and runs, and the six D17 changes are migration-tested.

## Program

[generated/selfhost/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost), a ten-module compiler for a small language with
49 `test` blocks, and the fix programs in
[crates/wizc/tests/programs/fixits/](../../crates/wizc/tests/programs/fixits/), each an old form
such as `import std.random as random` beside the source `wzi fix` makes of it.

## Decision

The corpus runner, `crates/wizc/tests/corpus.rs`, is the gate for both. A directory under
`generated/` with a `wzi.toml` is a project root: every module must check with no diagnostics,
warnings included, be in canonical format, pass its `test` blocks on the VM, and run `main` to the
output recorded beside the manifest on the VM and the native tier alike. That run replaces
`selfhost.rs` in ADR-0127. A program whose first line is `// fix` is in an old form: it names its
diagnostics inline as a `check-fail` program does, what `wzi fix` makes of it is compared with
`<name>.fixed` beside it, which must then check clean, and a refusal is compared with
`<name>.stderr`. A fix project is a directory with a `wzi.toml` whose `src/main.wzi` starts with
`// fix`. Every machine-applicable fix the compiler offers has one such program, and
`fixits/redundant_alias.wzi` is ADR-0136's migration test: the repeating `as` goes and the rename
stays.

`wzi fix` writes only the root package. Which package owns a module is read from the resolved
package graph. A fix whose edit lands in a module another package owns, such as ADR-0194's
`uses ambient` in a dependency, is not applied: `wzi fix` reports the diagnostic with a note naming
the owning package and exits with failure, and it never writes a dependency or the package cache,
whose contents [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md) holds to their
recorded digests. `fixits/ambient_in_a_dependency/` fixes its root and leaves its path dependency
as it was. The owner fixes the dependency in that package. The transactional commit `wzi fix` writes through is a CLI boundary, so its success and its
rolled-back failure stay one test in `crates/wzi/tests/cli.rs`.

## Rejected

- **Restoring `selfhost.rs` and the fix tests as Rust files.** They restate what the runner already
  does for every other program, and the suite is kept minimal and data-driven.
- **Retargeting the two sentences to the evidence tag.** ADR-0174 allows that for a citation, but
  these are gates: a test at an earlier revision is not evidence at the candidate
  ([ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md)).
- **Applying a dependency's fix where it is a path dependency.** A path dependency is still another
  package with its own lock entry; writing it from the importer leaves the lock stale and makes the
  rule depend on how the dependency was resolved.
- **Running the commit through the corpus runner.** The commit lives in the `wzi` binary, which the
  compiler library's tests cannot reach without a second runner.

## Interactions

- **Memory, effects, authority, concurrency:** none.
- **Tooling:** `wzi fix` gains a fixture per machine-applicable fix and stops at the root package;
  the runner gains one mode and project roots.
- **Native and component boundaries:** the project run compares the native tier with the VM on
  `main`, as for every `run` program.
- **Self-hosting:** the rehearsal is checked on every workspace test run again.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes
meaning and no pinned project is affected.

## Acceptance

`cargo test -p wizc --test corpus` and `cargo test -p wzi --test cli`.

## Rationale

The runner already holds every other shipped program to exactly the standard both records state,
so naming it keeps one mechanism for one job, and a fixture beside its expected output reads as the
fix it pins.

## Revisit if

The rehearsal grows a dependency or a `main` that needs host authority the simulation driver does
not give, or a fix spans files in a way a single-file fixture cannot show.

**Amended 2026-11-16.** The fix tool's contract is explicit and enforced. After the fixes settle and before anything is staged, `wzi fix` checks the fixed tree again and refuses the commit, writing nothing (`fix-left-an-error`), when a root module shows an error that the original did not show on the same token; a token a fix rewrote counts as new, and tokens are matched through a shortest edit script over their kinds, so an error the file already had stays allowed wherever the fixes moved it. A fix-it is machine-applicable only where its position makes it certain. `no-path-colons` writes `.` where `::` stands flush between two path segments, unless the first is the name an argument or a list element starts with, which may be a label or a key, and writes `:` where `::` stands before a binding's type, as in `fn add(a::Int)`; elsewhere it only suggests `.`, which narrows [ADR-0056](0056-reserved-ledger.md)'s "carries a machine-applicable `.`". `no-semicolons` removes a `;` unattended only where nothing but a comment or a `}` follows it on its line. The canonical-name pass renames only names the root package declares: a non-canonical name another package declares is reported as withheld, with its owning package, as a machine fix in that package's module is, and the root's own fixes still apply. A fix project's fixed modules must check clean, and its dependencies may show only the diagnostics whose fixes were withheld. A program's opening comment lines may seed the files and directories its run sees, which is how the backend crucible's `main` publishes. A run fails when it runs fewer `test` blocks than its sources declare; those blocks run on the VM only, and `main` on the VM and the native tier. The commit's success stays the test in `crates/wzi/tests/cli.rs`; its rolled-back failure is a unit test in `crates/wzi/src/edit.rs` that injects a fault after one destination is installed, because no failure outside the process reaches the commit after staging.

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** "The owner fixes the dependency in that package" means the owner writes `uses ambient` by hand. [ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md) checks ambient authority at a public function of a non-root package, so the owner, checking that package as the root, sees no `ambient-across-boundary`, and no tool applies the fix there; the withheld report an importer's `wzi fix` prints names the diagnostic, the module and the owning package, and `fixits/ambient_in_a_dependency/withheld.stderr` is that fix's fixture.
