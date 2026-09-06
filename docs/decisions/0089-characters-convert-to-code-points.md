# ADR-0089: A Character and Its Code Point Convert

- Status: accepted
- Date: 2026-08-29
- Amends: [ADR-0057](0057-strings-count-characters.md), [ADR-0028](0028-stdlib-scope.md)

## Problem

Nothing in Wizzy turns a character into a number or a number into a character. The string
surface is `chars`, `byte_count`, `byte_slice` and the named searches, and none of them
crosses between text and integers.

[01 — Lexical](../spec/01-lexical.md) requires the escape `\u{XXXX}`. Decoding one needs
two conversions: a hex digit to its value, and a value to the character it names. The
[self-hosting rehearsal](../research/archive/pre-bootstrap-readiness-2026-08-29.md) found that the
first can be faked with a match over twenty-two one-character strings and **the second
cannot be expressed at all**, because no operation builds `"A"` from `65`. A Wizzy lexer
therefore cannot implement Wizzy's own lexical specification, which makes this the first
of the two hard blockers on a self-hosted compiler.

The same gap shows up far from the compiler. The graded catalogue records no digit
conversion and no character classification, so every problem that reads a number out of
text writes a twenty-two-arm match or leans on `parse_int` for work `parse_int` does not
do.

## Decision

**Two functions convert between a character and its code point, and nothing else does.**

```wzi
fn code_point(c: String) -> Int          // 65 for "A"
fn character(value: Int) -> String?      // Some("A") for 65
```

- A **character** is what [ADR-0057](0057-strings-count-characters.md) says it is: one
  Unicode code point, held as a one-character `String`. There is still no `Char` type.
- **`code_point` panics** when its argument is not exactly one character, empty included.
  That is a caller-contract violation of the same class as `xs[i]` out of range or
  `byte_slice` splitting a character, and it is discharged by construction at the call
  sites that matter, because they read their characters out of `chars()`.
- **`character` answers `None`** for a negative value, a value above `0x10FFFF`, and a
  surrogate in `0xD800..=0xDFFF`. Those are exactly the values a `\u{...}` escape carries
  out of untrusted text, so this direction answers rather than traps.

```wzi
fn hex_value(digit: String) -> Int? {
    let c = digit.code_point()
    match c {
        48..=57 => Some(c - 48)
        97..=102 => Some(c - 87)
        65..=70 => Some(c - 55)
        _ => None
    }
}
```

## Rationale

The asymmetry between a panic and an `Option` is the whole design, and it is not a
compromise between two tastes. The two directions have different domains. Every
one-character string is a code point, so `code_point` is total on the values its
signature can honestly describe and a violation is a bug in the caller. Most integers are
not characters, and the integers that reach `character` come from parsing input, so
answering is the only behaviour that lets a compiler survive its own source text. Making
both return `Option` would put a `Some` at every site that got its character from
`chars()`, which is nearly all of them; making both panic would hand a hostile input file
the power to kill the compiler reading it, which is the defect
[ADR-0090](0090-integer-arithmetic-answers-on-request.md) exists to close.

`code_points(text) -> List<Int>` beside `chars` was refused. It is a second list-shaped
view of the same text, so it spends a name to buy what `chars().map(code_point)` already
says, and it does nothing for the direction that was actually impossible.

A classification family (`is_digit`, `is_alpha`, `digit_value`) was refused here. Each is
one line over `code_point`, and [ADR-0028](0028-stdlib-scope.md) keeps the trusted core
small and puts breadth in the library ring. What blocked the bootstrap was the conversion,
not the predicates, and the predicates are unwritable only while the conversion is
missing.

`ord` and `chr` were refused as names. They are C's abbreviations, they say nothing to a
reader who has not met them, and [ADR-0055](0055-naming-is-checked.md) has the compiler
enforcing a naming grammar that the rest of the surface spells out: `byte_count`,
`parse_int`, `starts_with`. Under UFCS the chosen names read in both directions:
`c.code_point()` and `value.character()`.

## Revisit if

A program builds long strings from many code points and per-character `character()` plus
`join` is the measured bottleneck. The answer is a bulk `characters(List<Int>) -> String?`
beside these two, not a change to either. Grapheme clusters remain answered by
[ADR-0057](0057-strings-count-characters.md): a `graphemes()` function beside `chars()`,
never a change to what a character is.
