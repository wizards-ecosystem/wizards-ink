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
| `test`           | Run the test blocks of one file or the whole project. `--filter`, `--json`, `--nocapture`, coverage and fault-matrix controls, and the same authority flags as `run`. |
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

## Coverage and deterministic faults

Coverage is available on the VM test runner:

```sh
wzi test --coverage
wzi test --coverage --json
wzi test --fault-matrix --seed 47 --simulation world.json --json
```

`--coverage` counts bytecode instructions and branch outcomes at source-mapped sites. It
also reports declared and observed `try` propagation, panic, assertion, host error,
cleanup, cancellation, resource-limit, and child-task failure paths. It fails the command
when cleanup is incomplete or an observed failure cannot be tied back to its compiler
origin.

`--fault-matrix` first runs ordinary tests through the production host, where they can
perform their authorized effects. It then runs a separate simulated matrix with one
fresh baseline followed, if it succeeds and its replay completes, by one case per
fallible host occurrence recorded there, and independently replays every case under the
reported seed. The optional
simulation JSON configures only the matrix and accepts `files`, `directories`, `stdin`,
`env`, `args`, and `nowMs`; unknown or duplicate fields fail before guest code runs. Use
`--matrix-steps-per-phase N` to bound ordinary execution and shielded cleanup separately;
`N` is 1 through 100,000,000 and defaults to 1,000,000. An exhausted phase returns a
typed incomplete matrix and a failing exit status.

Both flags conflict with `--tree-walk`. With `--json`, a run that reaches test execution
returns a schema-version 1 object with the VM backend, seed, execution profile, unchanged
test results, coverage, and matrices; preparation and compilation refusals retain their
command-level error forms. Matrix publication is reported as `unassessed`: the CLI has no
program-specific contract for which state a failed operation may publish. Omitting both
observation flags keeps the ordinary test selection, scheduling, output, and exit behavior.

## The commands that gate a change

```sh
wzi fmt --check src tests
wzi check --deny-warnings
wzi test
wzi capabilities
```

[Installation](../../learn/installation/) builds the binary; [Diagnostics](../diagnostics/)
describes the output formats.
