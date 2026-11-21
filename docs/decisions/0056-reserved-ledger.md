# ADR-0056: The Reserved Ledger — Words and Characters
- Amended by: [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) (`binding` is spent in item-head position; `borrow` reads `read`) and [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) (`supervise` is spent)

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (`deterministic` leaves the claimed list and is an ordinary name again)
- Date: 2026-08-25
- Amends: [ADR-0018](0018-research-pass-refinements.md)
- Amended by: [ADR-0091](0091-raw-strings-are-a-word-prefix.md), which spends the word
  `raw` in the string-prefix position and no character;
  [ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md), which
  explicitly resolves the `where` and `@nosuspend` conflicts without reopening either;
  [ADR-0081](0081-opaque-types-seal-construction.md) and
  [ADR-0083](0083-one-runtime-driver.md), which claim `opaque` and `deterministic`;
  [ADR-0117](0117-one-spelling-per-loop-intent.md), which spends `while` and `loop`
- Amended by: [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md), which spends
  `interface` and `conform` on explicit interfaces, moving them into the lexer at M1
- Amended by: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md), which claims `~`, `^`, `<<`, and `>>` and spends `&` and `|` in
  binary-expression position under this record's own Revisit-if
- Amended by: [ADR-0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md), whose
  note of 2026-11-16 makes `no-path-colons`'s `.` machine-applicable only where `::` stands
  as a path separator, and `:` where it stands before a binding's type

## Problem

A reserved word is a name taken from users. Seventeen were held, each for one of three
reasons, and only one of those reasons was ever examined.

No document accounted for a single reserved **character**, and a character is a name taken
from users in exactly the same way. `@`, `#`, `$`, `~`, `^`, `\` and the backtick were all
refused with one generic sentence — *"`@` is not part of Wizzy's syntax"* — which reserves
nothing and teaches nothing. `::` was held with the note "reserved (unused in v0.1)" and
answered `let x = std::io` with "expected a newline to end the statement", naming neither
the token nor the fix.

Two related items had the same shape: block comments were refused by a chapter with no ADR
behind it, and `while`, `do` and `loop` were shut by
[ADR-0019](0019-one-loop.md) without the general principle being stated.

## Decision

**Every reserved word and every reserved character is accounted for under one of three
headings, and nothing sits outside them.**

### Words

| Reason | Words |
| --- | --- |
| **Claimed** — an ADR will spend it | `actor`, `shared`, `query`, `fip`, `component`, `requires`, `ensures`, `spec`, `opaque`, `deterministic` |
| **Spent** — an ADR took it | `raw`, in the string-prefix position only ([ADR-0091](0091-raw-strings-are-a-word-prefix.md)); `while`, `loop` ([ADR-0117](0117-one-spelling-per-loop-intent.md)); `interface`, `conform` ([ADR-0133](0133-an-interface-is-conformed-to-explicitly.md)) |
| **Shut permanently** — held to give a good error | `do`, `trait`, `impl`, `unsafe`, `extern`, **`where`**, **`defer`** |
| **Unexamined** | — none |

`where` and `defer` join the shut row. `defer` is closed by
[ADR-0025](0025-resource-cleanup.md)'s scope-based cleanup, which makes a `resource`
binding its own cleanup. `where` formerly conflicted with ADR-0036's refinement syntax;
[ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md) resolves that conflict in
favour of `requires`/`ensures` clauses.

`as` is spent — [ADR-0052](0052-imports-name-their-binding.md) and
[ADR-0055](0055-naming-is-checked.md).

### Characters

| Reason | Characters |
| --- | --- |
| **Spent** | `.` `?.` `???` `&` `&&` `\|\|` `!` `+` `-` `*` `/` `%` and their `op=` forms · `==` `!=` `<` `<=` `>` `>=` · `??` · `=` `=>` `->` `,` `:` `_` · `()` `[]` `{}` `<>` · `"` `"""` · `//` `///` · `..` `..=` · `\|` (or-patterns) |
| **Shut permanently** | `::` `;` `/*` `*/` `@` `#` `$` `'` `` ` `` `~` `^` `<<` `>>` · `\` outside a string |
| **Unexamined** | — none |

**The punctuation set is closed.** Nothing is held in reserve, and every shut character
carries the error it can give rather than a generic refusal.

### What this settles

- **`::` never becomes Wizzy syntax.** Paths, qualified variants and field access all use
  `.`, and there is no second path separator to learn. `error[no-path-colons]` carries a
  machine-applicable `.`.
- **Block comments never exist.** `//` is the whole story; `///` documents. This removes a
  nesting rule, a second comment shape for the formatter, and the inline hazard
  `f(/* count */ 1)`, which has no canonical placement.
- **Bitwise operations are functions**, not operators: `n.bit_and(m)`, `n.bit_or(m)`,
  `n.bit_xor(m)`, `n.bit_not()`, `n.shl(k)`, `n.shr(k)`.

## Rationale

A permanently shut word or character is not a loss: it produces a direct teaching error
instead of saying "unknown identifier". ADR-0117 later supplied corpus evidence strong
enough to spend `while` and `loop`; `do` remains shut because no accepted loop form uses it.
That evidence-bearing amendment is the intended cost of reopening this ledger.

The characters resolved themselves once two facts were noticed. `&` is the caller-side
`inout` marker and `|` is the or-pattern separator, so bitwise `&` and `|` were impossible
before the question was asked. `>>` collides with nested generics (`List<List<Int>>`), the
classic C++ parse problem. With those out, bitwise cannot be punctuation in Wizzy at all —
and [ADR-0021](0021-calls-and-constants.md) already holds that operators are built-in and
never run user code, so nothing is lost by making them functions that UFCS reads well.

After that, no scheduled feature needs a character: attributes are refused outright
([ADR-0047](0047-diagnostics-are-answerable.md)), `Char` is refused
([ADR-0057](0057-strings-count-characters.md)), interpolation is `{}`, tagged strings use
identifier prefixes, and verification uses words. So the unexamined column empties rather
than being emptied by fiat. Raw strings, refused here on
[ADR-0044](0044-multi-line-strings.md)'s authority, were later reopened by
[ADR-0091](0091-raw-strings-are-a-word-prefix.md) — and they took the word `raw` in that
same identifier-prefix position rather than a character, which is why the punctuation set
is still closed.

Holding one or two characters as claimed-against-the-unforeseen was considered and refused.
A claimed character produces a vaguer error than a shut one — "reserved for a future
version" instead of "write this instead" — and buys an option that
[ADR-0041](0041-evidence-source.md) says should be taken on evidence anyway. If a future
feature needs a character, taking one back is a superseding ADR with an argument, which is
the correct cost.

## Revisit if

A feature is designed that genuinely needs new punctuation and cannot be spelled with a word
or a function. The superseding ADR names the character, moves it from the shut row, and
explains what its error no longer teaches.

**Amended 2026-11-09.** [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) spends `binding` in the position that begins an item, as `raw` is spent before a string, so `binding` stays an ordinary identifier elsewhere. [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) spends `supervise` as a word. The `borrow` that [ADR-0128](0128-there-are-two-foreign-boundaries.md)'s sketch writes before a parameter type reads `read`, the language's own mode. Two entries in the tables above were already out of date and stay as written, since this record carries later spendings in its `Amended by` lines and not in its tables: `opaque` was spent by [ADR-0081](0081-opaque-types-seal-construction.md), and `~`, `^`, `<<` and `>>` are operators under [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md).
