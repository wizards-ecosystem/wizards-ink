# ADR-0054: Boolean Operators Stay Punctuation

- Status: accepted
- Date: 2026-08-25

## Problem

Everything in Wizzy that decides whether code runs is a word — `if`, `for`, `match`, `try`,
`scope`, `spawn`. Everything written as punctuation evaluates both of its operands —
`+`, `==`, `??`.

`&&` and `||` are the exception. They short-circuit, so they *are* control flow: they
decide whether the right side runs at all. Written as ordinary binary operators, they teach
the wrong mental model of when that happens.

Zig moved to `and`/`or` for exactly this reason, and cited a second: it frees `&` and `|`
for bitwise operators. Python and Ruby agree. Rust, Go, Swift and C inherit the punctuation
from C rather than argue for it.

The corpus uses `&&` twice and `||` never, so this was close to free to change today and
never again.

## Decision

**`&&`, `||` and `!` stay as they are.** Wizzy's rule that control flow is spelled with
words has one stated exception, and this is it.

```wzi
if p > 0 && p < 65536 { Ok(p) } else { Err(ConfigError.BadPort(text)) }
while j > 0 && list[j - 1] > list[j] { swap(list, j, j - 1) }
if !done && (retries < 3 || urgent) { attempt() }
```

Two consequences are recorded so they are not rediscovered:

- **`&` and `|` are unavailable for bitwise operators.** `&` is the caller-side `inout`
  marker ([ADR-0003](0003-value-semantics-inout.md)) and `|` is the or-pattern separator,
  so both were already spent before this decision. Bitwise operations are functions —
  see [ADR-0056](0056-reserved-ledger.md).
- The word/punctuation correspondence is a strong tendency, not a law. Any future
  discussion that appeals to it has to account for this entry.

## Rationale

The argument for `and`/`or` is genuine and was weighed on its merits, not dismissed. It
lost to familiarity, which is a real usability score and the one criterion where the
C-family spelling wins outright: `&&` is read without thought by essentially every
programmer who would try Wizzy, and the mental-model gain is subtle enough that most
readers never notice it was available.

Zig's second argument — freeing `&` and `|` — turned out not to apply. Both characters were
already spent on `inout` and or-patterns, so switching to `and`/`or` would have freed
nothing. That removed half the case before it was weighed.

`not` was refused separately even in the option that took `and`/`or`. `!` is unary, does not
short-circuit, and evaluates its operand unconditionally, so the control-flow argument does
not reach it — and `if not done` reads worse than `if !done` in the position it appears
most.

Accepting both spellings and formatting to one — the resolution used for line continuation
in [ADR-0053](0053-line-continuation.md) — was not offered here and should not be. There,
two spellings of one layout are erased by the formatter. Here they would be two spellings
of one operator, visible in every file until formatted, for no gain.

## Revisit if

Bitwise operators are wanted badly enough that the function spelling is the reported
obstacle, *and* a way is found to free `&` and `|`. Both conditions are needed: without the
second, changing `&&` to `and` buys only the mental model, which was already judged
insufficient.
