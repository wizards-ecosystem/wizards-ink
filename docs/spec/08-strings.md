# Wizzy v0.1 Spec — 8. Strings and Interpolation

Decision: [ADR-0006 (always-on `{}` + tags)](../decisions/0006-string-interpolation.md).

All of Wizzy's string power flows through one mechanism: `{}` holes.

## Always-on interpolation

Every double-quoted string interpolates. There is no `f` prefix to forget, no second
string syntax:

```wzi
let msg = "Hello {user.name}, you have {count + 1} items"
let lit = "a literal {{brace}}"          // → a literal {brace}
```

- `{expr}` embeds any expression whose type has `Show` ([chapter 10](10-traits.md)) —
  which is every type built without a function in it. A generic writes `<T: Show>` to
  interpolate its parameter.
- `{{` and `}}` are the escapes for literal braces.
- A hole contains a full expression — including **nested string literals, unescaped**
  (the lexer tracks string/hole modes, so quotes need no escaping inside a hole;
  Python 3.12 normalized the same rule for f-strings):

  ```wzi
  let n = "words: {text.split(", ").len()}"
  ```

  Escaping the quote anyway — `"{f(\"a\")}"` — is a compile error naming the `\`, with
  a fix-it that removes it. It is the habit every interpolation before this one taught,
  so it needs an answer rather than a cascade: a string opened by `\"` is closed by the
  matching `\"`, and the rest of the file lexes as written. Inside a nested string,
  where the author is writing string text again, `\"` stays the ordinary escape it is
  everywhere else — `"{f("a\"b")}"` is `a"b`.
- Interpolation is compiled to direct concatenation/formatting calls at compile time —
  there is no runtime template parser.

## Format specifications

A hole may carry a format spec after `:` — `{expr:spec}`, with the grammar
`[align][sign][0][width][,][.prec][type]`:

```wzi
let line = "{name:<10} {price:.2} {qty:5} {id:08} {ratio:.1%} {mask:x} {n:,}"
```

| Component | Meaning |
| --- | --- |
| `align` | `<` left, `>` right (default for numbers), `^` center; strings default left |
| `sign` | `+` — always show the sign on numbers |
| `0` + `width` | zero-pad to width; bare `width` pads with spaces |
| `,` | thousands separator |
| `.N` | **fixed** N digits after the decimal point (Rust semantics, not Python's significant-digits) |
| `type` | `x`/`X` hex, `b` binary, `e` scientific, `%` percentage (×100 with `%`) |

Anything else is a compile error. Type letters are terminal, so the grammar is
prefix-extensible. All formatting compiles to direct append calls — no intermediate
template object, no runtime spec parsing.

Two rules the grammar alone does not give, both `bad-format-for-type`:

- **`,` needs thousands to group**, so it does not combine with `x`, `X`, `b` or `e`.
  Base 16 and base 2 have no thousands and an exponent has one digit before the point;
  applied anyway, `{1234567:,x}` reads `12d,687`, which is digits cut into threes that
  mean nothing.
- **A spec that is wrong for its type draws one diagnostic**, not one per rule it breaks.
  `{n:.1%}` on an `Int` is one mistake.

`x`, `X` and `b` on a negative `Int` are **sign-magnitude**: `{-255:x}` is `-ff`, not the
two's-complement `ffffffffffffff01`. `Int` is one 64-bit type here rather than a family of
widths, so a two's-complement rendering would be a fact about the representation rather
than about the number, and the width it implies is not one the author wrote down.

## Tagged strings (v0.2+ design, specified here for direction)

A bare identifier immediately before a string literal makes it a **tagged string**. The
tag receives the literal's *structure* — the text parts and the hole values, separately —
never a flattened string:

```wzi
let q = sql"SELECT * FROM users WHERE id = {id} AND org = {org}"
// sql receives: parts ["SELECT * FROM users WHERE id = ", " AND org = ", ""]
//               values [id, org]
// → it emits a parameterized query. SQL injection is impossible to write.

let page = html"<li>{comment}</li>"      // comment is auto-escaped by the html tag
```

A tag is an ordinary library function taking the template protocol type — plain Wizzy,
no generics needed ([ADR-0037](../decisions/0037-surface-forks.md) §3 decided the
value's shape):

```wzi
struct StringTemplate {
    parts: List<String>            // N+1 static parts, {{ }} already unescaped
    values: List<TemplateValue>    // N interpolated holes
}

struct TemplateValue {
    value: TemplateScalar          // the evaluated expression
    expr: String                   // the SOURCE TEXT of the expression, e.g. "user.id"
    format: Option<String>         // the format spec, if any
}

enum TemplateScalar {
    Int(Int)
    Float(Float)
    Bool(Bool)
    Text(String)
    Other(String, String)          // anything else: its Show rendering, its type's name
}
```

The scalar enum is a closed world on purpose: a tag escapes and quotes, which is a
question about scalars, and `Other` names the type so a tag can refuse what it does not
understand. `parts.len() == values.len() + 1` is guaranteed, so tags can zip safely.
Carrying the
expression **source text** is what makes debug tags (`dbg"{user.id}"` → `user.id = 7`),
named SQL parameters, and structured logging possible — the decisive lesson of Python's
PEP 750 ([research](../research/syntax-tooling.md)). No new language machinery per use
case; Wizzy's AI prompt APIs receive typed values the same way. Untagged strings never
build a template object — they compile straight to appends. Tags are **not implemented
in v0.1**; `sql"..."` in v0.1 is a parse error.

## String operations (v0.1 prelude surface)

`String` is immutable UTF-8 with value semantics. Core functions (dot-callable via UFCS,
[chapter 5](05-functions.md)): `len` (bytes), `chars()` (→ `List<String>` of single
characters), `lines()`, `split(sep)`, `trim()`, `contains(s)`, `starts_with(s)`,
`ends_with(s)`, `replace(from, to)`, `to_upper()`, `to_lower()`, `parse_int()`
(→ `Result<Int, ParseError>`), `parse_float()`.

**There is no string `+`** ([ADR-0020](../decisions/0020-simplicity-triple.md)) — `+` is
purely numeric. Strings are built exactly two ways, and both are the right way:

```wzi
let full = "{first} {last}"      // combining: interpolation

var parts: List<String> = []
for w in words { parts.push(w) }
let text = parts.join(", ")      // accumulating: push + join (also the fast way)

let s = a + b                    // error: `+` is numeric
                                 //   help: write "{a}{b}"
```

This closes the classic accidental-O(n²) loop-concatenation trap — repeated
`s = s + piece` is unwritable.

Strings are not indexable by integer (`s[0]` is a compile error) — byte-vs-character
indexing bugs are designed out; iterate `chars()` or use methods.
