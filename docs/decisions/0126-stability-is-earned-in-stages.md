# ADR-0126: Stability is earned in stages

- Status: accepted
- Date: 2026-09-04
- Extends: [ADR-0063](0063-migration-mechanics.md) (the declared baseline and a language
  level replace "one full version" as the freeze point; the one-version error lifetime
  becomes one language level; `wzi migrate` keeps exactly its ordered-steps trigger)
- Extends: [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) (a declared
  internal Foundation language level joins the baseline creators)
- Extends: [ADR-0122](0122-the-freeze-covers-what-compiles.md) (frozen, reserved, and
  neither are scoped per language level)
- Extends: [ADR-0016](0016-corpus-split-and-gates.md) (the self-hosting gate is a declared
  baseline, not a version survived)

- Extended by: [ADR-0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md) (the
  manifest level, toolchain pin, old-level mode, `wzi fix --to` and cross-level policy G-116 names)
- Amended by: [ADR-0160](0160-private-progress-snapshots-preserve-incubation.md)
  (private source-and-evidence progress snapshots do not create a compatibility baseline)
- Amended by: [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (the integrator, not the owner, holds the Foundation language level)
- Amended by: [ADR-0235](0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md)
  (the repository goes public when a checklist holds, not at Gate 2)

## Problem

Owner decision D18 in the [source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) is
"Use staged stability. Keep the repository private through focused incubation; declare an
internal Foundation Baseline; self-host; then open the repository and ship the first
polished public preview together." Its section 3 opens with the sentence this record
makes law: "Wizzy will not jump from 'every commit is fair game' to 'eternal
compatibility' in one ceremony."

The current law has one freeze point, and it is one nobody can reach.
[ADR-0016](0016-corpus-split-and-gates.md) says "self-hosting gates on the memory model
surviving one full stable version." [ADR-0063](0063-migration-mechanics.md) added, at
lines 48 to 52, "**ROADMAP's v0.4 entry condition gains syntax stability** beside the
memory model." [ROADMAP.md](../../ROADMAP.md) states the combined gate as "Gated on both
the memory model and syntax being closed and stable through one full version, not on a
calendar", and adds that accepting or changing a spelling restarts the interval.

Three facts make that interval unsatisfiable rather than merely unmet:

- There are no versions. [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)
  records that "the repository has no release tags, no published toolchain, and no
  versioned acceptance program", so "one full version" has no clock to run on. The
  [retained rehearsal evidence](../../generated/README.md#rehearsal-evidence) drew
  the consequence: "no later full version exists over which stability can be observed",
  and "'stable through one full version' cannot be claimed from elapsed days or passing
  tests."
- Every accepted change restarts it. The same record counts four accepted surface changes
  after the phase-3.5 freeze was declared, the last on 2026-08-31, and D17 schedules six
  more at M1. Under the interval rule, the foundation work this program orders would push
  self-hosting back one version each time it lands.
- An interval measured in unchanged versions is a calendar in disguise.
  [ADR-0122](0122-the-freeze-covers-what-compiles.md) already refused "deciding by schedule
  rather than by program" as "the one thing this project's process exists to prevent", and
  an entry condition that is held by waiting is a schedule.

Two smaller gaps sit beside the big one. ADR-0122 says what a freeze covers but has no
name for the thing that is frozen, so "frozen" means "compiles today" and a later
correction has no unit to be scoped to. And [readiness.md](../launch/readiness.md) has one
launch gate, whose hard blockers mix "contributors can help" with "users should adopt",
which G-004 names as the defect to remove.

## Program

[`generated/selfhost/`](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost) is a compiler-shaped rehearsal, nine
source modules and a test module with 47 tests passing on both backends, that the
[retained rehearsal evidence](../../generated/README.md#rehearsal-evidence) recommends keeping
"as an executable rehearsal" and not turning "into the bootstrap artifact" until the
interval is held. Its own "What remains" list makes the third step "Complete one full
version without a syntax or memory-model change; reset that proving interval if an
accepted record reopens either boundary." That step could never be crossed: the program
of record reopens the surface at M1 by design, and no version exists to complete. The
rehearsal is the accepted program that shows a real artifact waiting on an impossible
condition, and it is the program the language-level rehearsal in G-116 migrates.

## Decision

**Stability is earned in four stages; a compatibility baseline is created only by a
declared language level or a published artifact, never by a commit; and what a baseline
freezes is what compiles at that level.**

**The four stages.**

| Stage | Meaning | Compatibility promise |
| --- | --- | --- |
| Greenfield incubation | The current private tree. Records call it pre-baseline. | None between development commits. Accepted records govern contributors and are superseded by evidence. |
| Foundation and Bootstrap Baseline | The owner declares a tested internal language level once the foundation work and the crucibles hold. Serious first-party code and the production self-hosted compiler begin here. | A pinned project remains reproducibly buildable. Later changes receive supported migration; no silent semantic reinterpretation. |
| Public Preview Baseline | First public repository opening and first promoted, versioned experimental release, after reproducible self-hosting and the release gates. | Patch releases preserve valid source. A breaking preview change occurs only through a named language-level transition with a migration or a targeted error. |
| Wizzy 1.0 | The language has survived external backend, package, interop, multicore, library, and tooling use. | Long-term source compatibility. Incompatible evolution uses an opt-in edition or language level, or a major release. |

**What creates a baseline.** A development commit does not. ADR-0104's list of baseline
creators, "a tag, published artifact, or explicitly versioned acceptance corpus", gains
one entry: an explicitly declared internal Foundation language level. The three creators
are therefore a declared internal level, a published versioned toolchain and acceptance
corpus, and a public release whose compatibility policy says users may depend on it.

**What freezes.** ADR-0122's three places are kept and scoped per language level. A form
that compiles at a baseline has its spelling and meaning frozen for that level. A reserved
form reserves a landing place and nothing else. A rejected, unreserved form gains meaning
later without breaking a valid program. Adding a reservation after a baseline is a
breaking change of that level and lands only at a language-level transition, which is
what ADR-0122's "major version" now means. Implementation details, IR shapes, optimizer
strategies, compiler module boundaries, scheduler data structures, allocator internals,
and cache architecture never become source-compatibility promises because they existed at
a baseline.

**Migration law.** For every breaking source change after a baseline:

1. A machine-applicable fix is preferred. It is carried by the diagnostic and applied by
   `wzi fix`, as ADR-0063 already says.
2. Where no safe fix exists, the old form becomes a targeted error that names the change
   and the semantic choice. Its lifetime is one language level: it is introduced with the
   level that removes the form and retires with the level after it. This replaces
   ADR-0063's "error for one version".
3. Source never continues compiling while silently acquiring a different meaning.
4. A project names a language level in its manifest and pins a verifiable toolchain.
5. The current compiler supports at least the current and the immediately preceding
   public preview language level.
6. A multi-step migration that `wzi fix` cannot express safely earns a dedicated ordered
   `wzi migrate` transaction. That is exactly the trigger ADR-0063 names in its Revisit-if
   (lines 74 to 78): "a migration is needed whose steps depend on each other". Nothing
   else reaches for `wzi migrate`.

**When serious code is written.** Now: design crucibles, examples, benchmarks, and
disposable experiments. After the Foundation Baseline: the production self-hosted
compiler, first-party tools, durable libraries, serious backend projects, and Wizard's OS
userland work meant to survive. After the Public Preview Baseline: third parties may rely
on the published preview compatibility policy. After 1.0: source written for a supported
edition stays supported across 1.x.

**The three gates.** The single launch gate is replaced by three, each with its own
checklist in [readiness.md](../launch/readiness.md): Gate 1, the Foundation and
Bootstrap Baseline ([anchor](../launch/readiness.md#gate-1-foundation-and-bootstrap-baseline),
milestone M3); Gate 2, the public preview
([anchor](../launch/readiness.md#gate-2-public-preview), milestone M5); and Gate 3, 1.0
stability ([anchor](../launch/readiness.md#gate-3-10-stability), milestone M7). Repository
visibility and the first promoted release happen together at Gate 2 as one coordinated
change, so there is no dead public repository phase; their checklists stay distinct so no
item means both "contributors can help" and "users should adopt". Each gate declaration is
an immutable record naming the commit, toolchain, language level, corpus, evidence status,
known limitations, and migration policy.

**No issue ledger before publication.** The source program's section 13 asks for "one
issue per P0 change" and section 14 for "a dependency-linked issue/milestone graph". The
owner decided otherwise: no issue tracker and no issue ledger exist until the repository
is published at Gate 2. The milestone tables in [ROADMAP.md](../../ROADMAP.md) carry every
change item with its dependencies, record, and acceptance, and a test keeps that complete.

## Rejected

- The one-version interval of ADR-0016, ADR-0063, and ROADMAP: it has no clock, because no
  version exists; every accepted change restarts it, so the foundation work the program
  orders would defer self-hosting indefinitely; and an interval held by waiting is a
  schedule, which ADR-0122 already refused as a way of deciding.
- A calendar freeze at v0.3, the 2026-08-25 syntax plan's deadline table
  ("Now to v0.3, cheapest window";
  "v0.4 self-hosting, hard freeze"): the freeze it declared on 2026-08-25 was reopened four
  times by accepted records within a week, which is the evidence that a date freezes
  nothing. A baseline is declared when its checklist holds at one commit, not when a
  version label arrives.
- Eternal compatibility from the first public tag: it makes the preview carry a 1.0
  promise without 1.0 evidence, so either the preview cannot correct itself or the promise
  is broken. The preview promises patch-level source compatibility and named level
  transitions, and nothing more.
- A baseline at every commit: refused by ADR-0104 already. Compatibility is a relation
  between observable versions, and a commit no user can obtain observes nothing.
- One launch gate that is both the contributor gate and the adoption gate: its checklist
  cannot say which of its items blocks which audience, so a waiver on one reads as a
  waiver on the other.

## Interactions

- Memory: the memory half of the old gate was the memory model surviving a version. It
  now closes when Gate 1's checklist holds, and the memory model's observable rules are
  frozen at the baseline level while allocator internals and scheduler data structures are
  not.
- Effects: a public `uses` clause is a compatibility ceiling
  ([ADR-0080](0080-uses-projects-nominal-captures.md)), and effect-aware versioning
  ([ADR-0034](0034-effect-versioning.md)) operates within a level. A frozen form's effect
  meaning changes only through a level transition under the migration law.
- Authority: `Caps` and every capability operation freeze once a program compiles with
  them at a baseline, and not before. The manifest and its authority diff are per-release
  facts that the migration law does not alter.
- Concurrency: actors and `Shared<T>` arrive after the preview
  ([ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)), so at Gate 1
  and Gate 2 their forms are reserved landing sites, not frozen forms.
- Tooling: a manifest language level, a toolchain pin, an old-level parser and checker
  mode, `wzi fix` migrations, `wzi migrate` for ordered steps only, a cross-level package
  interoperability policy, and a compatibility corpus are the executable form of this
  record (G-116). Compatibility is a system the compiler runs, not release-note etiquette.
- Native and component boundaries: package, bytecode
  ([ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)), query protocol
  ([ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md)), lockfile,
  component, and native ABI compatibility are versioned separately from the source
  language level and are never tied to it by accident.
- Self-hosting: the Foundation Baseline is the point where the production compiler begins
  ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)); the fixed point
  is an input to Gate 2. The compiler's own source pins a language level, so every level
  transition migrates the compiler, and the G-116 rehearsal is that migration performed
  once before anyone depends on it.

## Migration status

This record defines the stages. It lands in greenfield incubation (pre-baseline), and
every change before Gate 1 stays under [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)
and [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md): no migration
epoch, no targeted error with a level lifetime, and no `wzi migrate`. No pinned project
exists, so no project experiences anything.

## Acceptance

Readiness has three gates and keeps its linked anchors, plus research gate: the language-level rehearsal,
G-116, at milestone M3 (migrate the self-hosted compiler or a corpus of similar size
through a rehearsed synthetic breaking change, transactionally).

## Rationale

A promise is only as strong as the thing it is measured against, and "one full version"
was measured against nothing. Naming the freeze point as a declared level makes the
promise a fact with a date and a commit, which is the same move ADR-0104 made for
migration epochs: compatibility is a relation between observable artifacts, so the
artifact has to exist first.

Four stages rather than two is what lets each promise be exactly as strong as its
evidence. The Foundation Baseline is strong enough to write a compiler on and weak enough
to correct without a public transition. The preview is strong enough for third parties to
try and explicitly not strong enough for production. 1.0 is claimed only after the
language has survived the uses listed in the table, which is the evidence-bound rule of
[ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) applied to the
compatibility promise itself.

The prior art points the same way. Rust reached its 1.0 promise by way of a long
pre-1.0 period of breaking releases with tooling, and evolves incompatibly afterwards only
through opt-in editions every compiler keeps supporting; Go's 1.0 compatibility promise
was made once and has held because it was made late; Python's 2-to-3 transition is the
record of what a breaking change without a migration mechanism costs. Language levels
with a supported-window rule (law 5) and an ordered migration transaction (law 6) are the
mechanisms those histories recommend, and law 2's bounded error lifetime keeps the
compiler from accreting every past spelling as ADR-0063 intended.

Leaving the interval rule in place was the cheapest alternative and the most expensive
one: the rehearsal already sits idle behind it, and D17's six changes would have reset it
again. Declaring a level is one more step at Gate 1; waiting for a version that cannot
exist is an unbounded one.

## Revisit if

- An external artifact is depended on before a declared baseline: a distributed
  toolchain, a published package, or a tagged corpus that someone outside the repository
  built on. That artifact defines a baseline this record did not declare, and the answer
  is a declared level covering it, never a silent reinterpretation of its programs.
- The G-116 rehearsal cannot migrate the self-hosted compiler through a synthetic level
  transition using laws 1, 2, and 6 alone. That would show the migration law is missing a
  mechanism, and the missing mechanism is then its own record.
- The supported window in law 5 proves wrong in public: a preview transition that strands
  pinned projects, or a window so wide the compiler carries dead levels. The first public
  compatibility transition is the evidence, and it reopens the number, not the staging.

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** The stage table's "The owner declares a tested internal language level" now reads as follows. The integrator named in [docs/lanes.md](../lanes.md) holds that level when it holds Gate 1, on the terms ADR-0218 sets, and the gate record names the level. The level, the baseline it creates and the baseline's promise are unchanged. The owner may overturn the holding by a record.

**Amended 2026-12-07 by [ADR-0235](0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md).** The stage table's Public Preview Baseline row and "The three gates" no longer join visibility to the release. The repository, its packages and the site become public when ADR-0235's checklist holds; the first promoted release follows Gate 2. "No issue ledger before publication" ends when the repository is public.

**Amended 2026-12-19 by [ADR-0239](0239-seven-corrections-close-the-gate-1-audit.md).** `compiler/` was written before the baseline as the compiler crucible and is pinned to level `2026`; from the Gate 1 record on it is owed supported migration like any other project.
