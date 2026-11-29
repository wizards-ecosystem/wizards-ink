---
title: Your first project
description: Scaffold a project with wzi new, then format, check, test, run, and inspect its authority.
sidebar:
  order: 4
---

This page assumes `wzi` is on your `PATH`. From a source checkout,
`cargo install --path crates/wzi --locked` puts it there;
[Installation](../installation/) (`site/src/content/docs/learn/installation.md` in the
checkout) lists what that needs.

## Scaffold and run

Run these from any directory outside the checkout:

```sh
wzi new hello_wizzy
cd hello_wizzy
wzi fmt --check
wzi check --deny-warnings
wzi test
wzi run
```

`wzi new` prints `created hello_wizzy/` and writes five files: `wzi.toml`, which
names the package and its version; `src/main.wzi`, which defines `greeting()` and prints it;
`tests/main_test.wzi`, with one test block that checks the greeting; and `AGENTS.md` and `CLAUDE.md`, which give a
coding agent the project's workflow and authority rules. The [packages guide](../../guides/packages/)
shows what `wzi.toml` is for.

Inside the project, every command finds the sources itself:

- `wzi fmt --check` exits 0 silently when every file is in the one canonical style.
- `wzi check --deny-warnings` prints `.: ok`. With `--deny-warnings`, an unused name or a
  typed hole fails the command, which is the setting to use in CI.
- `wzi test` runs every `test "..."` block under `src/` and `tests/` and prints:

  ```text
  running 1 test
  test the greeting names the language ... ok

  test result: ok. 1 passed; 0 failed
  ```

- `wzi run` runs `fn main()` and prints `Hello, Wizzy!`.

If `fmt --check` fails, run `wzi fmt` to rewrite the files, then rerun the three checks.

## Inspect authority before granting it

Before running a program you did not write, ask the compiler what it can do:

```sh
wzi capabilities
wzi run --deny-all
```

For the scaffolded project, `wzi capabilities` reports that running it can use `io` and
that its public API uses nothing. `wzi run --deny-all` grants no authority, so it refuses
to start:

```text
error: this program uses io, which you did not allow
  = help: add --allow io, or drop the flags to grant everything it declares
```

`--allow` and `--deny-all` check the whole program's inferred authority before `main`
runs. They are not an operating-system sandbox; the grants are in
[Authority and launch grants](../../reference/authority/).

## Next

- Add a function with a `uses` clause and watch `wzi check` hold it to what the body does;
  `wzi fix` writes the clause for you.
- Read the [testing guide](../../guides/testing/) for filters and JSON output.
- Read the [CLI reference](../../reference/cli/) for every command.
