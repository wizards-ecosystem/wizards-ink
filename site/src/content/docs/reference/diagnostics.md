---
title: Diagnostics
description: How wzi reports errors and warnings as text, JSON, and SARIF, which fixes it applies for you, and how to read a longer explanation of a code.
sidebar:
  order: 3
---

Every diagnostic is a structured object with a code, a severity, source spans with labels,
a message, and zero or more fix-its. The human rendering is one view of that object; JSON
and SARIF are the others, and no view has information the object lacks.

```sh
wzi check src/main.wzi
wzi check --format json src/main.wzi
wzi check --format sarif src/main.wzi
```

For a file with a typed hole, the human rendering is:

```text
warning[hole]: `???` here is Int
 --> examples/site/diagnostics/typed_hole.wzi:6:21
6 |     let port: Int = ???
  |                     ^^^
  = help: `wzi serve` and `wzi mcp` answer `fits` with what would go here

examples/site/diagnostics/typed_hole.wzi: ok
```

The JSON form carries the same fields as data: `file`, `start` and `end` (line and column
counted from zero, as an editor counts), `span` (byte offsets), `code`, `severity`,
`message`, `labels`, and `fixits`. Human text and SARIF count lines from one. When the
program does not check, `--format json` still answers with the diagnostics as data, and a
command that cannot do its job at all answers with an `error` object in the same format.

## Warnings

A warning does not fail `wzi check`. `--deny-warnings` makes it fail, which is the
setting for CI: an unused name or a typed hole is acceptable while editing and not in a
finished change.

## Fix-its

A fix-it carries an applicability. `wzi fix` applies only the machine-applicable ones,
above all inserting, removing, and canonicalizing `uses` clauses, and removing an `as`
that repeats the last segment of its import (`redundant-import-alias`), as one project
transaction that is checked before any file is written; a fix that might be wrong is
shown and left to you. Semantic rename and the edits an editor negotiates through
`wzi lsp` use the same transaction.

## Ambient authority across a package boundary

`ambient-across-boundary` is an error on a `pub` function of a dependency that reaches
ambient authority, such as `fs.exists(path)`, without `ambient` in its `uses` clause. It
names the effect reached and offers two fixes: take the capability the module mints
(`fs.Dir` for the filesystem), which is text, or declare `ambient`, which `wzi fix`
applies. The root package and private functions are exempt, and a `pub` function is
covered when a private callee reaches the authority. A program that calls a function
declaring `ambient` needs `--allow ambient` in restricted mode, and `--deny-all` refuses
it. See `wzi explain ambient-across-boundary`.

## Explanations

`wzi explain <code>` prints a longer explanation of a diagnostic code with an example,
and `wzi explain --list` lists every code that has one:

```sh
wzi explain missing-effect
```

JSON, SARIF, the language server, MCP, and the JSON-line service all read the same
compiler database; see [The compiler is a service](../../concepts/compiler-as-service/).
