# Wizzy v0.1 Spec, 1. Lexical Structure

This chapter defines the lexical structure of Wizzy source: comments, hidden characters,
identifiers, statement termination and line continuation, keywords, literals, and operators and
punctuation. It is normative for v0.1. Source files are UTF-8 text with extension `.wzi`.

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

There are no block comments. `/* ... */` produces a direct compile error instead of
being read as arithmetic operators:

```text
error[no-block-comments]: Wizzy has no block comments: a comment is `//` to the end of the line
 --> note.wzi:2:5
2 |     /* a note */
  |     ^^^^^^^^^^^^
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

The lexical identifier alphabet is ASCII: `[A-Za-z_][A-Za-z0-9_]*`. Declaration roles
require one canonical spelling
([ADR-0075](../decisions/0075-naming-grammar-and-semantic-renames.md)):

- functions, values, fields, effects, module path components and filenames, and import
  bindings match `[a-z][a-z0-9]*(?:_[a-z][a-z0-9]*)*`;
- local and parameter binders match the same grammar with at most one leading `_`;
- types, enum variants, and generic type parameters match
  `[A-Z](?:[a-z0-9]+[A-Z]?)*`.

`_` alone is the wildcard. A digit belongs to its word: `http2_server` and `Http2Client`
are canonical, as are `Http2Server`, `E9`, and `_reason`. `foo_2`, `HTTPClient`,
`HTTPServer`, `_Type`, repeated underscores, and acronym runs are compile errors.
Top-level values use the ordinary value class
([ADR-0074](../decisions/0074-top-level-let-uses-value-case.md)). Interop spellings are
string data at component boundaries and do not become exceptions to Wizzy naming.

## Statement termination and line continuation

Statements are **newline-terminated**. There are no semicolons. A `;` is
`no-semicolons`; its fix-it removes it unattended only where nothing but a comment or a `}`
follows it on its line, since removing one before more code would join two statements.

A **line terminator** is `\n`, `\r\n`, or a lone `\r`; none produces a diagnostic.
`wzi fmt` writes `\n` and drops a leading byte-order mark. `--check` reports those
normalizations like any other formatting change.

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

Three companion rules close the classic newline-inference bug holes
([research](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/syntax-tooling.md)):

- **Prefix operators are whitespace-sensitive.** `-`, `!`, `~`, and `&` are prefix
  operators only when flush against their operand: `-c` is negation, `a - c` is subtraction, and
  `a -c` is a compile error. This makes "a line accidentally starting a new statement
  with `-`" impossible to write ambiguously.
- **An unused non-unit expression result is a compile error.** Only the final expression
  of a block may produce a value without consuming it. A bare expression statement may be
  `()` or an expression that never produces a value (`return`, `break`, `panic(...)`);
  anything else is `unused-result`, and the diagnostic offers the edit that writes
  `let _ = ` in front of it. `let _ = expr` discards any value, and on a resource it runs
  the cleanup at that point ([chapter 12](12-resources.md)). A stray `-c` statement is
  therefore an error, never silently dead code.
- **A name bound and never mentioned is a warning.** `_` discards a value; a leading
  underscore on a real name records intentional non-use while keeping it referable:
  `let _reason = reason`. An ordinary unused name is a *warning*, not an error, because
  an unfinished body is in progress rather than broken, the same reason `???` is one,
  and `wzi check --deny-warnings` makes it fatal in CI. Parameters and `resource`
  bindings are also exempt: a parameter is the caller's contract, and a resource name
  records its lifetime even when it is only consumed by cleanup.

Struct fields, enum variants, function parameters and arguments, list/map elements, type
arguments, and match arms are separated by **newlines or commas**, and a trailing comma is
always allowed, in every one of them.

## Keywords

Reserved in v0.1:

```
fn let var struct enum match if else for while loop in break continue
return try import as pub inout true false test assert uses effect
spawn scope supervise resource opaque interface conform
```

