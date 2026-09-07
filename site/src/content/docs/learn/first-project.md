---
title: Your first project
description: Scaffold a project with wzi new, then format, check, test, run, and inspect its authority.
sidebar:
  order: 4
---

This page assumes you have [built the toolchain](../installation/) and are in the
repository root, so the binary is at `target/debug/wzi`. On Windows, write
`target\debug\wzi.exe` and adjust the relative path after changing directories.

## Scaffold and run

```sh
target/debug/wzi new hello_wizzy
cd hello_wizzy
../target/debug/wzi fmt --check
../target/debug/wzi check --deny-warnings
../target/debug/wzi test
../target/debug/wzi run
```

`wzi new` prints `created hello_wizzy/` and writes four files: `src/main.wzi`, which
prints a greeting; `tests/main_test.wzi`, with one test block; and `AGENTS.md` and
`CLAUDE.md`, which give a coding agent the project's workflow and authority rules. There
is no manifest, because the package system is not built and nothing would read one.

Inside the project, every command finds the sources itself:

- `wzi fmt --check` exits 0 silently when every file is in the one canonical style.
- `wzi check --deny-warnings` prints `.: ok`. With `--deny-warnings`, an unused name or a
  typed hole fails the command, which is the setting to use in CI.
- `wzi test` runs every `test "..."` block under `src/` and `tests/` and prints:

  ```text
  running 1 test
  test it works ... ok

  test result: ok. 1 passed; 0 failed
  ```

- `wzi run` runs `fn main()` and prints `Hello, Wizzy!`.

If `fmt --check` fails, run `wzi fmt` to rewrite the files, then rerun the three checks.

## Inspect authority before granting it

Before running a program you did not write, ask the compiler what it can do:

```sh
../target/debug/wzi capabilities
../target/debug/wzi run --deny-all
```

For the scaffolded project, `wzi capabilities` reports that running it can use `io` and
that its public API uses nothing. `wzi run --deny-all` grants no authority, so it refuses
to start:

```text
error: this program uses io, which you did not allow
  = help: add --allow io, or drop the flags to grant everything it declares
```

`--allow` and `--deny-all` check the whole program's declared authority before `main`
runs. They are not an operating-system sandbox; the boundary is described in
[Capabilities and current enforcement](../../reference/capabilities/).

## Next

- Add a function with a `uses` clause and watch `wzi check` hold it to what the body does;
  `wzi fix` writes the clause for you.
- Read the [testing guide](../../guides/testing/) for filters and JSON output.
- Read the [CLI reference](../../reference/cli/) for every command.
