# ADR-0183: The subtraction gate runs both ways, and the thesis can lose

- Status: accepted
- Date: 2026-11-02
- Amended by: [ADR-0245](0245-public-copy-presents-wizzy-as-finished-with-no-disclaimers.md) (the
  vision page keeps the bet and its tests and no longer lists expected losses)
- Extends: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (the feature
  subtraction rubric now reads shipped constructs too, and the vision page states a bet)

## Problem

Wizzy's subtraction gate asks one question of a proposal: if Wizzy never ships this, does its reason
to exist materially weaken? It works going forward. The refused and deferred lists are real, and M1's
six forms each came with programs. Nothing asks the same question of what already shipped, so a
construct that stops earning its place stays until someone happens to look.

Someone looked on 2026-11-02, and the constructs that had passed the gate did not all hold up:
`scope deterministic` had 0 corpus programs and took 16% of the checker, `for inout` had 2 of 1,111
`for` loops, and `Data` had no program that wrote it. The owner's concern was the north star:
"leaning towards one simple, lean way to do things where reasonable, while still providing the power
and efficiency needed for bigger programs."

The thesis has a matching gap. It lists goods: power, speed, safety, correctness, security,
concurrency and toolability. A list of goods cannot fail, so it cannot say which designs to refuse
and it cannot be wrong.

## Program

The corpus itself: the programs under [examples/](../../examples/),
[evals/leetcode/problems/](../../evals/leetcode/problems/) and
[generated/selfhost/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost). Counting what they use is what showed the three
constructs above, and the same count stays available at every sitting.

## Decision

**The gate runs both ways, and the thesis is accompanied by a bet that can lose.** A new construct
names what it removes, or says why nothing can go. At each weekly sitting, shipped constructs answer
the same closing question, starting with those no accepted program uses, and a "no" opens a removal
record. [The vision page](../vision.md#the-bet) states one bet in plain words, the losses Wizzy
expects, and what would prove the bet wrong. Losses are published beside wins, as comparisons on a
named machine under [ADR-0176](0176-performance-numbers-are-information-not-doors.md). No number
decides the bet.

## Rejected

- **Keep the gate forward only.** Each past reversal was defensible alone, and that is how languages
  grow. It leaves removal to chance.
- **A numeric budget**, such as a keyword count or a ceiling on checker lines. A count cannot tell a
  construct that earns its weight from one that does not, and the owner rejected strict metrics in
  language design. [ADR-0176](0176-performance-numbers-are-information-not-doors.md) records why for
  performance, and the same reason holds here.
- **A review only at each milestone.** Milestones are months apart, and a construct gets harder to
  remove the longer programs depend on it.
- **A longer thesis.** A thesis with more goods in it still cannot lose.

## Interactions

- Memory, effects, authority, concurrency: none. The rule decides what gets proposed, not what a
  program means.
- Tooling: none. The count needs no new query, because `wzi` and the corpus already answer it.
- Native and component boundaries: none.
- Self-hosting: none.

## Migration status

This changes a process, so no pinned project notices it. A removal the sitting opens is its own
record, under the staged stability policy of
[ADR-0126](0126-stability-is-earned-in-stages.md).

## Acceptance

This is a rule for people, so no test runs it. G-003 owns the gate. Its first results are
[ADR-0175](0175-five-cuts-give-each-job-one-spelling.md),
[ADR-0181](0181-for-inout-leaves-the-language.md) and
[ADR-0182](0182-scope-deterministic-leaves-the-language.md).

## Rationale

Languages do remove what stopped earning its place, and they say why. Zig removed `usingnamespace`
and its `async` keywords, and its
[0.15.1 release notes](https://ziglang.org/download/0.15.1/release-notes.html) give the reasoning.
Scala 3 [dropped `do-while`](https://docs.scala-lang.org/scala3/reference/dropped-features/do-while.html)
as rare and expressible with `while`. Rob Pike
[reports the same direction](https://commandcenter.blogspot.com/2012/06/less-is-exponentially-more.html)
for Go: "less can be more", and also that you cannot take out everything, which is why the closing
question decides rather than a count.

The bet follows [Goose](https://github.com/aardappel/goose), another young value-semantics language,
which states one hypothesis, predicts where it will lose and publishes the losses. That is more use
to a designer than a list of goods, because it says what evidence to look for. Wizzy's own evidence
rule already names a reproducible measurement and a failing representative program as what reopens an
identity choice, and the bet points that rule at the claim that matters most.

## Revisit if

Sittings repeatedly find nothing to remove while additions keep coming, which would mean the question
has stopped biting, or removals start breaking pinned projects faster than the migration policy can
carry them.
