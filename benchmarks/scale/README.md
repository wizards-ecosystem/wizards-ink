# Compiler scale measurement

This directory measures how the query compiler behaves as a project grows, the
evidence [G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
asks for. It is a measurement, not a gate: no threshold here fails a build. The thresholds
the roadmap row is judged against are published below; the row is declared held by the
owner, not by a passing run.

## Thresholds

Two tiers, decided by the owner on 2026-09-06. Tier A is G-028's own acceptance and opens
the M1 surface batch; Tier B gates the Foundation Baseline and funds finer checker
invalidation and the type interning ADR-0121 names. Every number is a bound on one sample
on the reference machine of the retained record, and a threshold is met only by a
retained `gate-<date>.json`.

| Tier | Size | Cold open | No-op edit | One-token edit | Hover | Completion | Rename | Cancellation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A | 100K lines | under 5 s | under 10 ms | under 1 s | under 10 ms | under 5 s | under 5 s | answered under 5 ms |
| B | 1M lines | under 60 s | under 10 ms | under 1 s | under 10 ms | under 2 s | under 5 s | answered under 5 ms |

Tier B also requires peak resident memory and a concurrent-client measurement to be
retained; no bound is published for either until a first record exists.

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

Planned coverage under G-028, retained as measurements with no threshold until a first
record exists: an irregular project shape beside the regular one (the self-hosting
rehearsal as a real multi-module program, and a generated shape with wide fan-in and
mutually recursive modules); peak resident memory beside the compiler's logical-storage
accounting, which is a cumulative allowance and not resident memory; concurrent clients
on one session; and a latency distribution over repeated edits rather than one sample.
The `*_checks` counters above are what the row's invalidation acceptance reads, so a
record of the decomposed checker reports, per edit class, how many bodies were
re-checked beside how long the edit took.
