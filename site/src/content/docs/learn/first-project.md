---
title: Your first project
description: Scaffold, format, check, test, and run a Wizzy project from a source build.
sidebar:
  order: 4
---

From a repository checkout, build the tool and create a project:

```sh
cargo build -p wzi --locked
target/debug/wzi new hello_wizzy
cd hello_wizzy
../target/debug/wzi fmt --check
../target/debug/wzi check --deny-warnings
../target/debug/wzi test
../target/debug/wzi run
```

On Windows, use `target\debug\wzi.exe` and adjust the relative path after changing
directories. If you prefer `cargo run -p wzi --`, pass the new project's entry file
explicitly from the repository root rather than letting the command target the repository.

The generated project contains source, tests, an `AGENTS.md` with the project workflow
and authority rules, and a `CLAUDE.md` that imports that single authored instruction
source. There is no manifest: the package system is unbuilt, so nothing would read one.
`wzi fmt` owns one canonical style. `wzi check --deny-warnings`
treats unused names and typed holes as CI failures. `wzi test` runs named test blocks,
while `wzi run` invokes `fn main()`.

Before granting a program access to the host, inspect its report:

```sh
../target/debug/wzi capabilities
../target/debug/wzi run --deny-all
```

The launch flags narrow whole-program declared authority before `main`; they are not a
general OS sandbox. Read [Capabilities and current enforcement](../../reference/capabilities/).
