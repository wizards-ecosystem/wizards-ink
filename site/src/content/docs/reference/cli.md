---
title: CLI reference
description: Every command of the wzi 0.3.0 binary, what it does, and the options that matter most.
sidebar:
  order: 2
---

`wzi` is the one toolchain binary, and it reports version `0.3.0`. The table lists the commands in `wzi --help` order; run
`wzi <command> --help` for the complete options at your revision.

Use `wzi check --deny-warnings` to check a project. A source build installs the compiler written
in Rust, and a [release archive](../../learn/release-archive/) holds the one written in Wizzy. Both
take the commands on this page.

Inside a project created by `wzi new`, commands with an optional file argument use project defaults:
`run` runs `src/main.wzi`, `test` runs every test block under `src/` and `tests/`, and the
rest take the whole project.

| Command                | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| ---------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `check`                | Lex, parse, resolve, and type-check a file and its imports. `--format human` (the default), `json`, or `sarif`; `--deny-warnings` fails on warnings. `--std` checks the toolchain's standard library itself.                                                                                                                                                                                                                                   |
| `capabilities`         | Report the authority of running the program, of calling its public API, and of running its tests, computed from its effects; `--json` for data. It exits 1 when the manifest may be incomplete. `--explain-evidence` prints what each evidence class checks instead of reporting a program.                                                                                                                                                    |
| `run`                  | Run `fn main()` on the bytecode VM. `--allow <effect>` and `--deny-all` narrow authority before `main` (a restricted launch granting `process` warns `unconfined-child`; `net.connect:<host>[:<port>]` and `net.listen:<host>:<port>` bound the network to one endpoint); `--audit <file>` writes a run report; `--observations <dir>` writes runtime observations; `--seed <n>` seeds every `std.random` draw; program arguments follow `--`. |
| `build`                | Write a standalone native executable on x86-64 Linux, or request the portable scalar bytecode format with `--emit image`. `--output` must name a new file.                                                                                                                                                                                                                                                                                     |
| `test`                 | Run the test blocks of a file or project. `--filter`, `--json`, `--nocapture`, `--seed <n>`, `--schedules <n>`, coverage and fault-matrix controls, `--audit <file>`, and `run`'s authority flags.                                                                                                                                                                                                                                                                |
| `new`                  | Scaffold a project: `wzi.toml`, `src/`, `tests/`, and the agent instruction files.                                                                                                                                                                                                                                                                                                                                                             |
| `skill`                | `install` writes the agent skill this toolchain carries into `.claude/skills/wizzy-language/` (`--claude`), `.agents/skills/wizzy-language/` (`--codex`), or `--to <dir>`. With no flag it uses each agent directory the project has. It never replaces a differing file without `--force`. `show [FILE]` prints the entry or a named bundled file.                                                                                            |
| `add`                  | Require a dependency, pin the resolved build in `wzi.lock` and show its six-fact diff. `--version` sets the minimum; `--registry <name>` names the registry in `[registries]` that publishes it (default `main`); `--non-interactive` never prompts.                                                                                                                                                                                           |
| `update`               | Resolve again and rewrite `wzi.lock`, showing the diff; `update <name>` raises that dependency to `--version`, or to the latest in its major. `--non-interactive` never prompts.                                                                                                                                                                                                                                                               |
| `publish`              | Publish this package to a directory registry (`--registry <dir>`): its files first, the index entry last. `--key <file>` signs the release; `--registry-key <file>` lists a new owner.                                                                                                                                                                                                                                                         |
| `yank`                 | Stop new resolutions from choosing a published version (`--registry <dir>`); a version already locked still builds. `--undo` allows it again.                                                                                                                                                                                                                                                                                                  |
| `key`                  | Write a new Ed25519 signing key to a file that must not exist yet (owner-only on Unix) and print its public key.                                                                                                                                                                                                                                                                                                                               |
| `audit`                | Show every locked package's six facts under `[policy]`; `--json` for data. `--acknowledge <package@version> <fact> <digest>` records a review; `--trust` runs builds.                                                                                                                                                                                                                                                                          |
| `fix`                  | Apply the compiler's machine-applicable fixes, above all `uses` clauses, as one checked transaction that writes only the root package, never a dependency, and writes nothing if a fix would introduce an error; `--check` reports without writing; `--json` for data.                                                                                                                                                                         |
| `effects`              | Print the effect tree: what every function can do and, under it, where each effect enters it (a call, an argument a callee calls, a resource's `close`, a foreign contract, or a function value it returns, stores or passes on) and where it can wait, with `--json` rows carrying each function's inferred `fip` clause and `sources`.                                                                                                       |
| `authority-transition` | Compare a selected function's authority before and after a proposed file replacement, without applying the replacement.                                                                                                                                                                                                                                                                                                                        |
| `interface`            | Print every `pub` item with its signature, `uses` ceiling, inferred `fip` clause and `def_hash`; `--json` for the same as data.                                                                                                                                                                                                                                                                                                                |
| `interface-diff`       | Compare two programs' public interfaces: one verdict (`additive`, `compatible`, `clause-breaking{effect}` or `breaking`) and which clause moved; `--json` for data.                                                                                                                                                                                                                                                                            |
| `diff-certificate`     | Bound what a change between two programs can do: the effects its changed functions can perform and how many public signatures changed; `--json` for data.                                                                                                                                                                                                                                                                                      |
| `def-hash`             | Print the `sha256` of every declaration's canonical formatted text, tagged `scheme = "fmt-1"`; `--json` for data.                                                                                                                                                                                                                                                                                                                              |
| `doc`                  | Render the `///` documentation of `pub` items to one self-contained HTML page, printed unless `--out <file>` names where to write it (`--private` for the rest, `--json` for the same and the diagnostics as data).                                                                                                                                                                                                                            |
| `explain-memory`       | Show what the memory engine decided: which values move or are updated in place rather than copied; `--json` for data.                                                                                                                                                                                                                                                                                                                          |
| `merge`                | Resolve a merge conflict that differs only in machine-maintained `uses` clauses; intended as a Git merge driver. `wzi merge <base> <ours> <theirs> [out]` writes to `ours` unless `out` is given.                                                                                                                                                                                                                                              |
| `levels`               | List the supported language levels, current level first.                                                                                                                                                                                                                                                                                                                                                                                       |
| `explain`              | Print a longer explanation of a diagnostic code; `--list` names every code that has one; `--json` for data. With neither a code nor `--list` it exits 1.                                                                                                                                                                                                                                                                                       |
| `repl`                 | An interactive session on the bytecode VM, with the same authority flags as `run` (a restricted session granting `process` warns `unconfined-child`); `--audit <file>` writes its run report when the session ends.                                                                                                                                                                                                                            |
| `serve`                | Answer compiler queries over stdio, one JSON object per line.                                                                                                                                                                                                                                                                                                                                                                                  |
| `query`                | Ask about saved source and print one JSON answer. Questions include `members`, `expectedType`, `fits`, and `graphHash`. `graphHash` returns a `graph-1` SHA-256 of canonical module source, checked declarations and resolved function targets; combine it with the toolchain identity and external inputs for result caches.                                                                                                                                                                                                                                                                                                                                     |
| `lsp`                  | Speak the Language Server Protocol over stdio.                                                                                                                                                                                                                                                                                                                                                                                                 |
| `mcp`                  | Speak the Model Context Protocol over stdio, answering only about files under `--root`; the agent skill is served as resources under `wizzy://skill/`.                                                                                                                                                                                                                                                                                         |
| `fmt`                  | Write, or with `--check` report, the one canonical source style; `--json` for data. There are no style options.                                                                                                                                                                                                                                                                                                                                |
| `reduce`               | `wzi reduce <file-or-project> -- <test...>` keeps smaller copies for which the command exits 0. `{}` stands for the copy's path, appended if omitted. Files go to `<name>_reduced.wzi` or replace the input with `--in-place`. Projects run in the copied root and go to `<name>.reduced`. `--timeout` defaults to 10 seconds per run and `--max-runs` to 2,000 runs.                                                                          |

The native build needs the pinned Rust toolchain's linker and a matching runtime archive.
A program outside the object backend's supported instruction set is refused.

A launch is _open_ with no `--allow` and no `--deny-all`, and _restricted_ with any of them.
`--allow` takes a whole effect (`io`, `fs.read`) or a scoped one: `fs.read:<path>`,
`fs.write:<path>` and `fs:<path>`, `env:<NAME>[,<NAME>...]`, or `net.connect:<host>[:<port>]`
and `net.listen:<host>:<port>`, `process:<executable>`, or `native:<module>.<binding>`, which
grants one native binding. A restricted launch refuses a program that reaches a `trusted-native`
or `opaque-native` binding no `native:` grant names, refuses a `native:` grant that names no
binding the program reaches, and one that grants a binding warns `unconfined-native` before
`main`. `io`, `time`, `random`,
`proc` and `secrets` take no target. Several scoped grants for one effect union. There is no
`--deny`: `--allow` and `--deny-all` already choose between refusal and one grant.

`--audit <file>` composes with either mode and writes a JSON run report to a new file when
the run ends, however it ends: `mode`, the `root` the launch minted, the `events`, a
`summary`, and `static`, which is what `wzi capabilities --json` prints for the program. An event is
`minted`, `attenuated`, `delegated`, `received`, `revoked`, `exercised` or `denied`, and
names its `effect`, `capability`, `operation`, `module`, `boundary` and `enforcer`, and a call through a binding or component adds its `evidence` class. A run that called an `opaque-native` binding the root `wzi.toml` does not name under `[audit]` lists it in `summary.unacknowledged` and prints `warning[opaque-native]` on stderr. `wzi test`
reports the events of every test block in one index space, with the blocks listed in
`summary.blocks`; `wzi repl` writes its report when the session ends. An audit changes what
is observed and never what is permitted, and no launch reads standard input.

`check` writes compiler diagnostics to stdout because they are its report. Other commands
write compiler diagnostics to stderr, keeping stdout available for program output and
command results.

`run`, `test`, and `repl` also take `--max-call-depth N`, the maximum number of
simultaneous guest calls per task (default 65,536); reaching it stops the task with a
typed resource-limit outcome described under
[Declared execution profile](../../design/tooling/#declared-execution-profile). They also
take `--max-memory N`, the limit in bytes on live guest memory that all tasks of a run share
(default and maximum 2,147,483,648); reaching it stops the allocating task with the
`guest-memory` resource limit of the [errors chapter](../spec/07-errors/#guest-memory-budget).

Every command that loads a project, and `add`, `update` and `audit`, takes `--offline`: it
never reaches a registry, so a locked dependency that is not in `.wzi/cache` is `not-cached`. Without it, a command that loads a project first puts
the locked dependencies it is missing in the cache from their registries. See
[Packages](../../guides/packages/).

`check`, `fmt`, `fix`, `serve`, `query`, `lsp`, and `mcp` also accept `--compiler-limits JSON`.
Pass an object such as `'{"work":1000000}'` to select a lower compiler work budget;
omitted fields keep their defaults. Invalid, unknown, duplicate, or unsupported
settings fail before the command begins. Servers apply the profile separately to
each request. The [compiler profile reference](../../design/tooling/#declared-compiler-profile)
defines all fields, accounting units, and refusal behavior.

## Query saved source

`wzi query holes` lists the typed holes in the project at the current directory.
`--root DIR` chooses a project. `--file PATH` without `--root` opens an entry file
and its imports. Source paths are relative to your working directory.

For a question at a source position, give `--file PATH --line N --column N`.
With `--root`, the file selects the position in the opened project. Both numbers
start at one and the column counts Unicode scalars, as in human diagnostics.
The command reads local and cached sources. It prints one JSON result or exits
nonzero on failure. See the [typed hole walkthrough](../../guides/agents/#ask-what-belongs-at-a-typed-hole).

## Authority transitions

The command requires two explicit files and the declaration-name position of the
function in each. Positions are one-based lines and UTF-16 columns. Its invocation
syntax is:

```text
wzi authority-transition FILE REPLACEMENT --before-line N --before-column N --after-line N --after-column N [--json]
```

`FILE` is the current entry source; `REPLACEMENT` supplies its proposed contents.
The compiler checks both versions against the same other sources and imports. It
does not run the guest program, change either file, or publish the candidate.
The command uses the default compiler profile; it does not accept
`--compiler-limits`.

The report separates inferred authority exercise, the effects the function can
exercise, from its effective authority bound, the permitted effects. Growth within
an unchanged bound is an `Audit` assessment: the public authority-bound compatibility
is `compatible`, while inferred exercise is `Increased`. This compatibility result
concerns the ground authority bound, not the complete callable contract or package
compatibility. Invalid candidates and unsupported comparisons are explicitly
unassessed; known facts do not turn an unknown comparison into approval. Exit status
zero means a report was produced, not that the replacement passed an acceptance gate.
See [authority-transition query](../../design/tooling/#comparing-authority-before-an-edit) for supported
edits, evidence, and uncertainty.

## Runtime observations

`wzi run --observations <directory>` records where control left the running program:
quantum yields, parks and their matching wakes, ready-queue intervals, cancellation and
scope-failure checkpoints, and synchronous host callbacks such as `print` or a file
read. Guest output stays on its ordinary streams:

```sh
wzi run examples/site/concurrency.wzi --observations obs
```

The command prints `[36, 49]` and writes two reports. `observations.json` is the
trace: every event with its task, source span and interval. `summary.txt` is the
profile: one row per task, source line and event category, with counts, intervals
and elapsed time. It begins:

```text
Runtime observations: Vm; Monotonic; complete collection
Retained 27 / observed 27; omitted 0; refusal None
```

The command creates the directory when its parent exists. An existing directory is
accepted only when it holds neither report: a report is never replaced. A run that drew
secrets writes both reports readable by their owner only, and fails where the host cannot. Both reports name the backend and the categories it cannot observe. The VM
observes every category above. Foreign and component calls are unobserved on every
backend. Durations come from a monotonic clock and include instrumentation overhead;
they describe this run, not a latency bound. Collection stops at 65,536 events, and
its other fixed limits are in the
[runtime observation reference](../../design/tooling/#runtime-observations); an exhausted limit
marks the report incomplete while the program keeps running. A row without a source
location names why: a host entry, a runtime transition such as a task retiring, or
refused source metadata.

The static side of the same question is in hover and `wzi effects --json`: a function
with the `suspend` behavior fact may park, and every call entry and loop back-edge is a
fuel check where the task may yield or receive a pending cancellation.

A human `wzi test` run with a failure prints `seed: N`; `--seed N` replays that run.
`wzi test --json` prints an array with one entry per test, each with `test`, `passed`,
`output`, `report`, `failure_detail` and that `seed`. With `--coverage` or `--fault-matrix`
it prints an object instead, with those entries under `results` and the
[fields listed below](#coverage-and-deterministic-faults).

`wzi test --schedules N --seed S` runs a simulated FIFO baseline and PCT sample at
each of N seeds per selected test, starting at seed S. Each sample replays its recorded
decisions and effects. A failure prints its schedule seed. JSON prints one row per run
with `schedule` (`FIFO` or `PCT`) and numeric `seed` fields. `--simulation FILE` supplies
the initial JSON world. `--schedules` excludes coverage and the fault matrix.

## Coverage and deterministic faults

Coverage is available on the VM test runner:

```sh
wzi test --coverage
wzi test --coverage --json
wzi test --fault-matrix --seed 47 --simulation world.json --json
```

`--coverage` counts bytecode instructions and branch outcomes at source-mapped sites. It
also reports declared and observed `try` propagation, panic, assertion, host error,
cleanup, cancellation, resource-limit, and child-task failure paths. Human output
prints the seed and, for each kind, the source lines whose declared failure path never
ran; `--json` names every site with its span and counts. It fails the command when
cleanup is incomplete or an observed failure cannot be tied back to its compiler origin.

`--fault-matrix` first runs ordinary tests through the production host, where they can
perform their authorized effects. It then runs a separate simulated matrix with one
fresh baseline followed, if it succeeds and its replay completes, by one case per
fallible host occurrence recorded there, and independently replays every case under the
reported seed. Each case injects a `PermissionDenied` host error. A case is marked
uncovered when the test still passes with the baseline's output and exits, so nothing in
the test distinguishes the failure; uncovered cases are reported and do not fail the
command. The optional
simulation JSON configures only the matrix and accepts `files`, `directories`, `links`, `readOnly`, `roots`,
`terminals`, `stdin`, `env`, `args`, `processes`, `network`, `nowMs`, and `signals`; unknown or duplicate fields fail before guest code runs. Its working directory is `/`, so `data/a` and `/data/a` name one file. Use
`--matrix-steps-per-phase N` to bound ordinary execution and shielded cleanup separately;
`N` is 1 through 100,000,000 and defaults to 1,000,000. An exhausted phase returns a
typed incomplete matrix and a failing exit status.

Three additional limits cover the whole matrix run, across tests:

- `--matrix-max-cases N` bounds admitted injected case/replay pairs. It defaults to
  256 and accepts 0 through 4,096. Baselines and replays still consume instructions.
- `--matrix-total-steps-per-phase N` bounds aggregate ordinary execution and shielded
  cleanup instructions, counted separately. It defaults to 64,000,000 and accepts
  1 through 1,000,000,000.
- `--matrix-report-bytes N` bounds retained logical matrix payload bytes. It defaults
  to 67,108,864 and accepts 1 through 268,435,456.

The byte metric includes owned text and elements using the host target's type sizes;
it is not a bound on allocator capacity, process memory, serialization, or ordinary
test execution. Ordinary tests still perform their authorized production effects
before matrix admission. Refusal or interruption retains any known target count and
marks remaining coverage incomplete; undiscovered target counts are unknown. The
command returns a failing exit status. See
[fault matrices](../../design/tooling/#test-coverage-and-fault-matrix) for accounting and replay rules.

With `--json`, a run that reaches test execution
returns a schema-version 2 object with the VM backend, seed, execution profile, unchanged
test results, coverage, matrices, `matrixUsage`, `matrixRefusal`, and
`matrixInterrupted`. The last three fields are null for coverage-only runs;
preparation and compilation refusals retain their command-level error forms.
Matrix publication is reported as `unassessed`: the CLI has no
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
