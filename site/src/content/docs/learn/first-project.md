---
title: Your first project
description: Create a project, change what it prints, and test it before running with a console grant.
sidebar:
  order: 4
---

Create a project that prints a greeting, then change the greeting and its test.
You need `wzi` on your `PATH`. [Build and install wzi](../installation/).

## Create the project

Start in the directory where you want the new project.

```sh
wzi new hello_wizzy
cd hello_wizzy
```

`wzi new` prints `created hello_wizzy/`. Open `src/main.wzi` to see the greeting
and `tests/main_test.wzi` to see its test. The package manifest is `wzi.toml`.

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
`Int`. Run `wzi explain type-mismatch` for the rule.

Replace `42` with `"Hello from Wizzy!"`, then change the expected string in
`tests/main_test.wzi` to match. Save both files and run:

```sh
wzi fmt --check
wzi check --deny-warnings
wzi test --deny-all
wzi run --allow io
```

One test passes and the program prints `Hello from Wizzy!`.

## Set up your editor or coding agent

The [editor extension](../../guides/editor-setup/) shows the type error as you type.
If you use a coding agent, give it the project's `AGENTS.md`. From the project root,
run `wzi skill install --codex` or `wzi skill install --claude` to add the bundled
skill for your client. `wzi skill show` prints the instructions without installing.
The [agent guide](../../guides/agents/) shows how to ask the compiler for help.

The [language tour](../writing-wizzy/) covers the syntax and the standard library.
