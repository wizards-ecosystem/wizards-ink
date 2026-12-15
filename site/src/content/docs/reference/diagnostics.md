---
title: Diagnostics
description: How wzi reports errors and warnings as text, JSON, and SARIF, which fixes it applies for you, and how to read a longer explanation of a code.
sidebar:
  order: 3
---

Run `wzi check` to see what's wrong, where it is, and any edit the compiler suggests.
Each diagnostic has a code, severity, message, source span, and optional edits.
Check the typed hole example from the repository root.

```sh
wzi check examples/site/diagnostics/typed_hole.wzi
wzi check --format json examples/site/diagnostics/typed_hole.wzi
wzi check --format sarif examples/site/diagnostics/typed_hole.wzi
```

The human report names the type and the source location.

```text
warning[hole]: `???` here is Int
 --> examples/site/diagnostics/typed_hole.wzi:6:21
6 |     let port: Int = ???
  |                     ^^^
  = help: ask what fits with `wzi query fits --file PATH --line LINE --column COLUMN`

examples/site/diagnostics/typed_hole.wzi: ok
```

Use `--format json` for a diagnostic array with `file`, `start`, `end`, `span`,
`code`, `severity`, `message`, `labels`, and `fixits`. The start and end use zero-based
lines and Unicode scalar columns. The span uses byte offsets. A failed invocation
that cannot produce diagnostics returns an `error` object. The human and SARIF
formats use one-based positions.

## Warnings

A warning does not fail `wzi check`. `--deny-warnings` makes it fail, which is the
setting for CI: an unused name or a typed hole is acceptable while editing and not in a
finished change.

## Fix-its

A fix-it carries an applicability. `wzi fix` applies only the machine-applicable ones,
above all inserting, removing, and canonicalizing `uses` clauses, and removing an `as`
that repeats the last segment of its import (`redundant-import-alias`), as one project
transaction that is checked before any file is written. A fix that might change
meaning is shown for review. The [editor](../../guides/editor-setup/#understand-a-diagnostic)
offers machine-applicable edits as quick fixes.

## Ambient authority across a package boundary

`ambient-across-boundary` is an error on a `pub` function of a dependency that reaches
ambient authority, such as `fs.exists(path)`, without `ambient` in its `uses` clause. It
names the effect reached and offers two fixes: take the capability the module mints
(`fs.Dir` for the filesystem), which is text, or declare `ambient`, which `wzi fix`
applies. The root package and private functions are exempt, and a `pub` function is
covered when a private callee reaches the authority. A program that calls a function
declaring `ambient` does not add a launch grant. In restricted mode, the reached host
operations still need their effect grants. See `wzi explain ambient-across-boundary`.

## Explanations

`wzi explain <code>` prints a longer explanation of a diagnostic code with an example,
and `wzi explain --list` lists every code that has one:

```sh
wzi explain missing-effect
```

[Visual Studio Code](../../guides/editor-setup/#understand-a-diagnostic) can open
the explanation for the diagnostic under the cursor.