`interface` and `conform` joined this list at M1 under
[ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md): they declare an
interface and a type's conformance to it ([chapter 10](10-traits.md)). A program that uses
either word as a name is refused with `keyword-name`, whose message names ADR-0133. `to`
in `conform Point to Describe` stays an ordinary name everywhere else, and so does `read`
outside the parameter mode in `handles: read List<Handle>`
([chapter 5](05-functions.md#read-parameters)). `binding` and `component` begin a
foreign declaration at the head of an item, as in `binding zstd from "libzstd" { ... }`
([chapter 15](15-foreign-boundaries.md)); `binding` is a word only there and an ordinary
name everywhere else, while `component` stays reserved as a name.

Claimed by recorded future designs (cannot be used as identifiers now):

```
actor shared query fip component requires ensures spec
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

## Literals

- Integer: `0`, `42`, `1_000_000` (underscore separators), `0xff_ff` (hexadecimal, either
  case), `0b1010` (binary). A literal is an exact number; its type is the integer type its
  context names, or `Int` with no context ([chapter 3](03-types.md)), and it must fit that
  type. A `-` flush against the digits is part of the literal, so `-128` is an `Int8`'s
  smallest value. There are no type suffixes. Every letter and digit after `0x` or `0b`
  belongs to the literal, so a digit its base lacks is `malformed-int-literal`, and a
  magnitude past `Uint128`'s largest value is `int-literal-range`.
- Float: `3.14`, `0.5`, `1_000.25`, and scientific notation such as `1.0e16`, `1e-9`,
  `2.5E+3`. An exponent makes a literal a `Float` with or without a decimal point, and
  needs at least one digit after its optional sign, which is what keeps the `e` in
  `5.each(f)` the start of a name. A leading or trailing bare `.` is not a float
  (`1.` and `.5` are errors). A literal outside what binary64 holds is an error, not an
  infinity. Type `Float`, or `Float32` or `Float64` when its context is one, rounded once
  into that width.
- Boolean: `true`, `false`.
- String: double-quoted, always interpolating; see
  [chapter 8](08-strings.md). Escapes: `\n \t \\ \" \r \0 \u{XXXX}`; `{{` and `}}` for
  literal braces. `"""` spans lines; a `raw` prefix (`raw"..."`, `raw"""..."""`) turns off
  escapes and holes, so every character between the delimiters is content, except a
  [hidden character](#hidden-characters), which is refused in either form.

## Operators and punctuation

```
+  -  *  /  %          arithmetic, numeric types ONLY (no string +; no implicit mixing)
&  |  ^  ~  <<  >>     bits of an integer type; ~ is prefix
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
error[no-increment]: Wizzy has no ++ operator
 --> tally.wzi:3:10
3 |     count++
  |          ^^
  = help: write `+= 1`
```

`&` with no left operand is legal only as the first token of a call argument, flush
against its operand (`f(&x)`, `sort(&scores)`), where it marks an `inout` argument; see
[chapter 5](05-functions.md). After an operand it is bitwise and, so `f(a & b)` passes one
value. `|` between patterns separates alternatives ([chapter 6](06-pattern-matching.md))
and between operands is bitwise or; a closure is written `fn(x) { ... }`, so `|` never
opens one. `>>` is two `>` written flush: in a type, `List<List<Int>>` closes two type
arguments, and between operands it is a right shift. `?` after a type spells
`Option` ([ADR-0065](../decisions/0065-type-syntax.md)); in expressions, the only
question-mark forms are `??` and `?.` ([ADR-0022](../decisions/0022-shortcuts.md)), and
error propagation is the `try` prefix ([chapter 7](07-errors.md)). `::` is permanently
shut and produces a teaching diagnostic for Wizzy's `.` module paths, `no-path-colons`. Its
fix-it is machine-applicable only where the position makes it certain: `.` where `::` stands
flush between two path segments, as in `Light::Red`, and `:` where it stands before a
binding's type, as in `fn add(a::Int)` or a field `x::Int`. After a name that starts a call
argument or a list element, `f(a::b)` may be a doubled label colon, so `.` is only offered.

The boolean operators are spelled only `&&`, `||` and `!`
([ADR-0054](../decisions/0054-boolean-operators.md)). `and`, `or` and `not` stay ordinary
names, so they are not reserved; where one stands as an operator, `a and b`, `a or b`, or
`not a` with an operand after it, it is `no-word-operators`, whose fix-it writes the
punctuation (machine-applicable for `and` and `or`, offered for `not` because `!` binds
tighter than a comparison). The same refusal applies when `and` or `or` begins the
next line followed by an unambiguous operand, as in `and ready`. A call such as
`and(ready)` or a separate expression using the name remains an ordinary identifier use.
A refused operator still has its operands checked, so an unknown name or type error
inside an operand is reported too.

The rest of the punctuation surface is closed
([ADR-0056](../decisions/0056-reserved-ledger.md)). `;`, `@`, `#`, `$`, `'`, backtick,
and a backslash outside a string each produce a teaching error that names the supported
spelling or says that the construct does not exist. An attribute, `@name(...)` or
`#[...]`, is read whole as one refused token, "Wizzy has no attributes"
([ADR-0047](../decisions/0047-diagnostics-are-answerable.md)). A `'` before a name that a
`:` and a loop follow, or after `break` or `continue`, is a loop label, refused as
`no-loop-labels` ([chapter 4](04-expressions-and-control-flow.md#break-and-continue)) and
read past, so the loop stays intact. There is no compound assignment for
the bit operators: `&=`, `|=`, `^=`, `<<=` and `>>=` are not tokens. Adjacent `&=`
and `|=` receive `no-bit-assignment`; for a mutable name, write `bits = bits & mask`
or `bits = bits | flags`. The refusal still checks both operands. It has no automatic
fix-it, since repeating a complex place could repeat its evaluation. `where`,
`defer`, `trait`, `impl`, `unsafe`, and `extern` are likewise reserved for direct
diagnostics, not future syntax commitments.
