# ADR-0042: What the Theory Track Gates

- Status: accepted
- Date: 2026-08-24
- Supersedes: [ADR-0023](0023-theory-first.md) §3's data-race-freedom gate
- Amends: [design/formal.md](../design/formal.md)

## Problem

[ADR-0023](0023-theory-first.md) §3 scheduled a **machine-checked data-race-freedom
theorem** *before structured concurrency ships*. Structured concurrency shipped in v0.2 —
green threads, fuel preemption, `spawn`/`scope`, channels, Trio failure semantics — under
test, in the corpus, on both backends. No mechanization exists. There is no Lean project,
no `.lean` file, and **Wizzy Core is referenced in five documents and written down in
none**.

[CONTRIBUTING.md](../../CONTRIBUTING.md) forbids exactly this shape: a decision is
superseded, never contradicted. The rebalancing happened in fact and was never recorded.

ADR-0023's own revisit clause allows it — "if mechanization effort measurably starves
implementation progress, the theory track's *sequencing* (not its existence) gets
rebalanced" — but that is not what happened, and saying it was would be the comfortable
lie. Mechanization starved nothing, because it never began. What happened is plainer and
worse: **the implementation had gates that fire and the theory track had none.** Every
phase of the compiler is held by a corpus that must run, a differential test that must
agree byte for byte, a formatter that must be idempotent. The theory track had a schedule.
A schedule is not a gate, and nothing was watching it.

There is a second defect underneath, and it is the one that matters. The gate was not
merely missed — it was **out of order**. A theorem is a statement *about an artifact*. The
DRF theorem is about Wizzy Core, and Wizzy Core does not exist, so the gate asked for a
proof about something unspecified. It could not have been met in the order it was written,
by anyone, at any effort. The thing that is actually late is not the proof. It is the
calculus.

## Decision

**1. Wizzy Core is a release gate, and it gates v0.3.** The written calculus — syntax,
typing, operational semantics, the capture-set effect discipline, the mode vocabulary —
lands before the capability runtime does. It needs no proof assistant. It is what
[ADR-0023](0023-theory-first.md) §1(a)'s *"formally specified"* means on its own, before
any word about proof, and it is the cheapest item on the track.

It must cover **what has shipped**, not what is planned: values and `let`/`var`, `inout`
paths and COW, capture-set effects, pattern matching, `spawn`/`scope`/channels, and
resources. A calculus that does not cover the shipped surface grounds no claim about it,
which is the position the language is in today.

**2. No theorem gates a release.** Mechanization is a track, sequenced after the calculus,
ordered by what each theorem protects rather than by which version ships next. The DRF
gate in ADR-0023 §3 is superseded — not weakened in place, removed and replaced by this
rule. [ADR-0029](0029-marked-core.md) already made this move for its own two theorems and
gave the reason ("a Lean mechanization is not that kind of evidence"); this generalises it
rather than leaving one ADR quietly exempt.

**3. Every guarantee names its evidence class where it is claimed.** Four classes:

| Class | Means |
| --- | --- |
| `specified` | stated precisely in Wizzy Core; no proof claimed |
| `argued` | a paper proof, in the ADR or design note that claims it |
| `mechanized` | Lean, in this repository, breaking the build when the core drifts |
| `assumed` | an axiom of some other proof, with the reason it is one |

The theorem table in [formal.md](../design/formal.md) carries a status column, and any ADR
or spec chapter claiming a guarantee names the class in the sentence that claims it. A
guarantee stated without its class is the same defect as a `uses` clause that lies, and
gets the same treatment: it is wrong, and it is fixed where it is written.

This is the gate that replaces the one being removed. It does not fire at a release
boundary — it fires on every sentence, which is why it will actually fire. What was
missing was never proof effort; it was any check at all between "we intend to prove this"
and "this is proven".

## Rationale

Three answers were on the table.

**Hold the gate and start Lean now** — v0.3 blocked on mechanized DRF. Rejected because it
is not executable in the order written: there is no calculus to mechanize a theorem about,
so the first months of that effort would be writing Wizzy Core anyway, with the release
held behind a proof about a document still being drafted. Decision 1 is that work, named
honestly and sequenced first.

**Demote every theory gate and keep the track as aspiration.** Rejected. It is the
comfortable answer and it costs the thing that distinguishes this language from a
well-read design document. [ADR-0023](0023-theory-first.md) §1 makes formal specification
the *first* success criterion and states that adoption is not the metric; a track that can
never block anything is a wish, and the corpus already has one of those in the shape of a
schedule nobody checked.

**Write the calculus now, demote the theorems to track items** — taken, with decision 3
added, because the first two alone repeat the original mistake in a smaller font. Moving
the gate from the proof to the calculus is right, but a track with no gate is what got us
here, so the replacement has to be a check that runs continuously and cannot be forgotten
between releases. Naming the evidence class at the point of claim is that check: it is
impossible to overstate a guarantee without writing down which class you are claiming, and
`mechanized` is a word that can be verified against the repository in one command.

The corpus's strongest habit is admitting the honest scope where it would be easier not to
— [ADR-0033](0033-information-flow.md) states its limits up front, [ADR-0034](0034-effect-versioning.md)
says plainly that it catches no behavioural breakage. This is the place that habit is most
tempting to skip, because the alternative is recording that the language's first success
criterion has been unmet since it was written. It has been. Decision 1 is the date it stops
being unmet, and decision 3 is why the next one will not go unnoticed for a version and a
half.

## Consequences

- [formal.md](../design/formal.md)'s "each theorem lands *before or with* the feature it
  guarantees" is no longer the rule. Theorems land in the order the track reaches them; the
  calculus lands before v0.3.
- The DRF theorem is `specified`-then-`argued` as Wizzy Core lands, and `mechanized` when
  the track reaches it. Until then, no document says green threads are proven race-free,
  because they are not.
- Fuel-scheduling bounds — the piece with no academic treatment and therefore the clearest
  contribution — stay on the track. Nothing here demotes the ambition; it removes a
  sequencing claim that could not have been honoured and replaces it with one that can.

## Revisit if

Wizzy Core is written and mechanization still has not started a version later — at which
point the honest reading is that the track is aspiration, and it should be recorded as
aspiration rather than carried as a plan. Or: a guarantee ships whose class nobody can
name, which would mean decision 3 is not the check it claims to be.
