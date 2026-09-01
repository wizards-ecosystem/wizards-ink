# Proposal: Split Loop Syntax by Intent

Status: implemented by `docs/decisions/0117-one-spelling-per-loop-intent.md`. The ADR and
v0.1 specification are authoritative.

## Goal

Replace the overloaded non-iteration forms of `for` with one clear spelling for each loop
intent:

```wzi
for item in items {
    use(item)
}

while condition {
    work()
}

loop {
    let message = receive()
    if message.is_done() { break }
    handle(message)
}
```

The source-language rule should be:

- `for pattern in iterable { ... }` performs iteration.
- `while condition { ... }` checks a `Bool` before each pass.
- `loop { ... }` repeats until control exits from inside the body.

This is a replacement, not an alias expansion:

- `for condition { ... }` is no longer accepted as clean source.
- `for { ... }` is no longer accepted as clean source.
- `while` and `loop` have exactly one valid shape each.
- `do while` is not added.

## Why This Fits Wizzy

Wizzy should optimize for source that is obvious to humans and predictable for agents,
not for the smallest possible keyword count. The three loop headers communicate three
different intentions at the point a reader encounters them:

- `for` answers what values are traversed.
- `while` answers what condition permits another pass.
- `loop` says there is no entry condition and the exit is inside.

There remains one loop mechanism inside the compiler. The surface gives each control-flow
intent one spelling, while checking, ownership, cleanup, scheduling, and execution share a
neutral internal representation.

This avoids the permanent style fork created by aliases. There should never be two clean
ways to spell a condition loop or two clean ways to spell an infinite loop.

## Exact Semantics

All three forms remain statements evaluating to `()`.

- Conditions are exactly `Bool`; Wizzy has no truthiness.
- Conditions do not require parentheses, matching `if condition { ... }`.
- `break` exits the nearest enclosing loop and carries no value.
- `continue` targets the nearest enclosing loop:
  - iteration advances to the next element;
  - `while` rechecks its condition;
  - `loop` starts its next pass.
- There are no loop labels or `break value` in this change.
- `while let` is not added. Pattern-driven repetition remains a separate evidence-gated
  question.
- `do`, `trait`, `impl`, and the other permanently shut words remain reserved. Only
  `while` and `loop` move out of the shut ledger.

## Repository Reconciliation

The repository is pre-release and has no downstream Wizzy applications, so the accepted
proposal should reconcile its source directly:

```text
for condition { ... }  ->  while condition { ... }
for { ... }            ->  loop { ... }
```

The compiler should not recognize, relabel, or migrate either old form. They fall outside
the grammar because `for` has only its iteration production. Iteration syntax remains
unchanged.

The current examples, generated programs, self-host sources, fixtures, and catalogue
metadata contain roughly fifty non-iteration `for` headers. Migrate all of them in the
same change so the repository demonstrates only the canonical surface.

## Decision Work Before Implementation

Create a superseding ADR before changing accepted syntax. It must:

1. Supersede ADR-0019's one-keyword decision.
2. Amend the loop portion of ADR-0061.
3. Amend ADR-0056 by spending `while` and `loop` while leaving `do` shut.
4. State that this is a readability and intent-clarity change, not new expressive power.
5. Compare representative programs before and after:
   - insertion sort condition loops;
   - generated parser and lexer loops;
   - channel/sentinel loops;
   - sliding-window drains, without claiming the keyword change fixes their separate
     `Option` and unused-result friction.
6. Preserve the existing rules for unit-valued loops, plain jumps, scoping, ownership,
   cleanup, effects, fuel, cancellation, and backend agreement.

Suggested ADR thesis:

> Wizzy has one canonical spelling per loop intent: `for` iterates, `while` conditionally
> repeats, and `loop` repeats until an internal exit. They elaborate to one shared loop
> mechanism. The former condition and empty `for` forms are invalid syntax, not aliases
> or compatibility forms.

## Compiler Work

### Syntax and formatting

- Add distinct `While` and `Loop` keyword tokens and remove those words from `Reserved`.
- Give each form a dedicated parser:
  - `for` must parse an iteration pattern, `in`, an iterable expression, and a block;
  - `while` must parse one condition expression and a block;
  - `loop` must parse a block immediately.
- Do not promote the current generic recovery parser unchanged. It would incorrectly
  accept `while {}` and `loop condition {}`.
