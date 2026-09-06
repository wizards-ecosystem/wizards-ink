# ADR-0138: Line separators and fillers are hidden characters

- Status: accepted
- Date: 2026-09-06
- Amends: [ADR-0124](0124-source-is-what-it-renders.md) (the closed set gains six code
  points; the rule, the diagnostic, and the fix-its are unchanged)

## Problem

[ADR-0124](0124-source-is-what-it-renders.md) refuses a character that renders as nothing
or reorders the text around it, and closes the set at the bidirectional controls, the soft
hyphen, the zero-width space, the word joiner, the four invisible operators, and a stray
byte-order mark. The [2026-09-03 audit handoff](../research/archive/audit-handoff-2026-09-03.md)
asked whether "renders as nothing" also covers six code points the set omits:

- `U+2028` LINE SEPARATOR and `U+2029` PARAGRAPH SEPARATOR, Unicode categories Zl and Zp.
  Many viewers and editors render them as a line break; the lexer treats them as ordinary
  characters inside a comment or a literal. A comment that carries one therefore reads as
  two lines to a reviewer while it lexes as one, which is exactly the disagreement between
  reading and lexing that ADR-0124 exists to refuse.
- `U+115F` and `U+1160`, the Hangul choseong and jungseong fillers, `U+3164` HANGUL
  FILLER, and `U+FFA0` HALFWIDTH HANGUL FILLER. Each renders as a blank glyph or as
  nothing, and each is a Default_Ignorable_Code_Point, so `"admin"` and a literal with a
  filler between two of its letters look identical and compare unequal.

Nothing in the repository contains any of the six, and no accepted program needs one. The
question is only whether the set is complete for the two classes ADR-0124 named.

## Program

The lexer's own test, `a_hidden_character_is_refused_wherever_it_sits` in
[crates/wizc/src/syntax/lexer.rs](../../crates/wizc/src/syntax/lexer.rs), is the program:
it writes a comment, a plain string, and a raw string carrying a hidden character and
expects `error[hidden-character]` in each position. This record adds one case for each of
the two new classes to that test. The corpus, the rehearsal, and every fixture lex
unchanged, because none of them contains one of the six.

## Decision

**The closed set of ADR-0124 gains six code points: `U+2028`, `U+2029`, `U+115F`,
`U+1160`, `U+3164`, and `U+FFA0`.** Each is refused wherever it sits, in a comment, a doc
comment, a plain string, a raw string, or between tokens, with the same
`hidden-character` diagnostic, the same machine-applicable `\u{...}` fix-it in a plain
string, and the same removal offer in a comment. The line and paragraph separators are
described as rendering as a line break; the fillers as rendering as nothing. The set stays
closed: this record names exactly these six and nothing else.

## Rejected

- **Leaving the six out.** Their rendering depends on the viewer, which is the ambiguity
  the rule refuses, and a Korean-looking blank inside a literal is the same spoof as a
  zero-width space with a different code point.
- **Refusing every Default_Ignorable_Code_Point.** The property also covers the
  zero-width joiner and non-joiner, which Persian and Arabic text and emoji sequences need
  inside string literals, and the variation selectors that choose an emoji presentation.
  A closed list of what renders as nothing in a code review is the right scope; a
  property that includes legitimate text is not.
- **Making the lexer treat `U+2028` and `U+2029` as newlines.** That would make the lexer
  agree with the viewers that break on them and disagree with the ones that do not, so the
  disagreement would move rather than end.

## Interactions

- Memory: none.
- Effects: none.
- Authority: none directly; the class exists because authority is read off the source by
  people, and a literal that reads as one thing and lexes as another is a laundering path.
- Concurrency: none.
- Tooling: the diagnostic, its fix-its, and `wzi explain hidden-character` are unchanged in
  shape; the formatter never sees a refused character.
- Native and component boundaries: none.
- Self-hosting: none; the rehearsal contains none of the six.

## Migration status

Pre-baseline, under [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md): no
accepted program changes meaning, so no migration epoch is needed. A program that carries
one of the six is refused with the existing diagnostic and, in a plain string, the
existing escape fix-it. A pinned project experiences nothing.

## Acceptance

`a_hidden_character_is_refused_wherever_it_sits` covers a line separator in a comment and
a filler in a string; [spec/01](../spec/01-lexical.md) lists the six beside the earlier
set; `wzi fmt --check` over the accepted corpora stays clean.

## Rationale

ADR-0124 drew its set from the characters that make source read differently from how it
lexes, and stopped at the ones its own audit had met. The six named here are the remaining
members of the two classes it named, taken from the categories Zl and Zp and from the
Default_Ignorable_Code_Point property, which is where the earlier set's soft hyphen, word
joiner, and invisible operators also come from. Extending by exactly these six keeps the
rule what it was and keeps the set small enough to read.

## Revisit if

A program needs one of the six unescaped in a literal and the `\u{...}` escape is
unacceptable for it, for example a fixture of Korean text that uses fillers deliberately.
The superseding record narrows the set with that program attached; the rule itself does
not reopen.
