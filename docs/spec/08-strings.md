# Wizzy v0.1 Spec, 8. Strings and Interpolation

This chapter defines string literals, interpolation, format specifications, raw strings and
the string operations, and specifies tagged strings for direction only.

Decisions: [ADR-0006 (always-on `{}` + tags)](../decisions/0006-string-interpolation.md),
[ADR-0044 (triple-quoted strings)](../decisions/0044-multi-line-strings.md),
[ADR-0057 (strings count characters)](../decisions/0057-strings-count-characters.md),
[ADR-0089 (code points)](../decisions/0089-characters-convert-to-code-points.md), and
[ADR-0091 (raw strings)](../decisions/0091-raw-strings-are-a-word-prefix.md), with
[ADR-0104 (unreleased migrations)](../decisions/0104-unreleased-semantics-need-no-migration-epoch.md).

Strings interpolate expressions through `{}` holes. The `raw` prefix disables both
interpolation and escapes.

## Always-on interpolation

Every double-quoted string interpolates. There is no `f` prefix to forget:

```wzi
let msg = "Hello {user.name}, you have {count + 1} items"
let lit = "a literal {{brace}}"          // → a literal {brace}
```

- `{expr}` embeds any expression whose type has `Show`; the
  [trait table](10-traits.md#derivation-is-structural) defines which types qualify.
  A generic writes `<T: Show>` to interpolate its parameter.
- `{{` and `}}` are the escapes for literal braces.
- A hole contains a full expression, including **nested string literals, unescaped**
  (the lexer tracks string/hole modes, so quotes need no escaping inside a hole;
  Python 3.12 normalized the same rule for f-strings):

  ```wzi
  let n = "words: {text.split(", ").len()}"
  ```

  Escaping the quote anyway, as `"{f(\"a\")}"`, is a compile error naming the `\`, with
  a fix-it that removes it. It is the habit every interpolation before this one taught,
  so it needs an answer rather than a cascade: a string opened by `\"` is closed by the
  matching `\"`, and the rest of the file lexes as written. Inside a nested string,
  where the author is writing string text again, `\"` stays the ordinary escape it is
  everywhere else, so `"{f("a\"b")}"` is `a"b`.
- Interpolation is compiled to direct concatenation/formatting calls at compile time;
  there is no runtime template parser.

An unescaped `{` that opens a hole whose contents are not an expression is
`error[unparsed-hole]`, reported at the brace with a fix-it that doubles both braces. The
lexer has already read the text after the brace as code, so what the parser then finds
wrong with it is about a program nobody wrote; those complaints go with the reading, and
the one diagnostic that remains names the brace. Source embedded in a string is usually
better written `raw"..."`, which turns holes off entirely.

A string pattern is literal text, so a hole in one is `error[pattern-string-hole]`. In a
match arm such as `"{" => "}"`, the hole is lexically valid and reads the `=>` as part of
its nested string. The arm is then refused once, with `pattern-string-hole` and the
missing `=>`, and the next arm is read as written.

## Multi-line strings

Three quotes delimit a string that may span lines. It is the same interpolating,
escaped string as the one-line form. Spanning lines and suppressing escapes are
independent: the `raw` prefix below composes with both forms.

```wzi
fn usage(version: String) -> String {
    """
    wzi {version}, the Wizzy compiler

    USAGE:
        wzi <command> [args]
    """
}
```

The layout is part of the delimiter contract:

- The opening `"""` is followed immediately by a line ending. That first line ending
  separates syntax from content and is not in the value.
- The closing `"""` is the first non-whitespace text on its line. A comma, closing
  parenthesis, or other surrounding punctuation may follow it.
- The exact spaces-and-tabs prefix before the closer is removed from every nonblank
  content line. A nonblank line with less or different leading whitespace is an error;
  tabs and spaces are not silently treated as interchangeable. Blank lines are exempt,
  and their leading whitespace is not content.
- The line ending immediately before the closer remains content. Thus the example above
  ends in `\n`; place the final text and closer on the same line only by using a one-line
  string instead.
- LF, CRLF, and lone CR in the source all become `\n` in the value.

Escapes, `{{`/`}}`, interpolation holes, and format specifications behave exactly as in
a one-line string. `wzi fmt` treats the opening delimiter, body, and closing delimiter as
one forced-break unit. It may place that unit in formatted surrounding code, but it does
not reflow or reindent the text inside it; line-ending normalization is the sole
content-preserving byte rewrite.

## Raw strings

`raw` immediately before an opening quote turns off escapes and holes
([ADR-0091](../decisions/0091-raw-strings-are-a-word-prefix.md)). Everything between the
delimiters is content:

```wzi
let brace = raw"{"                    // one character
let path = raw"C:\Users\ada"          // no escape processing
let program = raw"""
    fn main() {
        print("hi")
    }
    """
```

- Both forms take the prefix: `raw"..."` and `raw"""..."""`.
- Inside a raw string there are no escapes, no `{}` holes, and no `{{`/`}}` doubling.
  `\`, `{` and `}` are themselves.
- A one-line raw string ends at the next `"` and still may not span lines. A raw `"""`
  string ends at the next `"""`. Neither can contain its own closing delimiter.
- **Rawness turns off escapes and holes; it does not turn off layout.** A raw
  triple-quoted string keeps the whole contract above: the first line ending is not
  content, the closing `"""` starts its line, its indentation is stripped from every
  content line, and LF, CRLF and lone CR all become `\n`.
- `raw` is **not a reserved word**. It is a prefix only when it touches the quote, so
  `let raw = 5` is an ordinary binding. Written with a space, `raw "text"` is
  `error[raw-prefix-touches-quote]` with a machine-applicable fix that removes it.

`raw` is the one string prefix the compiler owns. A tag (below) is a library function that
receives a literal after the lexer has found its holes, so no tag could ever decide not to
look for them.

## Format specifications

A hole may carry a format spec after `:`, written `{expr:spec}`, with the grammar
`[align][sign][0][width][,][.prec][type]`:

```wzi
let line = "{name:<10} {price:.2} {qty:5} {id:08} {ratio:.1%} {mask:x} {n:,}"
```

| Component | Meaning |
| --- | --- |
| `align` | `<` left, `>` right (default for numbers), `^` center; strings default left |
| `sign` | `+`, always show the sign on numbers |
| `0` + `width` | zero-pad to width; bare `width` pads with spaces |
| `,` | thousands separator |
| `.N` | **fixed** N digits after the decimal point (Rust semantics, not Python's significant-digits) |
| `type` | `x`/`X` hex, `b` binary, `e` scientific, `%` percentage (×100 with `%`) |

`%` scales the decimal representation for display; it never constructs an intermediate
`Float`. Formatting a finite value therefore cannot overflow into non-finite text.

Anything else is a compile error. Type letters are terminal, so the grammar is
prefix-extensible. All formatting compiles to direct append calls, with no intermediate
template object, no runtime spec parsing.

`width` and `precision` are each at most 65,535. A larger decimal count is
`bad-format-spec`; presentation metadata is not an unbounded allocation request.

Two rules the grammar alone does not give, both `bad-format-for-type`:

- **`,` needs thousands to group**, so it does not combine with `x`, `X`, `b` or `e`.
  Base 16 and base 2 have no thousands and an exponent has one digit before the point;
  applied anyway, `{1234567:,x}` reads `12d,687`, which is digits cut into threes that
  mean nothing.
- **A spec that is wrong for its type draws one diagnostic**, not one per rule it breaks.
  `{n:.1%}` on an `Int` is one mistake.

`x`, `X` and `b` apply to every integer type, and on a negative value they are
**sign-magnitude**: `{-255:x}` is `-ff`, not the two's-complement `ffffffffffffff01`, and
an `Int8` holding `-1` formats as `-1`. A format spec renders the number, so it is the same
text at every width; the pattern of a negative value is a different number, written by
converting it first, as in `{Uint8(Int(b) & 0xff):x}`. `.N`, `e` and `%` need a `Float`:
a raw `Float32` or `Float64` may be an infinity or a NaN, so it formats only by `Show`,
alignment, and width, and goes through `Float(x)` for anything else.

## Tagged strings (v0.2+ design, specified here for direction)

A bare identifier immediately before a string literal makes it a **tagged string**. The
tag receives the literal's *structure*, the text parts and the hole values separately,
never a flattened string:

```wzi no-parse
let q = sql"SELECT * FROM users WHERE id = {id} AND org = {org}"
// sql receives: parts ["SELECT * FROM users WHERE id = ", " AND org = ", ""]
//               values [id, org]
// In this design it emits a parameterized query, so a hole's value never becomes SQL text.

let page = html"<li>{comment}</li>"      // comment is auto-escaped by the html tag
```

A tag will be an ordinary library function, but the value it receives is deliberately
**not specified yet**. [ADR-0064](../decisions/0064-tag-protocol-deferred.md) struck the
closed scalar protocol because it flattened a non-scalar hole to rendered text and could
not carry the typed value a SQL, HTML, logging, or AI library may need. The protocol is
designed when Wizzy gains user-written trait implementations or a typed dynamic value;
shipping a compromised wire type first would make the later correction an ecosystem-wide
break.

The eventual protocol must retain static parts, evaluated hole values, each hole's source
text, and its format spec; `parts.len() == values.len() + 1` remains the structural
guarantee. Untagged strings compile straight to appends and never build a template object.
Tags are **not implemented**; `sql"..."` is a parse error.

## String operations (v0.1 prelude surface)

`String` is immutable UTF-8 with value semantics. A character is one Unicode code point,
represented as a one-character `String`; there is no `Char` type. Core functions
(dot-callable via UFCS, [chapter 5](05-functions.md)): `chars()` (→ `List<String>`),
`byte_count()`, `slice(range)` by characters, `byte_slice(range)` by UTF-8 bytes,
`lines()`, `split(sep)`, `trim()`, `trim_start()`, `trim_end()`, `contains(s)`, `starts_with(s)`, `ends_with(s)`,
`replace(from, to)`, `to_upper()`, `to_lower()`, `code_point()`, `character()`,
`repeat(n)`, `is_ascii_digit()`, `is_ascii_alpha()`, `is_ascii_alphanumeric()`,
`is_ascii_space()`, `is_alpha()`, `is_space()`,
`parse_int()` (→ `Result<Int, ParseError>`), `parse_float()`
(→ `Result<Float, ParseError>`), `parse_float32()` (→ `Result<Float32, ParseError>`), and
`encode_utf8()` (→ `Bytes`).
Float parsing returns `Err(ParseError)` for NaN, either infinity, and a finite spelling
whose magnitude overflows binary64; those are not Float values. `parse_float32` reads the
same spellings and rounds the decimal value once, to the nearest binary32 with ties to even, so it
never double-rounds as `Float32(text.parse_float())` can; an overflowing spelling is an infinity
and NaN and the infinities parse, since a `Float32` holds them. `parse_int` accepts exactly
one optional `+` or `-` followed by one or more ASCII digits whose value fits `Int`, with no
space, separator or other character, and answers `Err` holding the text it was given otherwise.

`slice` and `byte_slice` use the ordinary first-class `Range`. `byte_slice` panics when a
bound splits a code point. `len()` counts code points and is O(n), so `text.len()` and
`text.chars().len()` agree; `byte_count()` is the explicit O(1) UTF-8 byte count. ADR-0104
closed the planned migration error before the first release because no byte-semantic
compatibility baseline existed. Other collection `len()` calls are unaffected.

An `is_ascii_*` predicate holds when the string is **non-empty and every character**
satisfies it, so `"77".is_ascii_digit()` is true and `""` is false and no predicate panics
([ADR-0094](../decisions/0094-the-evidence-gated-collection-surface-lands.md)). They are
ASCII by name because an unqualified `is_digit` followed by `code_point() - 48` is only
correct for ASCII. `is_alpha` and `is_space` follow the same rule over Unicode's `Alphabetic`
and `White_Space` properties at Unicode 17.0, the tables the Rust core library of the toolchain
carries ([ADR-0178](../decisions/0178-standard-library-gaps-are-decided-per-gap.md)); `is_space`
holds for exactly what `trim` removes.
`repeat(n)` repeats the whole string and panics on a negative count or when the result is
too large to represent or reserve. Size multiplication and reservation are checked before
any bytes are copied.

### Text and bytes convert explicitly

A `String` and its encoding are different types ([chapter 3](03-types.md#bytes)), and
both directions are named:

```wzi
let data = "caf\u{e9}".encode_utf8()     // Bytes[63 61 66 c3 a9]
data.decode_utf8()                       // Ok("café")
data[0..4].decode_utf8()                 // Err(Utf8Error(at: 3))
```

- `encode_utf8()` cannot fail: every `String` is valid UTF-8, and its encoding has
  `byte_count()` bytes.
- `decode_utf8()` checks the whole input and returns `Err(Utf8Error(at: n))` when it is not
  valid UTF-8, where `n` is the offset of the first invalid or incomplete sequence. It never
  substitutes a replacement character, so a decoded `String` is exactly the text the bytes
  encode.

### Characters and code points

Two functions cross between a character and its number
([ADR-0089](../decisions/0089-characters-convert-to-code-points.md)):

```wzi
"A".code_point()      // 65
65.character()        // Some("A")
55296.character()     // None: a surrogate is not a character
```

- `code_point(c)` is the Unicode code point of a one-character string. It **panics** when
  its argument is not exactly one character, empty included, which is the same class of
  caller mistake as an out-of-range `xs[i]`. Characters read out of `chars()` satisfy it by
  construction.
- `character(value)` is the one-character string a code point names, or `None` for a
  negative value, a value above `0x10FFFF`, and a surrogate in `0xD800..=0xDFFF`. Those are
  the values a `\u{...}` escape can carry out of untrusted text, so this direction answers
  rather than panics ([chapter 7](07-errors.md)).

Digit conversion and character classification are written on top of them:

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

**There is no string `+`** ([ADR-0020](../decisions/0020-simplicity-triple.md)): `+` is
purely numeric. Use interpolation to combine values and a list of parts with `join` for accumulation:

```wzi
let full = "{first} {last}"      // combining: interpolation

var parts: List<String> = []
for w in words { parts.push(w) }
let text = parts.join(", ")      // accumulating: push + join (also the fast way)

let s = a + b                    // error[no-string-plus]: `+` is numeric: combine strings
                                 //   with interpolation: "{a}{b}"
```

Repeated `s = s + piece` is unwritable, but rebuilding a growing string through
interpolation can still copy its prior contents. Accumulate parts and join once.

Strings are not bracket-indexable (`s[0]` and `s[0..2]` are compile errors); no bracket
has units a reader must remember. Iterate `chars()` or use the named slicing functions.