- Do not add parser branches or fix-its for old `for` forms; the ordinary iteration
  production rejects a missing `in`.
- Format the three forms canonically while preserving comments and the syntax tree.
- Retire the `one-loop` explanation and explain malformed current `while` and `loop`
  shapes.

Primary files include:

- `crates/wizc/src/syntax/token.rs`
- `crates/wizc/src/syntax/kind.rs`
- `crates/wizc/src/syntax/parser.rs`
- `crates/wizc/src/lower.rs`
- `crates/wizc/src/fmt/mod.rs`
- `crates/wizc/src/explain.rs`

### Semantic representation

Rename the source-biased `StmtKind::For(ForLoop)` representation to a neutral loop model,
for example:

```text
StmtKind::Loop(LoopKind)

LoopKind::Iter { ... }
LoopKind::While { condition, body }
LoopKind::Infinite { body }
```

This is a mechanical internal cleanup, not three runtime mechanisms. Update every
exhaustive visitor, including inference, linear ownership, effects, escape analysis,
determinism, REPL traversal, the interpreter, VM compilation, and Core surface indexing.

The existing `While` and `Infinite` variants already implement the necessary runtime
behavior. The main semantic work is honest naming and exhaustive migration, not new
control flow.

### Formal model

Fix the existing Formal Core inconsistency as part of this work. It currently labels the
lowered `While` and `Infinite` variants as recovery-only even though accepted
`for condition` and `for {}` programs use and execute them.

- Define explicit elaboration for iteration, pre-test, and infinite loops.
- Define `continue`, `break`, cleanup, and loop-back fuel behavior for each.
- Replace recovery-only loop keys in `docs/formal/core-index.md` with shipped construct
  keys and indexed fixtures.
- Keep the Core representation independent of surface keyword spelling.

### Documentation

After the ADR is accepted, update at least:

- `AGENTS.md`
- `docs/vision.md`
- `ROADMAP.md`
- `docs/decisions/README.md`
- `docs/spec/01-lexical.md`
- `docs/spec/04-expressions-and-control-flow.md`
- `docs/spec/06-pattern-matching.md`
- `docs/spec/phase-3.5-syntax-freeze.md` with a supersession note rather than rewriting
  historical evidence
- `docs/formal/core.md`
- `docs/formal/core-index.md`
- `docs/research/foundation-law-matrix.md`
- generated catalogue descriptions that currently name condition-form or infinite `for`

## Required Tests

Add or update coverage for all of the following:

- Lexer vocabulary: `while` and `loop` are keywords; `do` remains reserved.
- Clean parsing and lowering of all three canonical forms.
- Rejection of `for condition`, bare `for`, `while {}`, and `loop condition {}`; the
  former `for` shapes must not have compatibility-only parser branches or fix-its.
- `while` requires `Bool` and evaluates its condition before the first pass.
- `continue` rechecks a `while` condition and restarts an infinite `loop`.
- Nested `break` and `continue` target the nearest loop.
- Resource cleanup and inout writeback agree on fallthrough, `continue`, `break`, return,
  failed `try`, panic, cancellation, and termination.
- Effect, authority, escape, and determinism queries see loop conditions and bodies in the
  correct order.
- Interpreter, VM, and native execution agree.
- Every true back-edge remains fuel-counted and cancellation-preemptible.
- Formatter output is canonical, idempotent, comment-safe, and syntax-preserving.
- REPL, LSP, MCP, diagnostic explanation, and fix-it tests remain coherent.
- The complete acceptance and generated corpus uses only canonical loop syntax.
- Formal Core indexing remains exhaustive.

Before committing, run:

```text
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

Also run the strongest existing corpus, differential-backend, formatter, documentation,
and self-host checks relevant to changed files.

## Non-Goals

This proposal does not add:

- permanent aliases for the old `for` forms;
- required parentheses around conditions;
- `do while`;
- `while let` or another pattern-loop form;
- labeled loops;
- loop expressions or `break value`;
- a new bytecode operation or runtime mechanism.

## Completion Criteria

This work is complete only when:

1. The superseding ADR and normative docs unambiguously define the split.
2. Only `for pattern in`, `while condition`, and `loop` compile cleanly.
3. Old forms are outside the grammar and receive no compatibility treatment.
4. The entire repository uses the canonical syntax.
5. Formal Core covers every shipped loop form honestly.
6. Formatting, clippy, tests, corpus execution, and backend agreement are clean.
