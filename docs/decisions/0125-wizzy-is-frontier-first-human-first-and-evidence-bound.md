# ADR-0125: Wizzy is frontier-first, human-first, and evidence-bound

- Status: accepted
- Amended by: [ADR-0176](0176-performance-numbers-are-information-not-doors.md) (the benchmark gate is a measurement, not a door)
- Date: 2026-09-04
- Supersedes: [ADR-0023](0023-theory-first.md) decision 1 (the success-criteria hierarchy
  and "adoption is welcome, never steering") and the market-share framing in its Problem
- Amends: [ADR-0042](0042-theory-sequencing.md) section 3 (the evidence classes become six)
- Reaffirms: [ADR-0005](0005-colorless-concurrency.md) and
  [ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md) (D08);
  [ADR-0080](0080-uses-projects-nominal-captures.md) (D12)

## Problem

The language has had two stances and one pitch, and none of the three says what the
repository is actually for.

The recorded stance is [ADR-0023](0023-theory-first.md) decision 1, at lines 19 to 24:
Wizzy succeeds if "(a) its core is formally specified and its central guarantees
mechanically proven; (b) programs are maximally readable to humans first, AI second;
(c) every tool works fully for an engineer who never touches AI", and "(d) the design
keeps building on the research frontier. Adoption is welcome, never steering." Its
Problem adds that "Market share against incumbents is not the success metric." Criterion
(a) made a `mechanized` result the first success criterion of the language.
[ADR-0042](0042-theory-sequencing.md) already retreated from that: no theorem gates a
release, the calculus is the gate, and every guarantee names its class where it is
claimed. So the top of the value system has been pointing at a bar the sequencing law
says nothing waits on, and [docs/vision.md](../vision.md) restated the criterion under
its "Theory-first, adoption-agnostic" heading rather than linking it.

The pitch is a different thing again. [README.md](../../README.md) and
[docs/launch/positioning.md](../launch/positioning.md) open with "a programming language
for readable systems software." Readability is real and tested by the acceptance corpus,
but it is not what the compiler spends its effort on, and it is not what the two most
demanding artifacts in the tree demonstrate (see Program). A reader who takes the pitch at
its word expects a tidier Go; a reader who takes ADR-0023 at its word expects a proof
assistant with a formatter. Neither is the language being built.

The third framing was an accident of timing. The 2026-08-23 alignment audit gave the
AI-first compiler row the table's only top mark and said Wizzy had no competition in the
two places practitioners were asking for. [alignment-2026-09-03.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/alignment-2026-09-03.md)
retracted both sentences ten days later, and the retraction was only possible because the
design center had been stated as human-first all along. A stance that had leaned on the
AI narrative would have lost its reason to exist with the retraction.

The owner decided the fork in [the godfile](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md): D01
replaces "theory-first, adoption-agnostic" with frontier-first, human-first,
evidence-bound; D02 fixes the center of gravity in durable backend and userland software
with the Wizard's OS userland first-class but not exclusive; D03 sells technical leverage,
not readability alone. Godfile sections 1, 2, and 4 carry the wording; G-001, G-002,
G-003, G-005, and G-007 carry the work this record binds.

## Program

Two artifacts in this repository are the ones a readability-only story cannot account for.

[benchmarks/memory/README.md](../../benchmarks/memory/README.md) holds seven workloads
measured against a Go reference under a 1.5x gate, with checksums that must agree, a
source-bound schema that records commit, tree, and toolchain, and a rule that a failed gate
is a result rather than something to normalize away. Nothing in that directory is about
how the source reads. It is about whether inferred ownership, copy-on-write, and last-use
analysis deliver speed a programmer did not have to spell.

[generated/selfhost/](../../generated/selfhost/) is a 2,298-line rehearsal of a compiler
front end written in Wizzy, with 47 tests, running on both backends. It exists to find
out whether the language can carry its own compiler, which is a question about power,
modules at scale, and error handling, and only incidentally about readability.

