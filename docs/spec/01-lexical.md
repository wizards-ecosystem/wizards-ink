# Wizzy v0.1 Spec — 1. Lexical Structure

This chapter is normative for v0.1. Source files are UTF-8 text with extension `.wzi`.

## Comments

```wzi
// A line comment runs to end of line.

/// A doc comment. It attaches to the item that follows it and is preserved in the
/// compiler's model of the program: `wzi doc` renders it, IDEs show it on hover, and
/// the compiler query API serves it to tools and AI agents.
fn documented() {}
```

There are no block comments in v0.1.

## Statement termination and line continuation

Statements are **newline-terminated**. There are no semicolons.

A line **continues** onto the next (the newline is not a terminator) if and only if:

1. it ends inside an open delimiter — `(`, `[`, `{` of an expression context — or
2. it ends with a binary operator, `=`, `=>`, `,`, or `.`

```wzi
let total = price +
    tax                    // continues: line ended with `+`

let point = Point {
    x: 1.0,
    y: 2.0,
}                          // continues: inside open delimiter

let a = b
- c                        // TWO statements: `let a = b`, then the statement `-c`
                           // (this is a type error, which is the point — write `b - c`
                           // on one line or break after the operator)
```

Struct fields, enum variants, function arguments, list/map elements, and match arms are
separated by **newlines or commas** — a trailing comma is always allowed. (The original
draft's ambiguous "two spaces" separator does not exist.)

## Keywords

Reserved in v0.1:

```
fn let var struct enum match if else while for in return
try import pub inout true false test assert
```

Reserved for future versions (cannot be used as identifiers now):

```
trait impl resource uses spawn scope actor shared unsafe
extern where effect defer break continue
```

`break` and `continue` are reserved but **not implemented** in v0.1 loops.

## Identifiers

`[A-Za-z_][A-Za-z0-9_]*`. Convention (enforced by `wzi fmt` as warnings): `snake_case`
for functions/variables/modules, `UpperCamelCase` for types and enum variants.

## Literals

- Integer: `0`, `42`, `1_000_000` (underscore separators). Type `Int`.
- Float: `3.14`, `0.5`, `1_000.25`. A leading or trailing bare `.` is not a float
  (`1.` and `.5` are errors). Type `Float`.
- Boolean: `true`, `false`.
- String: double-quoted, always interpolating — see
  [chapter 8](08-strings.md). Escapes: `\n \t \\ \" \r \0 \u{XXXX}`; `{{` and `}}` for
  literal braces.

## Operators and punctuation

```
+  -  *  /  %          arithmetic (Int and Float; no implicit mixing)
== != <  <= >  >=      comparison
&& || !                boolean (short-circuiting)
=                      assignment (to an existing var / inout target only)
+= -= *= /= %=         compound assignment
-> => . , : :: & ? ( ) [ ] { }
```

`&` appears only at call sites before an `inout` argument ([chapter 5](05-functions.md)).
`?` is reserved punctuation (unused in v0.1 — error propagation is the `try` prefix,
[chapter 7](07-errors.md)). `::` is reserved (unused in v0.1).
