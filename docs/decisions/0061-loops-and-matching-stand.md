# ADR-0061: The Loop Set and the Matching Set Stand

- Status: accepted
- Date: 2026-08-25
- Amended by: [ADR-0067](0067-set-and-deque.md) (iterable inventory) and
  [ADR-0117](0117-one-spelling-per-loop-intent.md) (one spelling per loop intent)
- Superseded in part by: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) (decision 2: `if let` and `while let` land as the same
  intents)
- Extended by: [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) (answers the matching-set Revisit-if: user interfaces arrive by
  explicit conformance)

## Problem

Two entries reached the syntax slate from
[the generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md), both proposing to widen
control flow.

**The infinite loop reads poorly in scanning code.** A hand-written tokenizer contained five
of these in 230 lines:

```wzi
loop {
    if i >= cs.len() { break }
    let c = cs[i]
}
```

The guard-and-break prologue does what a condition would, one line lower and one indent
deeper.

**Draining a channel is five lines.** Generator B called it *"the most boilerplate in any of
the eight programs"* while noting *"it reads fine"*:

```wzi
loop {
    match inbox.receive() {
        Some(msg) => handle(msg)
        None => break
    }
}
```

[06 — Pattern Matching](../spec/06-pattern-matching.md) names its own reopening condition —
*"sugar is added only if the example corpus shows it earning its complexity"* — and the
corpus now exists, so the condition is live rather than rhetorical.

## Decision

**Both stand. Nothing is added.**

**1. The loop set stays at three intents**: iteration, condition, infinite. ADR-0117
later assigned them the canonical `for`, `while`, and `loop` spellings. No fourth form is
added.

The entry's own diagnosis was wrong and correcting it is most of the finding. It offered a
condition loop as an option, but that control-flow intent already existed. In the current
surface, `while i < cs.len() { }` is exactly what those five loops can say. ADR-0117
changed the intent's spelling on broader readability evidence; it added no control flow.

What remained was a proposal to lint: name the condition form when a `loop { }` opens with
`if cond { break }`. [ADR-0047](0047-diagnostics-are-answerable.md) forecloses it. There is
no way to write *I meant `loop`* — a loop with two exit conditions legitimately wants the
guard — so it cannot be a warning, and it plainly cannot be an error.

**2. There is no `if let` and no `while let`.** `match` with a `_` arm covers the need.
ADR-0117 spends `while` only for a `Bool` condition; it does not decide the mismatch and
ownership behavior of a pattern-driven repetition form.

**3. `Channel` does not become iterable.** `for` iterates `List`, `Map` and `Range`, and
that set is not widened here.

## Rationale

The evidence in both entries is honest about its own weight, and neither reaches the bar
[ADR-0016](0016-corpus-split-and-gates.md) sets. The tokenizer is one program by one author
who already knew the language — the entry itself records the standing as *weak*. The channel
drain came with the generator's own verdict that it reads fine, which is a complaint about
line count, not about expressiveness.

For the loop entry, the useful reading was that it supplied evidence about **which intent
the language leads an author to**, not about missing expressive power. Later corpus
evidence reproduced the scanning cost and led to ADR-0117's spelling change.

For the matching entry, two things had changed since it was filed.
[ADR-0045](0045-never-expressions.md) gives the common non-loop case — the one `if let`
usually earns its keep on — an answer that is not sugar:

```wzi
let cfg = maybe_config ?? return Err(NoConfig)
```

And making `Channel` iterable was the serious alternative: it would make the boilerplate
vanish rather than shorten it, and it is a standard-library change rather than a syntax
one. It was refused because iterability would have to be a compiler-known property of one
more privileged std type — [ADR-0024](0024-derived-traits.md) forbids user-written trait
impls, so no user type could ever join. Adding a fourth privileged iterable to buy five
lines in one program is the wrong trade while the general mechanism is still out of reach.

Recording "keep" as a decision is the point of this entry. Both were live questions with
real evidence behind them, and an absence of change is not the same as a decision not to
change.

## Revisit if

**For loops:** representative programs need a control-flow intent that iteration, a
pre-test condition, and an internal exit cannot express clearly.

**For matching:** user-written trait implementations arrive. At that point iterability
becomes a trait rather than a privilege, `Channel` implements it like anything else, and
this decision is superseded by that mechanism rather than by sugar.