[alignment-2026-09-03.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/alignment-2026-09-03.md) is the third exhibit: the
document that withdrew the position claims and kept the design, which is exactly the
behavior an evidence-bound stance requires and a positioning-led one cannot afford.

## Decision

**Wizzy is a frontier-first, human-first, evidence-bound programming language whose job
is to turn the strongest applicable results from programming-language research into
practical leverage, and whose core promise is that the compiler carries difficult,
mechanically checkable reasoning while the programmer-facing model stays small, useful,
and predictable.** Readability is a non-negotiable constraint on how that power is
delivered, not the reason to choose the language. AI is a beneficiary, not the premise:
human engineers receive the complete language, tooling, diagnostics, and documentation
without any AI system, and rich compiler facts are what leave coding agents less room to
guess. The identity register that classifies each major choice lives in
[docs/vision.md](../vision.md), and the feature subtraction rubric lives in
[docs/vision.md](../vision.md) and [CONTRIBUTING.md](../../CONTRIBUTING.md); this record
does not restate either. The constitution is the following sixteen items, condensed from
godfile section 2, and each is an identity-level commitment revisitable only with evidence
that the current choice materially fails Wizzy's target programs or central guarantees:

1. Frontier-first, evidence-bound: research earns a place only when it improves real
   software; representative programs, security failures, proofs, reproducible
   performance, and implementation experience steer, and popularity does not.
2. Technical leverage first: power, speed, safety, security, concurrency, and strong
   tooling are the product; simpler source is how they are delivered.
3. Broad language, deliberate center: durable backend and userland systems are the
   principal proving ground; the Wizard's OS is a demanding first-class target, not the
   whole identity.
4. Value semantics for ordinary data; reference counting, copy-on-write, borrow
   inference, last-use analysis, and reuse are machinery beneath that contract.
5. No lifetime language in ordinary code; boundary-specific ownership facts may appear
   only in generated native-binding contracts.
6. Acyclic ordinary heap with explicit identity domains; no global cycle collector
   ([ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md)).
7. Structured, colorless concurrency: no `async`, `await`, or source `nosuspend`;
   suspension is inferred, queryable, and checked where a consumer requires
   non-suspension.
8. Simple concurrency in ordinary code: structured tasks, values, moved resources, and
   actors; threads, locks, fences, and atomic reference counting are runtime or
   expert-library concerns ([ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).
9. Expected failure is data and a bug kills a fault domain; a panic never resumes its
   failed stack ([ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)).
10. Authority is compiler-visible and runtime-capable: summaries say what code can
    exercise, capabilities say what an execution may exercise
    ([ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)).
11. Two honest foreign boundaries, and the language never says trusted native code was
    proved safe ([ADR-0128](0128-there-are-two-foreign-boundaries.md)).
12. Progressive self-hosting: Rust is stage 0, and a small foreign substrate may remain
    ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)).
13. The queryable compiler is infrastructure: one semantic engine serves CLI, IDE, CI,
    analysis, documentation, and agents.
14. One user-facing mechanism per job, not one spelling per implementation primitive.
15. Claims name their evidence: `implemented`, `tested`, `specified`, `argued`,
    `mechanized`, and `assumed` are not synonyms, and public wording never outruns the
    strongest retained evidence.
16. Owner-led, evidence-driven evolution before 1.0, as [GOVERNANCE.md](../../GOVERNANCE.md)
    writes it down: open contribution is not design by vote, and a foundational reversal
    requires a failing program, security finding, proof conflict, reproducible
    measurement, or equivalent evidence.

Of ADR-0023, decision 1 is superseded in full. Decisions 2, 4, and 5 stand as amended by
[ADR-0080](0080-uses-projects-nominal-captures.md) and
[ADR-0042](0042-theory-sequencing.md); decision 3 was already superseded by ADR-0042.

