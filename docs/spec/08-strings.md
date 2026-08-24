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

- `{expr}` embeds any expression. In v0.1 the expression must be a built-in displayable
  type (`Int`, `Float`, `Bool`, `String`) or a `List`/`Map`/struct/enum of those (the
  compiler derives a debug rendering). In v0.2 this retargets onto the `Show` trait.
- `{{` and `}}` are the escapes for literal braces.
- Interpolation is compiled to direct concatenation/formatting calls at compile time —
  there is no runtime template parser.

## Format specifications

A hole may carry a format spec after `:` — `{expr:spec}`:

```wzi
let line = "{name:<10} {price:.2} {qty:5}"
```

v0.1 spec mini-language (deliberately small):

| Spec | Meaning |
| --- | --- |
| `.N` | `Float` with N digits after the decimal point |
| `N` | pad to width N (right-aligned) |
| `<N` | pad to width N, left-aligned |
| `0N` | zero-pad an `Int` to width N |

Anything else is a compile error (the set grows deliberately, with evidence).

## Tagged strings (v0.2+ design, specified here for direction)

A bare identifier immediately before a string literal makes it a **tagged string**. The
tag receives the literal's *structure* — the text parts and the hole values, separately —
instead of a flattened string:

```wzi
let q = sql"SELECT * FROM users WHERE id = {id} AND org = {org}"
// sql receives: parts ["SELECT * FROM users WHERE id = ", " AND org = ", ""]
//               values [id, org]
// → it emits a parameterized query. SQL injection is impossible to write.

let page = html"<li>{comment}</li>"      // comment is auto-escaped by the html tag
```

A tag is an ordinary library function of type `fn(StringTemplate<...>) -> T` — no new
language machinery per use case, and Wizzy's AI prompt APIs receive typed values the same
way. This is the synthesis of Python's t-strings and JavaScript's tagged templates, built
on the exact same `{}` holes as plain interpolation. Tags are **not implemented in v0.1**;
`sql"..."` in v0.1 is a parse error.

## String operations (v0.1 prelude surface)

`String` is immutable UTF-8 with value semantics. Core methods: `len` (bytes),
`chars()` (→ `List<String>` of single characters), `lines()`, `split(sep)`, `trim()`,
`contains(s)`, `starts_with(s)`, `ends_with(s)`, `replace(from, to)`, `to_upper()`,
`to_lower()`, `parse_int()` (→ `Result<Int, ParseError>`), `parse_float()`. Concatenation
is `+` between two `String`s (never implicit stringification — use interpolation for
that).

Strings are not indexable by integer (`s[0]` is a compile error) — byte-vs-character
indexing bugs are designed out; iterate `chars()` or use methods.
