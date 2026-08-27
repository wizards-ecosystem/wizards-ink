# ADR-0075: Naming Has an Exact Grammar and Semantic Rename

- Status: accepted
- Date: 2026-08-26
- Amends: [ADR-0055](0055-naming-is-checked.md),
  [ADR-0063](0063-migration-mechanics.md), and
  [ADR-0074](0074-top-level-let-uses-value-case.md)

## Problem

ADR-0055 makes canonical naming a compile error and ADR-0063 requires its migration to
reach resolved uses in other files. Neither record defines canonical naming precisely
enough to implement. `foo_2`, `E9`, `Http2Client`, repeated underscores, acronym runs,
and a leading underscore all sit between the examples.

The migration half is also underspecified. Replacing equal text is wrong in the presence
of shadowing, overloads, fields, labels, imports and strings. Applying one file at a time
can leave a project with half a public rename. A canonicalization collision can make a
textually obvious rewrite change which declaration a use resolves to.

Case is already grammar for patterns, so this is not only style. The exact point where a
lowercase binder is diagnosed as a likely variant typo must be stated without making
ordinary names such as `ok` illegal everywhere merely because `Ok` exists in the prelude.

## Decision

### The two name classes

An ordinary `snake_case` name matches:

```text
[a-z][a-z0-9]*(?:_[a-z][a-z0-9]*)*
```

Every lexical binder may instead have exactly one leading underscore:

```text
_?[a-z][a-z0-9]*(?:_[a-z][a-z0-9]*)*
```

This binder form covers names introduced by local `let` and `var`, parameters and closure
parameters, and `for`, `match`, tuple and struct patterns. It also covers a binding whose
value happens to be a resource. `_` alone remains the wildcard. The leading underscore is
not available to items, fields, module path components or filenames, import bindings,
effects, types, variants, or generic parameters.

Functions, values including top-level `let`, fields, effects, module path components and
filenames, and import bindings use `snake_case`. A digit stays in its word: `http2_server`
is canonical and `foo_2` is not.

An `UpperCamel` name matches:

```text
[A-Z](?:[a-z0-9]+[A-Z]?)*
```

Types, enum variants and generic type parameters use it. `T`, `E9`, and `Http2Client` are
canonical. Underscores and adjacent capitals are not, so acronyms are words: `Uuid` and
`HttpClient`, not `UUID` or `HTTPClient`.

The lexical identifier alphabet remains ASCII. Interop spellings remain string data at a
component boundary and are not checked as Wizzy names.

### Canonicalization

The compiler owns one pure word-splitting and rendering function used by diagnostics,
interactive rename, `wzi fix`, editors, and tests. It splits underscores, lower-to-upper
transitions, and acronym-to-word boundaries; lowercases acronym words; and attaches a
digit-only piece to the preceding word. Rendering those words gives the two classes.

Required examples are:

| Written | `UpperCamel` | `snake_case` |
| --- | --- | --- |
| `HTTPClient` | `HttpClient` | `http_client` |
| `parseURL` | `ParseUrl` | `parse_url` |
| `UUID` | `Uuid` | `uuid` |
| `XMLReader` | `XmlReader` | `xml_reader` |
| `IPv6` | `Ipv6` | `ipv6` |
| `foo_2` | `Foo2` | `foo2` |

For a binder, `_Name` becomes `_name`. If splitting produces no semantic word, produces a
reserved word, or would require inventing a word, the compiler reports
`noncanonical-name` without claiming a machine-applicable spelling.

### Resolution and the variant-typo error

Case decides pattern grammar before types: uppercase is never recovered as a binding and
lowercase is never silently turned into a variant. When a lowercase binder equals a
variant ignoring case, it is a hard teaching error only if that variant belongs to the
enum expected at that exact pattern position. The expected type validates the likely typo
and supplies the qualified spelling; it does not perform resolution. Imported enums remain
qualified, so the help names their import binding.

### Rename is a project transaction

Naming fixes and interactive rename operate on semantic declaration identities and their
resolved occurrences, not equal text. The identity graph covers modules, import bindings,
overload members, top-level values, types, variants, fields, generic parameters,
parameters, locals and effects. Occurrences distinguish declarations, references, path
segments, argument and field labels, and construction or pattern shorthand.

Shorthand has two identities. In `User(id)`, the token explicitly names the local or new
binder and implicitly names `User.id`. Renaming the local expands it to `User(id: new_id)`;
renaming the field expands it to `User(new_field: id)`. Argument labels refer to the
selected overload's parameter.

A workspace change contains module-targeted text edits and file renames. Before it is
machine applicable, the compiler must prove that the complete writable project is loaded,
all source revisions still match, every new name has the right class and is not reserved,
semantic scopes remain collision-free, edits agree and do not overlap, and file destinations
are available. A module rename changes its path component, filename and every import path;
renaming an import binding changes only the `as` name and its qualified uses.

Canonicalization collisions are compile errors with no automatic winner. The tool does not
append a made-up suffix or let source order decide public API. A loose-file or dependency-
only session that cannot see reverse uses likewise offers no project-wide machine fix.

`wzi fix` validates and applies the whole workspace in memory, formats affected parseable
files, rechecks the virtual project, and then commits all text and file operations or none.
`--check` runs the same transaction without committing. The query API exposes revision-
stamped path edits and renames; LSP uses `documentChanges`, including `RenameFile`, so an
editor cannot apply only the open document's fraction of a rename.

## Rationale

The regular languages are intentionally narrower than the lexer. A lexer answers where a
name ends; the naming grammar answers which one spelling the project accepts. Disallowing a
digit-only underscore segment makes `sha256` and `http2_server` ordinary words while
removing the unresolved `foo_2` fork. Allowing digits inside `UpperCamel` keeps conventional
names such as `E9` and `Http2Client` without admitting acronym runs.

Semantic rename is required by the feature, not an IDE extra. Text replacement changes
comments and strings, misses expanded shorthand, confuses same-spelled locals, and cannot
rename a module file. A sequence of per-file writes is equally unsound: a failure halfway
through creates a program that never existed as a checked state.

Inventing numeric collision suffixes was refused. It would make a mechanical style repair
choose public terminology and make the result depend on declaration ordering. ADR-0063
requires either a safe fix or a clear error; a collision is the latter.

The expected-enum restriction on the lowercase typo error is what keeps the safety rule
local. Comparing against every visible or prelude variant would outlaw useful binders such
as `ok`, `none`, and `err` in unrelated matches and would make an upstream prelude addition
break ordinary code.

## Revisit if

Non-ASCII identifiers are proposed with a normalization and confusable policy, or a real
project needs a name these grammars cannot express. A wider rule must remain canonical and
machine-checkable; an exception or suppression does not satisfy ADR-0047.
