# ADR-0042: What the Theory Track Gates

- Status: accepted; calculus completeness threshold amended by
  [ADR-0085](0085-the-core-gate-is-an-executable-relation.md)
- Date: 2026-08-24
- Amended by: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md),
  [ADR-0204](0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md),
  [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (decision 4: review, not a test, enforces decision 3)
- Supersedes: [ADR-0023](0023-theory-first.md) §3's data-race-freedom gate
- Amends: [design/formal.md](../design/formal.md)
- Extended by: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (section 3: six evidence classes, canonical in
  [design/formal.md](../design/formal.md))

## Problem

[ADR-0023](0023-theory-first.md) §3 scheduled a **machine-checked data-race-freedom
theorem** — a `mechanized` claim, in the vocabulary decision 3 sets out below — *before
structured concurrency ships*. Structured concurrency shipped in v0.2 —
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

**4. A test enforces decision 3.** Everything above is a rule about prose, and a rule about
prose enforced by whoever remembers is the rule this ADR is replacing, in a smaller font:
"each theorem lands before or with the feature it guarantees" was also a rule, and it went
unnoticed for a version and a half. [`crates/wizc/tests/claims.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/claims.rs) fails the build when a
paragraph in `docs/` uses theorem vocabulary — `mechanized`, `machine-checked`,
`noninterference`, `race-free`, `race freedom`, `deadlock-free`, `deadlock freedom` —
without naming one of the four classes in the same paragraph.

A fifth marker, `cited`, answers a different question: *this sentence is about a result
someone else published*, so Wizzy claims nothing and has no class to name. The corpus is
full of these — the marking recipe is `mechanized` in Agda, LinearActris is `mechanized`
in Coq — and they are the right word for what those papers did. Marking them is better
than the two alternatives: rewording to dodge the vocabulary makes the prose worse and
loses the term of art, and exempting a directory puts a place in the tree where a claim
about Wizzy can sit unchecked. A marker travels with the sentence; a directory does not.
(`docs/research/` keeps its exemption because every sentence in it is a citation, but the
marker is what the rule leans on.)

The word list is short on purpose, and every omission is deliberate. It is the vocabulary
of a `mechanized` claim and nothing else. `sound` names theorems
and appears in citations constantly; `proven` is how one writes "production-proven engine"
and "Go's proven model"; `guarantees` is how one says a compiler checks something. A check
that cries wolf is one people learn to silence, so the list holds only words that cannot be
said by accident. `docs/research/` is exempt: it records what other people published, and a
paper that mechanized something is a fact about that paper.

## Rationale

Three answers were on the table.

**Hold the gate and start Lean now** — v0.3 blocked on a `mechanized` DRF theorem.
Rejected because it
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

The check ships as a **ratchet**. Eighteen paragraphs were written before the rule
existed, and they are recorded per file in `OUTSTANDING` at a number that may only go
down — the test fails if a file gets worse *and* if a file gets better without the number
following, so the list cannot quietly stop shrinking. A claim written from now on fails
immediately, in a file the corpus has never seen or one already on the list, which is the
property that matters: the next person to write that Wizzy is `deadlock-free` gets a
signal, where the last one got nothing for a version and a half.

Recording debt is not the same as excusing it. The eighteen are the corpus's real theorem
claims, which is also the evidence the word list is calibrated right: it is short enough
to have found them and nothing else.

## Revisit if

Wizzy Core is written and mechanization still has not started a version later — at which
point the honest reading is that the track is aspiration, and it should be recorded as
aspiration rather than carried as a plan. Or: a guarantee ships whose class nobody can
name, which would mean decision 3 is not the check it claims to be.

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** Decision 4's test, `crates/wizc/tests/claims.rs`, was retired on 2026-11-14, and AGENTS.md "Docs" forbids its kind: docs never fail a build. Decision 3 is enforced by the docs review at each milestone and release, which checks that every guarantee names its evidence class ([docs/writing.md](../writing.md#what-review-decides)). That is weaker than the test: it runs once a milestone, and nothing fails between reviews.
