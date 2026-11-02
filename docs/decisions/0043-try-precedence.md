# ADR-0043: `try` Binds at the Unary Level

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0004](0004-try-prefix-errors.md)

## Problem

[ADR-0004](0004-try-prefix-errors.md) took `try` in prefix position so that scanning the
left edge of a function shows every failure point. It also took Swift's scoping rule: one
`try` covers its **entire operand expression**. Those two came from different languages and
do not fit together.

Swift's `try` is a **marker**. It changes no value; it permits throwing calls anywhere in
the expression, so covering the whole expression is correct — `try a() + b()` is legal
Swift with one `try` for two throwing calls. Rust's `?` is an **unwrap**. It transforms one
value at one position, so attaching to a single subexpression is correct.

Wizzy's `try` unwraps, like `?`, and scopes like a marker. The result is that a `try`
reaches past operators that bind more tightly than the one it is an operand of:

```wzi
try parse(a) + parse(b)      // is try (parse(a) + parse(b))
x + try parse(b) + c         // is x + try (parse(b) + c)
```

[07 — Errors](../spec/07-errors.md) printed the first line as its worked example while the
compiler rejected it, which is how the mismatch was found
([the generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md)). The second shape was
written down nowhere.

The reach is entirely dead space. No binary operator in Wizzy accepts a `Result` on either
side: arithmetic is numeric, comparison yields `Bool`, and `??` unwraps an `Option`. Every
program the greedy rule captures past an operator already fails to compile.

## Decision

**`try` is a prefix operator at the unary level.** It binds tighter than every binary
operator and looser than every postfix operator (`.`, `?.`, `()`, `[]`).

```wzi
try conn.open().read().parse()     // a chain is postfix: marked once, unchanged
try parse(a) + try parse(b)        // two fallible operations, two marks
x + try parse(b) + c               // reads as written
```

`error[try-scope]` retires. A `try` whose operand is not a `Result` draws the ordinary
mismatch, pointing at the operand.

Everything else in [ADR-0004](0004-try-prefix-errors.md) stands: the prefix spelling, the
restricted production (the operand begins on the same line as `try`), the error-type rule,
and the requirement that the enclosing function return `Result`.

Two questions this raises are decided **no**:

- **`try` does not distribute** over the fallible subexpressions of a larger expression.
  Distribution would hide failure points, which is the property the prefix form was chosen
  to expose, and it would need a rule for a `Result` that was meant as a value inside the
  scope — a new concept bought for one convenience.
- **No parse-level refusal.** Swift additionally rejects `try` to the right of a
  non-assignment operator. That rule exists to protect whole-expression scoping. With `try`
  at the unary level there is nothing to protect: `a && try f()` is unambiguous and useful.

## Rationale

The alternatives were: keep the greedy rule and teach it with a dedicated diagnostic;
distribute; or adopt Swift's parse-level refusal on top of the greedy rule.

Keeping it was the shipped position, and it cost a rule that needed two worked examples and
its own error code to explain, in exchange for reach that no working program uses. The
diagnostic was written and is being deleted by this record, which is the correct outcome
for a diagnostic that exists to explain an arbitrary rule.

Distribution is the largest of the three and buys the least. It turns `try` from an
operator into a scope, and a scope must say what happens to a `Result` deliberately held as
a value inside it. It also inverts ADR-0004's stated purpose: with distribution, a line
containing three fallible calls carries one mark, and which calls can fail is no longer
visible.

The parse-level refusal is strictly clearer than the greedy rule it guards, and irrelevant
once the guard is unnecessary. It costs an expressible form (`a && try f()`) for a rule that
the unary level already makes unnecessary.

The chosen rule is Rust's `?` scoping with the prefix spelling ADR-0004 wanted. Every claim
[07 — Errors](../spec/07-errors.md) makes for the prefix form survives it: a chain still
marks once, because postfix binds tighter; `try` still appears at the left edge of a
statement. `"try try try"` on one line now occurs exactly when two fallible operations are
genuinely being combined, which is information rather than noise.

Migration cost is zero. Every program affected by the change is one that does not compile
today.

## Revisit if

A program is found where the unary level forces parentheses that the whole-expression rule
would not have — that is, a case where a `try` operand genuinely spans an operator and the
result is still a `Result`. This requires an operator that produces a `Result`, which
[ADR-0021](0021-calls-and-constants.md) forbids, so the evidence would arrive with a
proposal to change that first.
