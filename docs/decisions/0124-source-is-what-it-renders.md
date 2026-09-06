# ADR-0124: Source Is What It Renders

- Status: accepted
- Date: 2026-09-03
- Amended by: [ADR-0138](0138-line-separators-and-fillers-are-hidden-characters.md) (six more code points)
- Extends: [ADR-0007](0007-comments-doc-comments.md), [ADR-0044](0044-multi-line-strings.md),
  [ADR-0075](0075-naming-grammar-and-semantic-renames.md)

## Problem

Identifiers are ASCII, which closes half of the Trojan Source class
(CVE-2021-42574) by construction: there is no homoglyph identifier to write. The other
half was open. A comment consumed every character to the end of its line, and a string
literal accepted any code point, so all of the following checked clean:

- a comment holding a right-to-left override, so the line renders in a different order
  from the one the compiler reads;
- `"admin"` and `"ad\u{200B}min"`, which render identically on every terminal and in
  every diff viewer, and compare unequal at run time with no diagnostic anywhere.

That matters more here than in most languages, not less. Wizzy's authority story is that
what a program may do is *visible in the source*: a `uses` clause is read by a person
before it is enforced by a machine, and `wzi capabilities` is a report a reviewer reads.
Source that renders differently from how it lexes attacks that premise directly.

## Decision

**A character that renders as nothing, or reorders the text around it, is refused
wherever it sits.** In a comment, a doc comment, a string literal, a raw string, or
between tokens, it is `error[hidden-character]`. The set is closed:

- the nine bidirectional embedding, override and isolate controls, `U+202A` to
  `U+202E` and `U+2066` to `U+2069`;
- the soft hyphen `U+00AD`, the zero-width space `U+200B`, the word joiner `U+2060`, the
  invisible operators `U+2061` to `U+2064`, and a byte-order mark `U+FEFF` anywhere but
  the first position
  of the file, where it is trivia.

The fix follows the place. In a plain string the fix-it is machine-applicable and spells
the character as its `\u{...}` escape, which says the same thing visibly. A raw string
has no escapes, so the diagnostic points at a plain one. In a comment the offer is to
remove it.

**The zero-width joiner and non-joiner are not hidden.** An emoji sequence and a Persian
word are written with them; refusing them would refuse the text. The right-to-left and
left-to-right marks are not hidden either: they shape the direction of neutral
characters without moving anything. A file that needs them is a file about text in those
scripts, and it should be writable.

Raw C0 control characters are handled separately and were already: outside a string they
are `invalid-character`, now named by code point rather than emitted into the message;
inside a string they are content. The diagnostic renderer spells any control character
in the line it quotes as `<U+001B>`, so a file cannot rewrite the terminal that is
reporting on it. That is a rendering rule rather than a language one, and it is recorded
here because the two close the same class from opposite ends.

## Rationale

The alternative is a warning, which is what `rustc` ships. ADR-0047 rules that out: a
warning must be answerable in the language, and the answer to "this character is
hidden" is to write it visibly, which the fix-it does. There is no program that needs a
hidden character to be hidden, so there is nothing for a warning to allow.

Refusing everywhere rather than only in comments and strings is what makes the rule
exhaustive. Between tokens the character was already an error, but a different one
(`invalid-character`), which named the symptom rather than the class.

The closed set follows the one `rustc` uses for bidirectional controls, extended by the
format characters with no visible effect. It deliberately stops short of every
`Cf`-category character, because that category holds the joiners and marks real text
depends on.

## Revisit if

- A program a person actually wrote needs one of the refused characters to be present as
  itself. The likely case is a string about bidirectional text that must contain an
  isolate; the escape spells it, and if that turns out to be unbearable in practice the
  raw-string case is where relief would go.
- Unicode adds a default-ignorable format character that is not in the set. The set is
  closed by enumeration rather than by category on purpose, so it is extended by a new
  entry here, with the character named.
