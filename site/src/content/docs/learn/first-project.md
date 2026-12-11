---
title: Your first project
description: Scaffold a project, run it with an explicit grant, and use a diagnostic to repair a type error.
sidebar:
  order: 4
---

Create a greeting program and use `wzi check` to fix your first type error.
You need `wzi` on your `PATH`. [Build and install wzi](../installation/).

## Create the project

Start in the directory where you want the new project.

```sh
wzi new hello_wizzy
cd hello_wizzy
```

`wzi new` prints `created hello_wizzy/`. Open `src/main.wzi` to see the greeting
and `tests/main_test.wzi` to see its test. The package manifest is `wzi.toml`.
If you use a coding agent, give it the project's `AGENTS.md` and the
[agent skill](../../guides/agents/).

## Check, test and run

Run these commands from `hello_wizzy/`.

```sh
wzi fmt --check
wzi check --deny-warnings
wzi test --deny-all
wzi capabilities
wzi run --allow io
```

- `fmt --check` exits 0 silently. If formatting is out of date, run `wzi fmt`.
- `check --deny-warnings` prints `.: ok`. It fails on warnings as well as errors.
- `test --deny-all` prints `test result: ok. 1 passed; 0 failed`. This test needs
  no authority. `--deny-all` grants none.
- `capabilities` reports `io` under the inferred requirements for running the program.
  `io` permits console input and output.
- `run --allow io` grants `io` and the program prints `Hello, Wizzy!`.

Try `wzi run --deny-all`. It prints
`error: this program uses io, which you did not allow` before `main` runs.
Check a program's required authority with `wzi capabilities` before choosing grants.
[Authority and launch grants](../../reference/authority/) explains what those grants cover.

## Repair a type error

In `src/main.wzi`, replace the greeting string `"Hello, Wizzy!"` with `42`. Save the
file and run `wzi check --deny-warnings` again from `hello_wizzy/`. The first line identifies the two types.

```text
error[type-mismatch]: this function's body has type Int, but String is required here
```

The `greeting` function declares a `String` result. Its last expression is now an
`Int`. Run `wzi explain type-mismatch` for the rule. Restore `"Hello, Wizzy!"`,
save, then rerun the formatter check, compiler check and test.

The [editor extension](../../guides/editor-setup/) shows the same error as you type.
[Writing Wizzy](../writing-wizzy/) covers the syntax and the standard library.
