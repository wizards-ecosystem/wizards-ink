# ADR-0066: One Symbol, One Job — and When Not To Split

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0056](0056-reserved-ledger.md)
- Amended on 2026-10-10 by [ADR-0156](0156-struct-updates-start-with-the-base.md): the third-job revisit admits `..base` in the first constructor position for the accepted M1 struct update, subject to program and reader validation.

## Problem

[ADR-0056](0056-reserved-ledger.md) accounts for every reserved character under three
headings, but says nothing about characters that are **spent twice**. Reviewing real Wizzy
code raised the question directly: what is `=>` doing that `->` is not, and why learn both?

Auditing the language against that question found the arrows are one case of a general
pattern, and that the pattern needs a rule rather than a case-by-case answer.

## Decision

**A symbol does one job. Where two jobs are genuinely different, they get different
symbols.**

That is why `=>` and `->` both exist and stay:

```wzi
fn grade(ms: Float) -> String {      // `->`: what this function produces
    match ms.to_int() {
        0..=9 => "instant"           // `=>`: what this arm produces
        _ => "glacial"
    }
}
```

A return type is part of a signature — a contract read from outside. A match arm is a
branch result — read from inside. Merging them onto one arrow would put the same mark on a
declaration and on control flow, and it would make a long `match` inside a function harder
to scan, because the arms would carry the same symbol as the enclosing signature.

**The rule yields where splitting would create two near-identical tokens.** `..` keeps two
jobs — a range, and "ignore the remaining fields" — because the alternative was `...`:

```wzi
for i in 0..numbers.len() { }          // a range
match user { User(name: n, ..) => n }  // and the rest, ignored
```

Distinguishing two symbols by one dot reads fine and types wrong, and a distinction the eye
cannot make reliably is worse than a symbol with two jobs the context always separates. The
two never appear in the same position: one is an expression, the other is inside a struct
pattern.

**The qualification, stated so it is not mistaken for an exception:** the rule serves
readability, not symbol accounting. Split when it makes code clearer to read; do not split
when the split itself is the thing that has to be read carefully.

## Rationale

The audit found the language already largely obeys this. `:` is always *this name, this
thing* — a parameter's type, a field's type, an argument's label. `[` is always *reach in
by position* — index and slice — now that [ADR-0065](0065-type-syntax.md) has declined to
make it a map-type bracket and [ADR-0057](0057-strings-count-characters.md) has removed
string slicing. `?` is always *might not be there* — `T?` and `?.` — with `???` distinct
enough as a triple token to read as its own thing.

The alternative for the arrows was unifying on `->`, which has real precedent: OCaml, F#
and Haskell all use one arrow for both match arms and function types. It was refused on the
principle above. Rust makes the same split for the same reason.

The alternative for `..` was `...`, and it was refused on the qualification. This is worth
recording precisely because it looks like an inconsistency and is not: the rule is about
what a reader can see, and one dot of difference is below that threshold.

## Revisit if

A symbol is proposed for a third job, or a new construct wants a symbol already spent. The
question to ask is not "is the context unambiguous to the parser" but "does a reader have
to stop" — and the answer decides whether to spend a new character from
[ADR-0056](0056-reserved-ledger.md)'s shut row or to reuse.
