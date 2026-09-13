---
title: CLI reference
description: Every command of the source-built wzi 0.0.1 binary, what it does, and the options that matter most.
sidebar:
  order: 2
---

`wzi` is the one toolchain binary. It is source-built and unreleased, and it reports
version `0.0.1`. The table below is checked against `wzi --help` by a test; run
`wzi <command> --help` for the complete options at your revision.

Inside a project created by `wzi new`, every command that takes a file works without one:
`run` runs `src/main.wzi`, `test` runs every test block under `src/` and `tests/`, and the
rest take the whole project.

| Command          | What it does                                                                                                                                             |
| ---------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `check`          | Lex, parse, resolve, and type-check a file and its imports. `--format human`, `json`, or `sarif`; `--deny-warnings` fails on warnings.                   |
| `capabilities`   | Report the authority of running the program, of calling its public API, and of running its tests, computed from its effects.                             |
| `run`            | Run `fn main()` on the bytecode VM. `--allow <effect>` and `--deny-all` narrow authority before `main`; `--tree-walk` selects the reference interpreter. |
| `build`          | Compile a clean program in the portable scalar subset to a versioned `.wzb` image at `--output`; an existing destination is never replaced.              |
| `test`           | Run the test blocks of one file or the whole project. `--filter`, `--json`, `--nocapture`, and the same authority flags as `run`.                        |
| `new`            | Scaffold a project: `src/main.wzi`, `tests/`, and the agent instruction files. No manifest, because nothing reads one yet.                               |
| `fix`            | Apply the compiler's machine-applicable fixes, above all `uses` clauses, as one checked transaction; `--check` reports without writing.                  |
| `effects`        | Print the effect tree: what every function can do.                                                                                                       |
| `doc`            | Render the `///` documentation of `pub` items to one self-contained HTML page (`--private` for the rest, `--json` for the same as data).                 |
| `explain-memory` | Show what the memory engine decided: which values move or are updated in place rather than copied.                                                       |
| `merge`          | Resolve a merge conflict that differs only in machine-maintained `uses` clauses; intended as a Git merge driver.                                         |
| `explain`        | Print a longer explanation of a diagnostic code; `--list` names every code that has one.                                                                 |
| `repl`           | An interactive session on the bytecode VM, with the same authority flags as `run`.                                                                       |
| `serve`          | Answer compiler queries over stdio, one JSON object per line.                                                                                            |
| `lsp`            | Speak the Language Server Protocol over stdio.                                                                                                           |
| `mcp`            | Speak the Model Context Protocol over stdio, answering only about files under `--root`.                                                                  |
| `fmt`            | Write, or with `--check` report, the one canonical source style. There are no style options.                                                             |

There is no `add`, `audit`, package-install, native-output, component-output, or
Wasm-output command. CI compiles the compiler itself for a Wasm target; that is not a Wasm
backend for Wizzy programs.

`run`, `test`, and `repl` also take `--max-call-depth N`, the maximum number of
simultaneous guest calls per task (default 65,536); reaching it stops the task with a
typed resource-limit outcome described under
[Declared execution profile](../tooling/#declared-execution-profile).

`check`, `fmt`, `fix`, `serve`, `lsp`, and `mcp` also accept `--compiler-limits JSON`.
Pass an object such as `'{"work":1000000}'` to select a lower compiler work budget;
omitted fields keep their defaults. Invalid, unknown, duplicate, or unsupported
settings fail before the command begins. Servers apply the profile separately to
each request. The [compiler profile reference](../tooling/#declared-compiler-profile)
defines all fields, accounting units, and refusal behavior.

## The commands that gate a change

```sh
wzi fmt --check src tests
wzi check --deny-warnings
wzi test
wzi capabilities
```

[Installation](../../learn/installation/) builds the binary; [Diagnostics](../diagnostics/)
describes the output formats.
