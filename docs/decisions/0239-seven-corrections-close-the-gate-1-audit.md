# ADR-0239: Seven corrections close the Gate 1 audit

- Status: accepted
- Date: 2026-12-19
- Amends: [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  in items 2, 6 and 7 (which host a run counts on, and which machine builds and which installs),
  [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) in the fuzz manifest its Acceptance
  cites, [ADR-0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md) in what its
  rehearsal covers, [ADR-0126](0126-stability-is-earned-in-stages.md) in how its stage table reads
  for code written before the baseline, the stability and install boxes of
  [Gate 1](../launch/readiness.md#gate-1-foundation-and-bootstrap-baseline), row G-121 of
  [ROADMAP.md](../../ROADMAP.md), and the milestone row of
  [CONTRIBUTING.md](../../CONTRIBUTING.md#checks-run-in-tiers)
- Reaffirms: [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) (a timing counts
  only on the quiet laptop), [ADR-0176](0176-performance-numbers-are-information-not-doors.md)
  (a number opens and closes nothing)

## Problem

An audit of Gate 1 on 2026-12-19, read against the tree at `1e5515edb`, found seven places where a
box or an Acceptance cannot be met as written.

- ADR-0218 holds a milestone on runs "on the reference host ADR-0171 names" and says "nothing is
  ever built on the desktop". Since 2026-12-19 builds and the night run in the desktop's Linux
  environment, and the laptop has no C toolchain.
- Gate 1's install box sends one session to build from source on the laptop and a second to
  install the laptop's binary. The laptop cannot build today.
- The same box asks for "a clean checkout of the candidate SHA", and the repository is private.
- ADR-0213's Acceptance cites "the nightly fuzz manifest that includes `backend_differential`".
  That target left the tree on 2026-12-12.
- The box "Serious first-party Wizzy code begins only after this record lands" is false:
  [`compiler/`](../../compiler/) is about 85,000 lines of Wizzy and
  [ADR-0220](0220-the-wizzy-compiler-is-a-package-measured-against-stage-0-by-dump.md)
  names it the production compiler.
- ADR-0217's Acceptance asks for a rehearsal "over every Wizzy source of the repository".
  `scripts/rehearse_migration.py` migrates `compiler/` only, and a source with no package file has
  no level to migrate.
- G-121 sits in the M3 table. Its acceptance ends "a Lean 4 development of the first three laws
  follows M4", and [ADR-0234](0234-mechanised-proof-waits-for-core-and-covers-only-the-public-laws.md)
  starts the theory track when Core stops moving at M4, so the row cannot hold at M3.

## Program

Gate 1 is the program, as it was for ADR-0218. The checked case for item 5 is
[a_string_has_no_byte_count.wzi](../../crates/wizc/tests/programs/levels/rehearsal/a_string_has_no_byte_count.wzi):
a source with no package file, read at the rehearsal level, is refused with `byte-count-at-level`.

## Decision

1. **A correctness run counts on either Linux build host, and its record names the host.** A
   landing check, a night, a bootstrap, a comparison of generations and a sweep show the same thing
   on the laptop and in the desktop's Linux environment, because none of them reads a clock. The
   record names the machine, the toolchain and the revision. A timing is different: it counts only
   on the quiet laptop, as ADR-0171 says, and a timing taken anywhere else is reported with its
   host and its load and compared with nothing.
2. **One session builds from source, and a second installs on a machine that built nothing.** The
   install box no longer names which machine does which. One session, in a clean home directory on
   a Linux build host, builds `wzi` from source as CONTRIBUTING.md says. A second session, on a
   machine that built nothing at the candidate revision, installs the release binary the first
   host built, checks it against its recorded SHA-256 and builds nothing. The second machine
   exists to run the artifact away from where it was built, which is what the box was for.
3. **A session reaches a private candidate through a bundle.** While the repository is private, a
   session that must make "a clean checkout of the candidate SHA" is given a `git bundle` of that
   revision and nothing else of the project. It clones the bundle. No credential reaches a
   session.
4. **The fuzz manifest is the night's, with the targets that exist.** ADR-0213's Acceptance reads
   as the night's fuzz manifest over the targets in [fuzz/](../../fuzz/README.md) at the
   candidate. What `backend_differential` checked is checked by the corpus on both engines, the
   engine-settings sweep, the replay of recorded schedules on native code and the generated
   differential samples, and the Gate 1 record says so.
5. **The rehearsal migrates every package, and a loose source meets the targeted error.** A level
   belongs to a package (ADR-0217), so the rehearsal runs over every package of the repository
   that checks at the current level, with `compiler/` the largest. A source with no package file
   has no level: it follows the toolchain, and its half of the transition law is the targeted
   error the program above pins. Gate 1's "disposable copy of the candidate corpus" means those
   packages. `wzi fix --to` gains no meaning for a single file and no command takes a level.
6. **Code written before the baseline is owed migration from the baseline on.** `compiler/` was
   written before the baseline as the compiler crucible, under
   [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md): a row starts on its
   design and holds on its evidence. It is pinned to level `2026`, so from the Gate 1 record on it
   is owed supported migration like any other project. The box now says that. G-112 still holds
   only after G-111.
7. **G-121 is a standing row.** Like G-029, G-092, G-110 and G-120 it stays `open` with its stages
   named. Its stage before the preview is the `argued` cases and their adversarial matrices in
   [docs/formal/arguments.md](../formal/arguments.md), which the Gate 1 record cites. The Lean
   development follows M4 and T5 follows G-093, and neither gates a milestone.

The runs a gate's own boxes name and the night does not make are run once at the candidate by the
integrator and cited beside the night: the corpus and rehearsal-level jobs, the comparison suite,
the two migration rehearsals, the 1,000,000-line measurement and the release build. The night gains
no job for them.

## Rejected

- **Wait for the laptop.** Every correctness box would wait on a machine that adds nothing to a
  run that reads no clock.
- **Give the fresh session a credential.** A token in a clean environment is a secret in a
  transcript that is retained and later published.
- **Restore `backend_differential`.** It ran about two executions a second and could not finish
  inside a night. The generators it drove are swept at full speed by
  [differential.rs](../../crates/wizc/tests/differential.rs), and the corpus compares native code
  with the VM on every program.
- **Migrate loose files, or let a check name a level.** Either gives a source with no package file
  a level, which ADR-0217 refuses, and rehearses a transition no user would meet: a loose file
  meets a new level the day the toolchain's current level moves, as an error with its fix named.
- **Call `compiler/` something other than first-party code.** It is the production compiler. The
  honest change is to the box.
- **Hold G-121 at M3 on the argued cases alone.** Its acceptance names work that follows M4.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries:** none. No program
  changes meaning.
- **Tooling:** `scripts/rehearse_migration.py` runs over every package. No other tool changes.
- **Self-hosting:** `compiler/` is a rehearsed package and is owed migration from the baseline.
- **Claims:** a timing is still published only with its machine, and the Gate 1 record states
  which host ran each check.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project
exists before the baseline this record helps to hold.

## Acceptance

The Gate 1 record names the host of every run, cites the bundle each session cloned, lists the
packages the rehearsal migrated and the ones it left out with the reason, and cites the night's
fuzz manifest. The boxes of Gate 1 carry the readings of items 2 and 6.

## Rationale

Reproducible-builds practice separates what a build shows from where it ran: a result that does not
depend on the machine is evidence from any machine that names itself, and only a measurement needs
a controlled host. Rust's editions and Go's `go` directive both attach the language version to the
package, and both leave a file outside a package on the toolchain's default, which is the rule
item 5 keeps.

## Revisit if

- A correctness run gives different results on the two hosts.
- A real transition changes a form that many sources with no package file use, and the targeted
  error proves too little help.
- People from outside the project become available for the install sessions.

**Amended 2026-12-22 (item 1).** A GitHub standard runner is a Linux build host for item 1: `verify.yml` runs the
landing check, the deep checks and every job of the night except the benchmarks there. A night's manifests name the
host, the toolchain and the revision; a run of the other checks names its commit. A night split over runners counts
when every one of its jobs passed at one revision. The rule for timings is unchanged.