ADR-0042 section 3 is amended so that the evidence classes are six, `implemented`,
`tested`, `specified`, `argued`, `mechanized`, and `assumed`, plus the `cited` marker for a
result someone else published. The "Evidence classes" table in
[docs/design/formal.md](../design/formal.md) is the canonical list; ADR-0042's four-row
table is its history. The rule of ADR-0042 is unchanged: the class is named in the
sentence that claims the guarantee, and a claim without a class is wrong where it is
written.

## Owner decisions

Every owner decision in godfile section 4 is carried by exactly one current record or one
dated reaffirmation.

| Decision | Record |
| --- | --- |
| D01 | this record |
| D02 | this record |
| D03 | this record |
| D04 | [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) |
| D05 | [ADR-0128](0128-there-are-two-foreign-boundaries.md) |
| D06 | [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) |
| D07 | [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) |
| D08 | [ADR-0005](0005-colorless-concurrency.md) and [ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md), reaffirmed here |
| D09 | [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) |
| D10 | [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) |
| D11 | [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) |
| D12 | [ADR-0080](0080-uses-projects-nominal-captures.md), reaffirmed here |
| D13 | [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) |
| D14 | [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) |
| D15 | [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| D16 | [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) |
| D17 | [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) |
| D18 | [ADR-0126](0126-stability-is-earned-in-stages.md) |

## Reaffirmed

Two decisions were audited against the godfile and found already to express the chosen
model. Neither adds source syntax, and this record adds none for them.

**D08, colorless suspension** ([ADR-0005](0005-colorless-concurrency.md),
[ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md)). There is no `async`, no
`await`, and no source `nosuspend`. Suspension is an inferred, queryable predicate: a
context that requires non-suspension asks the compiler's derived fact and receives a
diagnostic at the operation that may suspend, and no annotation can assert it. The only
permitted growth is the tooling visibility G-054 names: hover, trace, and profiler
visibility for suspension points, cancellation points, actor queue waits, and native
calls, so that a latency review can answer whether control can leave a place without
changing the source. Colorless does not mean unknowable.

**D12, the public `uses` ceiling** ([ADR-0080](0080-uses-projects-nominal-captures.md)).
A `pub` `uses` clause is a compatibility ceiling, and the inferred capture summary is a
separate fact. `declared` and `inferred` stay separate fields in every user interface,
package manifest, document, and diff; no surface flattens them into one list. Widening a
public ceiling is an interface break. Newly exercising authority the ceiling already
reserved is an audit event, not a source break. Private clauses are exact and equal the
inferred authority projection, with exact fixes. G-053's four package-update transitions
(no change, inferred increase within the ceiling, inferred decrease, ceiling expansion)
are the acceptance shape for the M1 and M2 work that carries this into manifests.

## Rejected

- Keeping "theory-first, adoption-agnostic". Its first success criterion asked for a
  `mechanized` result that [ADR-0042](0042-theory-sequencing.md) had already removed from
  every gate, so the stance named a bar nothing waited on; and its position claims, the
  ones the 2026-08-23 audit built on it, were retracted by
  [alignment-2026-09-03.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/alignment-2026-09-03.md). A stance that has lost
  both its measure and its market position is not a stance.
- "AI-native" positioning. [docs/launch/claims.md](../launch/claims.md) forbids the phrase
  before a published eval set, and the 2026-09-03 audit found forty-one languages built
  for agents to author. It is a transient tool narrative: it describes who types the
  program today, not what the compiler proves about it, and it would make the language's
  reason to exist depend on a landscape that changed in ten days.
- Readability as the pitch. It is a real and tested property, but the two artifacts in
  Program are invisible to it, and a pitch that cannot see the benchmark gate or the
  self-hosting rehearsal is a pitch for a different language.

## Interactions

- Memory: constitution items 4 and 5 fix value semantics and the absence of lifetime
  language as identity; the machinery beneath them is measured by the benchmark gate in
  Program, which is the leverage claim made concrete.
- Effects: unchanged in mechanism. D12 is reaffirmed; ADR-0023 decision 2's capture-set
  core stands as ADR-0080 amended it.
- Authority: constitution item 10 and the D06 and D16 records; this record adds no
  authority mechanism and changes no launch behavior.
- Concurrency: D08 reaffirmed with no new syntax; the ordinary model is item 8, carried
  by [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md).
- Tooling: item 13 makes the queryable compiler infrastructure; G-054's suspension
  visibility is the one permitted growth under D08.
- Native and component boundaries: item 11, carried by
  [ADR-0128](0128-there-are-two-foreign-boundaries.md); the evidence classes this record
  makes canonical are what the foreign-boundary classes are stated in.
- Self-hosting: item 12, carried by
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md); the rehearsal in
  Program is the current evidence.

