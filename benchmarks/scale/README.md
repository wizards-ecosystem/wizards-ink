# Compiler scale measurement

This directory measures how the query compiler behaves as a project grows, the
evidence [G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
asks for. It is a measurement, not a gate: no threshold here fails a build, and the
roadmap row stays open until the published internal thresholds exist and hold.

## What runs

`crates/wizc/examples/scale_bench.rs` writes a synthetic project to a scratch directory
and opens it through the public `Session` API, the same path `wzi`, the language
server and the MCP service use. The project is one entry module importing `n` library
modules; every library module holds seventy groups of a struct, its constructor and two
functions, each group calling the one before it, so the call graph is deep inside a
module and wide across modules. Sizes are named in lines; the generator rounds up to
whole modules.

Each run reports one sample of:

| Field | Operation |
| --- | --- |
| `cold_open_ns` | opening and checking the whole project from disk |
| `warm_noop_edit_ns` | an edit that reproduces the same source, then the diagnostics |
| `function_edit_ns` | a one-token edit inside one function body, then the diagnostics |
| `type_at_ns` | the hover query at one expression |
| `fits_ns` | the completion query at one argument position |
| `format_ns` | formatting one library module |
| `rename_ns` | a project-wide rename of one function |
| `cancellation` | opening the project again on a thread and withdrawing the request 25 ms in: whether the cancellation was signalled, how the open ended, and the time from the signal to its answer |

`*_checks` fields count the check queries the database ran for the edit, from
`Session::query_counts`. A cold open that the declared compiler limits refuse reports
the refusal under `cold_open` instead of the later fields, because a limit that stops a
size the gate targets is itself a finding.

## Running

```powershell
./benchmarks/scale/run.ps1
./benchmarks/scale/run.ps1 -Lines 10000,100000 -Out benchmarks/scale/gate-2026-09-06.json
```

The runner builds the example in the release profile, runs each size once, and records
the commit, tree state, toolchain, host and every sample. Retained records live beside
this file as `gate-<date>.json`; [RESULTS.md](RESULTS.md) reads them.

## What it does not measure

Peak resident memory, concurrent clients and latency under load are not measured yet;
the roadmap row lists them. One sample per size on one machine says nothing about
variance, and the synthetic shape is regular in a way real code is not.
