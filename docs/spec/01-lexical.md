# Wizzy v0.1 Spec, 1. Lexical Structure

This chapter is normative for v0.1. Source files are UTF-8 text with extension `.wzi`.

## Comments

```wzi
// A line comment runs to end of line.

/// A doc comment. It attaches to the item that follows it and is preserved in the
/// compiler's model of the program: IDEs show it on hover and the compiler query API
/// serves it to tools and AI agents. `wzi doc` renders the `pub` items of a program,
/// which is what a reader outside it can use; `wzi doc --private` renders the rest
/// too, which is what you want while writing it.
fn documented() {}
```

There are no block comments. `/* ... */` is a compile error naming itself, the way
`do while` and `++` are. Every language a newcomer arrives from has one, and read as the
two arithmetic operators it otherwise is, it produces errors about anything but itself:

```text
error: Wizzy has no block comments: a comment is `//` to the end of the line
   2 │     /* a note */
       ^^^^^^^^^^^^
       = help: write `//`
```

The text is taken as a comment regardless, so one mistake stays one diagnostic. A `/*`
with no `*/` says so instead, because everything after it is inside it.

## Hidden characters

Source is what it renders. A character that renders as nothing, or reorders the text
around it, makes the file read differently from how it lexes, and in a language whose
authority is read off the source by people that is an attack on the premise. So it is
`error[hidden-character]` **wherever it sits**, in a comment, a doc comment, a string
literal, a raw string, or between tokens
([ADR-0124](../decisions/0124-source-is-what-it-renders.md)):

- the nine bidirectional embedding, override and isolate controls, `U+202A` to
  `U+202E` and `U+2066` to `U+2069`, the shape of CVE-2021-42574;
- the soft hyphen `U+00AD`, the zero-width space `U+200B`, the word joiner `U+2060`, the
  invisible operators `U+2061` to `U+2064`, and a byte-order mark `U+FEFF` anywhere but
  the first position of the file, where it is trivia;
- the line separator `U+2028` and the paragraph separator `U+2029`, which many viewers
  render as a line break the lexer never saw, and the Hangul fillers `U+115F`, `U+1160`,
  `U+3164` and `U+FFA0`, which render as a blank
  ([ADR-0138](../decisions/0138-line-separators-and-fillers-are-hidden-characters.md)).

The zero-width joiner and non-joiner are **not** hidden: an emoji sequence and a Persian
word are written with them, and refusing them would refuse the text. Nor are the
right-to-left and left-to-right marks, which shape neutral characters without moving
anything. In a plain string the fix-it spells the character as its `\u{...}` escape,
which says the same thing visibly; a raw string has no escapes, so the diagnostic points
at a plain one; in a comment the offer is to remove it.

Every other control character except tab and the line terminators is
`error[invalid-character]` outside a string, named by code point rather than emitted, and
is content inside one. Diagnostics spell any control
character in the line they quote as `<U+001B>`, so a file cannot rewrite the terminal
that is reporting on it.

## Identifiers and canonical names

Identifiers use ASCII letters, digits, and `_`, and start with a letter or `_`. The
lexer accepts that broad alphabet; declaration roles then require one canonical spelling
([ADR-0075](../decisions/0075-naming-grammar-and-semantic-renames.md)):

- functions, values, fields, effects, module path components and filenames, and import
  bindings match `[a-z][a-z0-9]*(?:_[a-z][a-z0-9]*)*`;
- local and parameter binders match the same grammar with at most one leading `_`;
- types, enum variants, and generic type parameters match
  `[A-Z](?:[a-z0-9]+[A-Z]?)*`.

`_` alone is the wildcard. A digit belongs to its word: `http2_server` and `Http2Client`
are canonical, while `foo_2`, `HTTPClient`, repeated underscores, and acronym runs are
compile errors. Interop spellings are string data at component boundaries and do not
become exceptions to Wizzy naming.

## Statement termination and line continuation

Statements are **newline-terminated**. There are no semicolons.

A **line terminator** is `\n`, `\r\n`, or a lone `\r`, all three, because in a language
where a newline ends a statement, which byte sequences end a line decides what the
program *is*, and a file whose line endings the compiler does not recognise is not a
file with an odd style but a file with one enormous line. None of the three is a
diagnostic. `wzi fmt` writes `\n`, exactly as it drops a leading byte-order mark: an
encoding detail the formatter canonicalises and `--check` reports like any other change.

A line **continues** onto the next (the newline is not a terminator) if and only if:

1. it ends inside an open delimiter, one of `(`, `[`, or `{` in an expression context, or
2. it ends with a binary operator, `=`, `=>`, or `,`, or
3. it ends with `.`, or `?.`, or the **next** line's first token is `.`, `?.`, or **an
   operator that cannot begin an expression**
   ([ADR-0096](../decisions/0096-a-leading-operator-continues-its-line.md)), or
4. it is part of a `fn` or `test` header and the **next** line's first token is `->`, `uses`,
   or `{`

Rule 3's leading operator set is every infix operator except `..` and `..=`, which are
excluded because `..` can begin something: it is the rest-pattern marker, and a struct
pattern separates its fields by newlines. `-` needs no exception, because the whitespace
rule below already tells the two readings apart: a flush `-c` is negation and starts a
statement, a spaced `- c` is subtraction and continues the line. `wzi fmt` writes the
leading form for operators as it does for dots.

Rule 4 covers headers only, and exists because a header has parts a body does not: a
signature too long for one line breaks before its return type or its effects, and the `{`
then reads as the start of the body rather than as the tail of a wrapped line. Everything
that opens a block *inside* a body, namely `if`, `else`, `for`, `while`, `loop`, `match`,
`scope`, or a closure,
takes its `{` on the line that introduces it, with no exception, because there is nothing
there to wrap.

```wzi
let total = price
    + tax                  // continues: next line starts with `+`

let ready = signed
    && paid                // and `wzi fmt` writes this form

let point = Point(
    x: 1.0,
    y: 2.0,
)                          // continues: inside open delimiter

let name = raw
    .trim()
    .to_lower()            // continues: next lines start with `.`

let city = order?.
    customer?.
    address?.
    city                   // accepted; `wzi fmt` writes leading `?.`

fn summarise(rows: List<Row>, cutoff: Int) -> Summary
    uses fs, io
{                          // continues: a header, and `{` opens its body
    ???
}
```

Two companion rules close the classic newline-inference bug holes
([research](../research/syntax-tooling.md)):

- **Prefix operators are whitespace-sensitive.** `-`, `!`, and `&` are prefix operators
  only when flush against their operand: `-c` is negation, `a - c` is subtraction, and
  `a -c` is a compile error. This makes "a line accidentally starting a new statement
  with `-`" impossible to write ambiguously.
- **An unused non-unit expression result is a compile error.** Only the final expression
  of a block may produce a value without consuming it; a discarded value must be written
  `let _ = expr`. A stray `-c` statement is therefore an error, never silently dead code.
- **A name bound and never mentioned is a warning.** `_` discards a value; a leading
  underscore on a real name records intentional non-use while keeping it referable:
  `let _reason = reason`. An ordinary unused name is a *warning*, not an error, because
  an unfinished body is in progress rather than broken, the same reason `???` is one,
  and `wzi check --deny-warnings` makes it fatal in CI. Parameters and `resource`
  bindings are also exempt: a parameter is the caller's contract, and a resource name
  records its lifetime even when it is only consumed by cleanup.

Struct fields, enum variants, function parameters and arguments, list/map elements, type
arguments, and match arms are separated by **newlines or commas**, and a trailing comma is
always allowed, in every one of them. (The original draft's ambiguous "two spaces"
separator does not exist.)

## Keywords

Reserved in v0.1:

```
fn let var struct enum match if else for while loop in break continue
return try import as pub inout true false test assert uses effect
spawn scope resource opaque
```

Claimed by recorded future designs (cannot be used as identifiers now):

```
actor shared query fip component requires ensures spec deterministic
```

Shut permanently and reserved only to power a direct diagnostic:

```
do trait impl unsafe extern where defer
```

`???` is a typed hole ([chapter 4](04-expressions-and-control-flow.md)). A single `?`
is the optional-type suffix in a type position; in an expression it is an error that
points to `??`, `?.`, or prefix `try` as appropriate.

`for`, `while`, and `loop` are distinct keywords for the three loop intents
([spec/04](04-expressions-and-control-flow.md)). `for` has only the iteration grammar;
condition-form and bare `for` are not compatibility forms and receive no migration
fix-it. `do` remains permanently shut because Wizzy has no post-test loop form.

## Identifiers

The lexer accepts `[A-Za-z_][A-Za-z0-9_]*`. Checked names have one exact canonical form
([ADR-0075](../decisions/0075-naming-grammar-and-semantic-renames.md)):

- values, functions, fields, effects, modules and import bindings use
  `[a-z][a-z0-9]*(?:_[a-z][a-z0-9]*)*`;
- a lexical binder may add exactly one leading `_`; `_` alone is the wildcard; and
- types, variants and generic parameters use `[A-Z](?:[a-z0-9]+[A-Z]?)*`.

Thus `http2_server`, `Http2Server`, `E9`, and `_reason` are canonical; `foo_2`,
`HTTPServer`, and `_Type` are not. Top-level values use the same value class as every
other value ([ADR-0074](../decisions/0074-top-level-let-uses-value-case.md)).

## Literals

- Integer: `0`, `42`, `1_000_000` (underscore separators). Type `Int`.
- Float: `3.14`, `0.5`, `1_000.25`, and scientific notation such as `1.0e16`, `1e-9`,
  `2.5E+3`. An exponent makes a literal a `Float` with or without a decimal point, and
  needs at least one digit after its optional sign, which is what keeps the `e` in
  `5.each(f)` the start of a name. A leading or trailing bare `.` is not a float
  (`1.` and `.5` are errors). A literal outside what binary64 holds is an error, not an
  infinity. Type `Float`.
- Boolean: `true`, `false`.
- String: double-quoted, always interpolating; see
  [chapter 8](08-strings.md). Escapes: `\n \t \\ \" \r \0 \u{XXXX}`; `{{` and `}}` for
  literal braces. `"""` spans lines; a `raw` prefix (`raw"..."`, `raw"""..."""`) turns off
  escapes and holes, so every character between the delimiters is content, except a
  [hidden character](#hidden-characters), which is refused in either form.

## Operators and punctuation

```
+  -  *  /  %          arithmetic, Int and Float ONLY (no string +; no implicit mixing)
== != <  <= >  >=      comparison (structural, derived, never user code)
&& || !                boolean (short-circuiting)
??                     or-else: a ?? b unwraps Some(a) or evaluates b (Option sugar)
?.                     optional chaining: expr?.field / expr?.f(args), None short-circuits
?                      optional type suffix: T? is Option<T> (type positions only)
=                      assignment (to an existing var / inout target only)
+= -= *= /= %=         compound assignment
-> => . , : & ( ) [ ] { }  // `::` is recognized only to reject it precisely
```

`++` and `--` are reserved tokens whose only job is a diagnostic:

```text
error: Wizzy has no ++ operator
   4 │ count++
        ^^ write `count += 1`
```

`&` is legal only as the first token of a call argument, flush against its operand
(`f(&x)`, `sort(&scores)`); see [chapter 5](05-functions.md). Bitwise operations are
named prelude functions; Wizzy has no bitwise operators. `?` after a type spells
`Option` ([ADR-0065](../decisions/0065-type-syntax.md)); in expressions, the only
question-mark forms are `??` and `?.` ([ADR-0022](../decisions/0022-shortcuts.md)), and
error propagation is the `try` prefix ([chapter 7](07-errors.md)). `::` is permanently
shut and produces a teaching diagnostic for Wizzy's `.` module paths.

The rest of the punctuation surface is closed
([ADR-0056](../decisions/0056-reserved-ledger.md)). `;`, `@`, `#`, `$`, `'`, backtick,
`~`, `^`, `<<`, `>>`, and a backslash outside a string each produce a teaching error
that names the supported spelling or says that the construct does not exist. `where`,
`defer`, `trait`, `impl`, `unsafe`, and `extern` are likewise reserved for direct
diagnostics, not future syntax commitments.
