# ADR-0117: One Spelling per Loop Intent

- Status: accepted
- Date: 2026-08-31
- Supersedes: [ADR-0019](0019-one-loop.md)'s one-keyword decision
- Amends: [ADR-0056](0056-reserved-ledger.md) and
  [ADR-0061](0061-loops-and-matching-stand.md)
- Amended by: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) (`while let` is the pre-test intent with a pattern, not a fourth
  spelling)

## Problem

ADR-0019 used `for` for iteration, condition-controlled repetition, and unconditional
repetition. The mechanism is unified, but the first word of a loop no longer tells a
reader which intent follows. The generated corpus reproduced this cost across unrelated
programs rather than in one author's style.

Insertion sort hid its pre-test loops behind the same word as element iteration:

```wzi no-parse
for i < list.len() {
    for j > 0 && list[j - 1] > list[j] {
        (list[j - 1], list[j]) = (list[j], list[j - 1])
        j -= 1
    }
    i += 1
}
```

The intent is visible immediately when condition loops say so:

```wzi
while i < list.len() {
    while j > 0 && list[j - 1] > list[j] {
        (list[j - 1], list[j]) = (list[j], list[j - 1])
        j -= 1
    }
    i += 1
}
```

Generated lexer and parser code mixed condition headers and internal-exit loops:

```wzi no-parse
for scan.at < scan.chars.len() { ... }
for {
    let token = next(parser) ?? break
    consume(parser, token)
}
```

Those roles become explicit without changing their control flow:

```wzi no-parse
while scan.at < scan.chars.len() { ... }
loop {
    let token = next(parser) ?? break
    consume(parser, token)
}
```

Channel/sentinel loops likewise say that their exit is internal:

```wzi no-parse
for {
    let message = receive()
    if message.is_done() { break }
    handle(message)
}
```

```wzi
loop {
    let message = receive()
    if message.is_done() { break }
    handle(message)
}
```

Sliding-window drains showed the same scanning problem twice in one short function. `loop`
makes their internal exits visible. It does not solve their separate `Option` handling or
unused-result friction, and this decision makes no such claim.

```wzi no-parse
for {
    let oldest = candidates.front() ?? break
    if oldest > boundary { break }
    let _ = candidates.pop_front()
}
```

```wzi
loop {
    let oldest = candidates.front() ?? break
    if oldest > boundary { break }
    let _ = candidates.pop_front()
}
```

## Decision

Wizzy has one canonical spelling for each loop intent:

1. `for pattern in iterable { }` performs iteration;
2. `while condition { }` checks one `Bool` before every pass; and
3. `loop { }` repeats until control exits from inside the body.

These are three surface forms of one loop mechanism, not three runtime mechanisms and not
new expressive power. `while` and `loop` move from ADR-0056's permanently shut row to its
spent row. `do` remains permanently shut. There is no `do while`, `while let`, loop label,
loop value, or value-carrying `break`.

All loops remain unit-valued statements. `break` exits and `continue` repeats the nearest
enclosing loop. A `continue` advances iteration, rechecks a `while` condition, or begins the
next `loop` pass. Existing scoping, ownership, inout writeback, structural cleanup, effect,
authority, escape, determinism, fuel, cancellation, and backend-agreement rules apply
unchanged to the shared lowered loop representation.

The former `for condition { }` and `for { }` forms are outside the grammar, not aliases or
compatibility forms. The parser does not classify them as another loop kind or offer a
migration fix: `for` always follows the iteration production and requires `in`.
`while { }` and `loop condition { }` are malformed rather than alternate spellings.

## Rationale

The new evidence is broad program text: condition loops in insertion sort, generated
lexer/parser loops, graph and queue drains, and sentinel/channel loops all made a reader
inspect the rest of an overloaded header before learning its intent. The split removes
that recurring ambiguity while retaining one internal mechanism and one spelling per job.

Permanent aliases were rejected because they would create a style fork. Required
condition parentheses were rejected because `if` already establishes the unparenthesized
`Bool` convention. `do while` and `while let` were rejected because neither is needed to
express these programs, and the latter reopens pattern-loop design without evidence about
its ownership and mismatch behavior.

The repository is unreleased and has no downstream Wizzy applications, so ADR-0104
requires direct reconciliation rather than a language epoch, compatibility mode, or
obsolete-syntax migration machinery.

## Revisit if

Representative programs show repeated control flow that none of iteration, a pre-test
condition, or an internal exit expresses clearly. A proposal must include ownership,
cleanup, scheduling, and formatting behavior and must not introduce a second clean
spelling for an existing intent.