## Migration status

Pre-baseline. This record changes law, wording, and governance; it changes no source
form, no diagnostic, and no runtime behavior, so under
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) it needs no migration
epoch. There is no pinned project yet, and a project pinned at the Foundation Baseline of
[ADR-0126](0126-stability-is-earned-in-stages.md) experiences nothing from it.

## Acceptance

[crates/wizc/tests/thesis.rs](../../crates/wizc/tests/thesis.rs): the thesis block is
staged from [docs/vision.md](../vision.md) and never restated; the status facts are
single-sourced; the retired phrases ("theory-first", "adoption-agnostic", "readable
systems software", "AI-native", "AI-first") appear bare on no public surface; the identity
register classifies each choice exactly once; and the evidence vocabulary is closed
between [docs/design/formal.md](../design/formal.md) and
[crates/wizc/tests/claims.rs](../../crates/wizc/tests/claims.rs).

## Rationale

The stance had to change because its measure had already changed and nobody had written
down the consequence. ADR-0042 moved the theory gate from the proof to the calculus and
made the per-sentence evidence rule the check that actually fires. Once that was law, the
first success criterion of ADR-0023 was a sentence the sequencing law contradicted, and
[CONTRIBUTING.md](../../CONTRIBUTING.md) forbids exactly that shape: a decision is
superseded, never contradicted. This record is the supersession the 2026-08-24 rebalancing
owed.

Evidence-bound is the part that survives every landscape change. The retraction in the
2026-09-03 audit cost nothing because the design center was never the claim being
retracted; it would have cost the pitch if the pitch had been "AI-native." Naming the
evidence class in every sentence is the same discipline applied to guarantees, and
widening the classes to six is what makes it applicable to the whole of the language
rather than only to theorems: a benchmark row is `tested`, a lowered operation is
`implemented`, a calculus rule is `specified`, and a design that has none of those is
`assumed` and says so.

Frontier-first rather than theory-first because the research is the input, not the
output. A result earns its place when a representative program is better for it, which
is why every record after this one carries a Program section and why the subtraction
rubric asks whether the language's reason to exist weakens without a feature. Human-first
rather than adoption-agnostic because the audience is decided, not deferred: the complete
language works for an engineer who never runs a model, and the same compiler facts that
make that engineer's tools exact are what an agent benefits from. That is the amplifier
reading the 2026-09-03 audit kept, stated as identity instead of as a defense.

Leverage rather than readability as the pitch because the artifacts say so. The benchmark
gate and the self-hosting rehearsal are the two places where the language has been made
to carry weight, and neither is a readability result. Readability stays a constraint
because a language that hides an unpredictable machine behind simple source has
delivered nothing; constitution item 2 is the sentence that keeps the constraint from
becoming the product.

## Revisit if

- A representative program or a retained measurement shows that leverage, not
  readability, is the false story for the center of gravity: that a durable backend or
  userland program written in Wizzy gains its value from how it reads and not from what
  the compiler carries for it. The superseding record must name the program.
- Mechanization effort measurably starves implementation progress, retained from
  ADR-0023: the answer is to rebalance the theory track's sequencing under
  [ADR-0042](0042-theory-sequencing.md), not to reopen the stance.
