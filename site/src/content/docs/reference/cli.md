---
title: CLI reference
description: Commands implemented by the current source-built wzi 0.0.1 binary.
sidebar:
  order: 2
---

The current workspace binary reports version `0.0.1`. It is source-built and unreleased.
Use `wzi <command> --help` at the same revision for the complete option set.

| Command          | Current purpose                                                                                                             |
| ---------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `check`          | Lex, parse, resolve, and type-check a file or project; human, JSON, or SARIF output; optional warning denial.               |
| `capabilities`   | Report compiler-derived running, public-API, and test authority.                                                            |
| `run`            | Run `fn main()` on the VM; narrow authority with `--allow` or `--deny-all`; select the reference subset with `--tree-walk`. |
| `build`          | Compile the implemented portable scalar subset into versioned `.wzb` bytecode.                                              |
| `test`           | Run test blocks for one file or a project, with filtering and JSON output; narrow authority with `--allow` or `--deny-all`. |
| `new`            | Scaffold a Wizzy project.                                                                                                   |
| `fix`            | Apply machine-applicable compiler fixes, including inferred `uses` clauses.                                                 |
| `effects`        | Show the effect tree for every function.                                                                                    |
| `doc`            | Render public `///` docs to self-contained HTML or JSON.                                                                    |
| `explain-memory` | Report move, copy, and in-place decisions the memory engine made.                                                           |
| `merge`          | Resolve a merge conflict that differs only in machine-maintained `uses` clauses.                                            |
| `explain`        | Expand a diagnostic code into a longer explanation.                                                                         |
| `repl`           | Run a growing session on the bytecode VM; narrow authority with `--allow` or `--deny-all`.                                  |
| `serve`          | Serve compiler queries as one JSON object per line over stdio.                                                              |
| `lsp`            | Serve the tested Language Server Protocol surface over stdio.                                                               |
| `mcp`            | Serve the same query dispatch through the Model Context Protocol over stdio, confined to `--root`.                          |
| `fmt`            | Write or check the one canonical source style.                                                                              |

There is no current `add`, `audit`, package-install, native-output, component-output, or
Wasm-output command. The compiler itself is checked for a Wasm target in CI; that is not a
Wasm backend.

## Guest-call depth

See [Declared execution profile](../tooling/#declared-execution-profile) for
guest-call limits, configuration failures and typed reports.

## Common verification path

```sh
wzi fmt --check src tests
wzi check --deny-warnings
wzi test
wzi capabilities
```

Use [Installation](../../learn/installation/) for source-build commands.
