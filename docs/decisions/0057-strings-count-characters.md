# ADR-0057: Strings Count Characters

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0018](0018-research-pass-refinements.md) (String slices),
  [ADR-0028](0028-stdlib-scope.md)
- Amended by: [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)

## Problem

`String.len()` counts **bytes**. `chars()` returns a `List<String>` of one-character
strings, so `s.len()` and `s.chars().len()` disagree — silently, and only for text that is
not ASCII. That is the classic trap, and a compiler indexes characters constantly.

`s[i]` is already refused. But `s[a..b]` **slices**, and its bounds are bytes, matching the
byte `len` — so a byte slice can split a multi-byte character and produce invalid text.

## Decision

**Every position in a `String` is a character. Bytes appear only in functions that say
so.**

- **`len()` counts characters.** `s.len()` and `s.chars().len()` always agree. ADR-0104
  closed the planned error transition before the first release because no byte-semantic
  compatibility baseline existed.
- A **character is a Unicode code point**. This is stated, not inherited.
- **`byte_count()`** is the byte length.
- **`s[a..b]` is removed.** Brackets index `List` and `Map` only, one unit system each.
  String slicing is named: **`slice(range)`** by characters, **`byte_slice(range)`** by
  bytes. `byte_slice` panics on a boundary that splits a character.
- **`s[i]` stays refused.** Character indexing would be O(n) per access, so a loop over
  positions would be O(n²). `chars()` once, then index the list, is O(1) per access and is
  what a tokenizer should write.
- The eventual `len()` on a `String` is **O(n)**, and documented as such.
- **There is no `Char` type.** A character is a one-character `String`.

## Rationale

The split in the field is by kind of language, not by taste. Systems languages give `len`
to bytes — Rust, Go — and high-level languages give it to characters and make bytes say so
— Swift, Elixir, Python. JavaScript gives it to UTF-16 code units and is widely regarded as
the wrong answer. Wizzy is decisively the second kind: value semantics, effects, no manual
memory.

There is also an argument internal to Wizzy. `len` already means *how many of the thing this
is made of*: `xs.len()` is elements, `m.len()` is entries. A `String` is made of characters.
Bytes are an encoding detail, and encoding details get explicit names.

Removing `s[a..b]` rather than converting it to characters is the stricter of the two
options and was chosen deliberately. Converting it would have kept the familiar spelling and
kept a bracket whose units a reader must remember — which is the same trap the `len` change
exists to remove, moved one position over. With slicing named, no bracket in Wizzy ever has
ambiguous units.

A `Char` type was refused. Elixir is the precedent: it has no character type, and
`String.graphemes/1` returns a list of binaries — exactly Wizzy's `chars()`. A `Char` would
spend a new primitive, a new literal syntax, the single-quote character that
[ADR-0056](0056-reserved-ledger.md) shuts, and it would force the type system to answer
"code point or grapheme?", where both answers are wrong some of the time. A tokenizer reads
fine without it: `if c == "("`, `match c { "(" => ... }`.

Code points rather than grapheme clusters is the honest v0.1 answer: stable across Unicode
versions, no tables to ship, no version-dependent behaviour. Graphemes are more correct for
humans and cost all three.

Both changes would be **semantic breaks with no safe automatic fix** against a released
byte-semantic language — a rewrite tool cannot know which call site meant bytes. No such
release existed, so [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) closes
the migration without manufacturing a compatibility epoch. A released change of this kind
would still follow [ADR-0063](0063-migration-mechanics.md).

## Revisit if

Text handling needs grapheme clusters — user-facing cursor movement, truncation for display,
or width calculation. The answer is a `graphemes()` function beside `chars()`, not a change
to what `len` counts, because moving `len` twice would be worse than either position.
